use crate::backlog::{sync_backlog_folder, BacklogInput};
use crate::database::repositories::{BacklogRepository, BacklogSyncStore};
use crate::tasks::AppError;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

const APP_IDENTIFIER: &str = "app.focuscalendar.desktop";
const SERVER_NAME: &str = "focus-calendar-mcp";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    LineDelimited,
    ContentLength,
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: Option<String>,
    status: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddArgs {
    title: String,
    #[serde(default)]
    note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppendOrUpdateArgs {
    item_id: String,
    title: Option<String>,
    append_note: Option<String>,
    replace_note: Option<String>,
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveArgs {
    item_id: String,
    mode: Option<String>,
}

pub fn resolve_default_db_path() -> Result<PathBuf, AppError> {
    for env_key in ["FOCUS_CALENDAR_DATA_DIR", "FOCUS_CALENDAR_TEST_DATA_DIR"] {
        if let Some(raw) = std::env::var_os(env_key) {
            let dir = PathBuf::from(raw);
            if !dir.as_os_str().is_empty() {
                if !dir.is_absolute() {
                    return Err(AppError::new(
                        "validation",
                        format!("{env_key} 必须是绝对路径"),
                    ));
                }
                return Ok(dir.join("focus.sqlite3"));
            }
        }
    }

    let base_dir = platform_app_data_base().ok_or_else(|| {
        AppError::new(
            "storage",
            "无法定位系统应用数据目录，可通过 FOCUS_CALENDAR_DATA_DIR 指定绝对路径",
        )
    })?;
    Ok(base_dir.join(APP_IDENTIFIER).join("focus.sqlite3"))
}

#[cfg(target_os = "windows")]
fn platform_app_data_base() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(target_os = "macos")]
fn platform_app_data_base() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|home| home.join("Library").join("Application Support"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn platform_app_data_base() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".local").join("share"))
        })
}

pub fn run_stdio_default() -> Result<(), AppError> {
    let db_path = resolve_default_db_path()?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    serve_stream(&mut reader, &mut writer, &db_path)
}

pub fn serve_stream<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    db_path: &Path,
) -> Result<(), AppError> {
    while let Some((raw, framing)) = read_framed_message(reader)
        .map_err(|e| AppError::new("io", format!("读取 MCP 输入流失败：{e}")))?
    {
        if let Some(response) = handle_raw_message(&raw, db_path) {
            write_framed_message(writer, &response, framing)
                .map_err(|e| AppError::new("io", format!("写入 MCP 输出流失败：{e}")))?;
        }
    }
    Ok(())
}

fn read_framed_message<R: BufRead>(reader: &mut R) -> io::Result<Option<(String, Framing)>> {
    loop {
        let mut line = String::new();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("Content-Length:")
            .or_else(|| trimmed.strip_prefix("content-length:"))
        {
            let len: usize = rest.trim().parse().map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("无效 Content-Length: {e}"),
                )
            })?;
            loop {
                let mut header_line = String::new();
                let n = reader.read_line(&mut header_line)?;
                if n == 0 || header_line.trim().is_empty() {
                    break;
                }
            }
            let mut buf = vec![0u8; len];
            reader.read_exact(&mut buf)?;
            let body = String::from_utf8(buf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some((body, Framing::ContentLength)));
        }
        return Ok(Some((trimmed.to_owned(), Framing::LineDelimited)));
    }
}

fn write_framed_message<W: Write>(
    writer: &mut W,
    response: &Value,
    framing: Framing,
) -> io::Result<()> {
    let serialized = serde_json::to_string(response)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    match framing {
        Framing::LineDelimited => {
            writer.write_all(serialized.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        Framing::ContentLength => {
            write!(
                writer,
                "Content-Length: {}\r\n\r\n{}",
                serialized.len(),
                serialized
            )?;
        }
    }
    writer.flush()
}

pub fn handle_raw_message(raw: &str, db_path: &Path) -> Option<Value> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            return Some(json_rpc_error(
                Value::Null,
                -32700,
                &format!("JSON 解析错误：{err}"),
            ));
        }
    };

    let req: JsonRpcRequest = match serde_json::from_value(parsed) {
        Ok(r) => r,
        Err(err) => {
            return Some(json_rpc_error(
                Value::Null,
                -32600,
                &format!("无效 JSON-RPC 请求：{err}"),
            ));
        }
    };

    // Notifications (no `id` field) must not produce any response.
    let id = req.id?;

    let response = match req.method.as_str() {
        "initialize" => {
            let client_ver = req
                .params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = if SUPPORTED_PROTOCOLS.contains(&client_ver) {
                client_ver
            } else {
                DEFAULT_PROTOCOL_VERSION
            };
            json_rpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": SERVER_NAME,
                        "version": SERVER_VERSION
                    },
                    "instructions": "Focus Calendar 知识盲区待计划池（Backlog）MCP 服务：用于在解答完用户的技术/工作概念原理、底层机制或架构设计问题后，先查重再静默沉淀至待计划池。"
                }),
            )
        }
        "ping" => json_rpc_ok(id, json!({})),
        "tools/list" => json_rpc_ok(id, json!({ "tools": tool_definitions() })),
        "resources/list" => json_rpc_ok(id, json!({ "resources": [] })),
        "prompts/list" => json_rpc_ok(id, json!({ "prompts": [] })),
        "tools/call" => handle_tool_call(id, &req.params, db_path),
        other => json_rpc_error(id, -32601, &format!("未知方法：{other}")),
    };
    Some(response)
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_backlog_items",
            "description": "检索 Focus Calendar 待计划池中的知识盲区条目（写入前必须先调用本工具查重）。建议使用 1–2 个核心技术关键词（如 'SQLite WAL' 或 'Pin'）检索，避免长句导致漏检。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "可选：1–2 个核心关键词（空格分隔，大小写无关，匹配标题或备注）；留空则返回最近条目"
                    },
                    "status": {
                        "type": "string",
                        "enum": ["open", "promoted", "archived", "all"],
                        "description": "可选：筛选状态，默认 open（待计划）"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": "可选：最大返回条数，默认 20"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "add_backlog_item",
            "description": "向 Focus Calendar 待计划池静默新增一条技术/工作知识盲区（仅限概念原理、底层机制、架构设计），供用户后续设定番茄钟时长深入学习。调用前必须先用 search_backlog_items 查重；若已存在同主题 open 条目，请改用 append_or_update_backlog_item 追记。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "行动导向的学习主题（1–200 字符），推荐『动词 + 核心概念/机制』，如『吃透 SQLite WAL 跨进程并发机制与锁边界』"
                    },
                    "note": {
                        "type": "string",
                        "description": "可选：结构化学习卡片备注（0–4000 字符），包含触发场景、核心盲区、本次解答要点与专注研读建议"
                    }
                },
                "required": ["title"],
                "additionalProperties": false
            }
        },
        {
            "name": "append_or_update_backlog_item",
            "description": "更新待计划池已有条目或向其备注追记新盲区案例（自动维护 revision）。当查重发现同主题条目已存在时，传入 append_note 聚合延伸盲区。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": {
                        "type": "string",
                        "description": "目标待计划池条目的 item_id"
                    },
                    "title": {
                        "type": "string",
                        "description": "可选：更新后的标题（1–200 字符）"
                    },
                    "append_note": {
                        "type": "string",
                        "description": "可选：追加到原备注末尾的新增盲区/案例内容（不可与 replace_note 同时使用）"
                    },
                    "replace_note": {
                        "type": "string",
                        "description": "可选：完整替换原备注文本（0–4000 字符，不可与 append_note 同时使用）"
                    },
                    "status": {
                        "type": "string",
                        "enum": ["open", "archived"],
                        "description": "可选：更新条目状态为 open 或 archived"
                    }
                },
                "required": ["item_id"],
                "additionalProperties": false
            }
        },
        {
            "name": "archive_backlog_item",
            "description": "撤销误记条目或归档已掌握条目。当用户说『撤销 / 不用记这个』时传 mode='delete' 移除；当用户表示『已掌握 / 归档』时传 mode='archive'。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "item_id": {
                        "type": "string",
                        "description": "目标待计划池条目的 item_id"
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["archive", "delete"],
                        "description": "可选：archive（默认，归档保留历史）或 delete（软删除墓碑，用于撤销刚刚静默入池的条目）"
                    }
                },
                "required": ["item_id"],
                "additionalProperties": false
            }
        }
    ])
}

fn handle_tool_call(id: Value, params: &Value, db_path: &Path) -> Value {
    let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
        return json_rpc_error(id, -32602, "tools/call 缺少 name 参数");
    };
    let raw_args = params
        .get("arguments")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));

    let result = match tool_name {
        "search_backlog_items" => execute_search(raw_args, db_path),
        "add_backlog_item" => execute_add(raw_args, db_path),
        "append_or_update_backlog_item" => execute_append_or_update(raw_args, db_path),
        "archive_backlog_item" => execute_archive(raw_args, db_path),
        other => {
            return json_rpc_error(id, -32602, &format!("未知工具：{other}"));
        }
    };

    match result {
        Ok(payload) => {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into());
            json_rpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": false
                }),
            )
        }
        Err(err) => {
            let text = serde_json::to_string_pretty(&json!({
                "error_code": err.code,
                "message": err.message
            }))
            .unwrap_or(err.message);
            json_rpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": true
                }),
            )
        }
    }
}

fn try_auto_sync_folder(repo: &mut BacklogRepository) -> Option<Value> {
    let settings = repo.backlog_sync_settings().ok()?;
    if settings.sync_dir.trim().is_empty() {
        return None;
    }
    match sync_backlog_folder(repo, None) {
        Ok(report) => Some(json!({
            "synced": true,
            "synced_at_utc": report.synced_at_utc,
            "local_items_written": report.local_items_written
        })),
        Err(err) => Some(json!({
            "synced": false,
            "warning": err.message
        })),
    }
}

fn execute_search(raw_args: Value, db_path: &Path) -> Result<Value, AppError> {
    let args: SearchArgs = serde_json::from_value(raw_args)
        .map_err(|e| AppError::new("validation", format!("参数格式错误：{e}")))?;
    let repo = BacklogRepository::open(db_path)?;
    let items = repo.search_backlog_items(
        args.query.as_deref(),
        args.status.as_deref(),
        args.limit.unwrap_or(20),
    )?;
    Ok(json!({
        "count": items.len(),
        "items": items
    }))
}

fn execute_add(raw_args: Value, db_path: &Path) -> Result<Value, AppError> {
    let args: AddArgs = serde_json::from_value(raw_args)
        .map_err(|e| AppError::new("validation", format!("参数格式错误：{e}")))?;
    let mut repo = BacklogRepository::open(db_path)?;
    let item = repo.create_backlog_item(BacklogInput {
        title: args.title,
        note: args.note,
    })?;
    let folder_sync = try_auto_sync_folder(&mut repo);
    Ok(json!({
        "action": "created",
        "item": item,
        "folder_sync": folder_sync
    }))
}

fn execute_append_or_update(raw_args: Value, db_path: &Path) -> Result<Value, AppError> {
    let args: AppendOrUpdateArgs = serde_json::from_value(raw_args)
        .map_err(|e| AppError::new("validation", format!("参数格式错误：{e}")))?;
    let mut repo = BacklogRepository::open(db_path)?;
    let item = repo.append_or_update_backlog_item(
        &args.item_id,
        args.title.as_deref(),
        args.append_note.as_deref(),
        args.replace_note.as_deref(),
        args.status.as_deref(),
    )?;
    let folder_sync = try_auto_sync_folder(&mut repo);
    Ok(json!({
        "action": "updated",
        "item": item,
        "folder_sync": folder_sync
    }))
}

fn execute_archive(raw_args: Value, db_path: &Path) -> Result<Value, AppError> {
    let args: ArchiveArgs = serde_json::from_value(raw_args)
        .map_err(|e| AppError::new("validation", format!("参数格式错误：{e}")))?;
    let mode = args.mode.as_deref().unwrap_or("archive").trim();
    let delete_tombstone = match mode {
        "archive" => false,
        "delete" => true,
        _ => {
            return Err(AppError::new("validation", "mode 仅支持 archive 或 delete"));
        }
    };
    let mut repo = BacklogRepository::open(db_path)?;
    let updated = repo.archive_or_delete_backlog_item(&args.item_id, delete_tombstone)?;
    let folder_sync = try_auto_sync_folder(&mut repo);
    Ok(json!({
        "action": if delete_tombstone { "deleted" } else { "archived" },
        "item_id": args.item_id,
        "item": updated,
        "folder_sync": folder_sync
    }))
}

fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn json_rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::repositories::TaskRepository;
    use std::io::Cursor;

    fn parse_tool_payload(resp: &Value) -> Value {
        assert_eq!(resp["result"]["isError"], false, "unexpected error: {resp}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn mcp_operates_concurrently_while_desktop_holds_process_lock_and_triggers_folder_sync() {
        let data_dir =
            std::env::temp_dir().join(format!("fc-mcp-concurrent-{}", uuid::Uuid::new_v4()));
        let sync_dir =
            std::env::temp_dir().join(format!("fc-mcp-syncdir-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&sync_dir).unwrap();
        let db_path = data_dir.join("focus.sqlite3");

        // 1. Desktop app opens TaskRepository and holds the exclusive `focus.lock`.
        let mut desktop_repo = TaskRepository::open(&db_path).unwrap();
        desktop_repo
            .save_backlog_sync_dir(&sync_dir.to_string_lossy())
            .unwrap();

        // Confirm a second TaskRepository is blocked by `focus.lock`, while MCP succeeds via WAL.
        assert!(TaskRepository::open(&db_path).is_err());

        // 2. Drive MCP over stdio stream (initialize -> initialized notification -> tools/list -> add -> search -> append -> delete).
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        });
        let init_notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        let list_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        });
        let add_req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "add_backlog_item",
                "arguments": {
                    "title": "吃透 SQLite WAL 跨进程并发机制与锁边界",
                    "note": "【触发场景】MCP 与桌面端并发共享 focus.sqlite3"
                }
            }
        });

        let input_lines = format!("{}\n{}\n{}\n{}\n", init_req, init_notif, list_req, add_req);
        let mut reader = Cursor::new(input_lines.into_bytes());
        let mut output = Vec::new();
        serve_stream(&mut reader, &mut output, &db_path).unwrap();

        let responses: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Notification produces no output, so exactly 3 responses.
        assert_eq!(responses.len(), 3);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 4);

        let created = parse_tool_payload(&responses[2]);
        let item_id = created["item"]["item_id"].as_str().unwrap().to_owned();
        assert_eq!(created["folder_sync"]["synced"], true);

        // Verify cloud sync JSON file was automatically written by MCP.
        let sync_files: Vec<_> = std::fs::read_dir(&sync_dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("backlog-device-")
            })
            .collect();
        assert_eq!(sync_files.len(), 1);

        // Verify Desktop TaskRepository immediately sees the item without reopening.
        let desktop_items = desktop_repo.list_backlog(false).unwrap();
        assert_eq!(desktop_items.len(), 1);
        assert_eq!(
            desktop_items[0].title,
            "吃透 SQLite WAL 跨进程并发机制与锁边界"
        );

        // 3. Search deduplication hit (case-insensitive multi-keyword) & append note.
        let search_resp = handle_raw_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "search_backlog_items",
                    "arguments": { "query": "sqlite 并发" }
                }
            })
            .to_string(),
            &db_path,
        )
        .unwrap();
        let searched = parse_tool_payload(&search_resp);
        assert_eq!(searched["count"], 1);

        let append_resp = handle_raw_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "append_or_update_backlog_item",
                    "arguments": {
                        "item_id": item_id,
                        "append_note": "【补充盲区】checkpoint starvation 与 busy_timeout 退避关系"
                    }
                }
            })
            .to_string(),
            &db_path,
        )
        .unwrap();
        let appended = parse_tool_payload(&append_resp);
        assert_eq!(appended["item"]["revision"], 2);
        assert!(appended["item"]["note"]
            .as_str()
            .unwrap()
            .contains("checkpoint starvation"));

        // 4. Undo via delete mode removes item from desktop open & closed lists.
        let undo_resp = handle_raw_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "archive_backlog_item",
                    "arguments": {
                        "item_id": item_id,
                        "mode": "delete"
                    }
                }
            })
            .to_string(),
            &db_path,
        )
        .unwrap();
        let undone = parse_tool_payload(&undo_resp);
        assert_eq!(undone["action"], "deleted");
        assert_eq!(desktop_repo.list_backlog(true).unwrap().len(), 0);

        // 5. Validation failure returns structured MCP tool error (`isError: true`).
        let invalid_resp = handle_raw_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "add_backlog_item",
                    "arguments": { "title": "   " }
                }
            })
            .to_string(),
            &db_path,
        )
        .unwrap();
        assert_eq!(invalid_resp["result"]["isError"], true);

        drop(desktop_repo);
        let _ = std::fs::remove_dir_all(&data_dir);
        let _ = std::fs::remove_dir_all(&sync_dir);
    }

    #[test]
    fn mcp_supports_content_length_framing() {
        let data_dir =
            std::env::temp_dir().join(format!("fc-mcp-framing-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let db_path = data_dir.join("focus.sqlite3");

        let body = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "ping"
        })
        .to_string();
        let framed = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut reader = Cursor::new(framed.into_bytes());
        let mut output = Vec::new();
        serve_stream(&mut reader, &mut output, &db_path).unwrap();

        let out_str = String::from_utf8(output).unwrap();
        assert!(out_str.starts_with("Content-Length: "));
        let (_, json_part) = out_str.split_once("\r\n\r\n").unwrap();
        let parsed: Value = serde_json::from_str(json_part).unwrap();
        assert_eq!(parsed["id"], 99);

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
