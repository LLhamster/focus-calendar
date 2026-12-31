use crate::reports::{ExecutionNote, HistorySegment};
use crate::tasks::{AppError, Task};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

pub const EXPORT_SCHEMA_VERSION: u32 = 1;
pub const STATS_ALGORITHM_VERSION: &str = "1.0.0";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub output_dir: String,
    pub start_date: String,
    pub end_date: String,
    pub time_zone: String,
    pub task_id: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportResult {
    pub export_id: String,
    pub file_path: String,
    pub tasks_count: usize,
    pub sessions_count: usize,
    pub events_count: usize,
    pub active_notes_count: usize,
    pub total_effective_focus_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportSessionRecord {
    pub session_id: String,
    pub task_id: String,
    pub device_id: String,
    pub state: String,
    pub title_snapshot: String,
    pub expected_outcome_snapshot: String,
    pub description_snapshot: String,
    pub target_ms_snapshot: i64,
    pub focus_target_ms: i64,
    pub planned_start_snapshot: Option<String>,
    pub planned_end_snapshot: Option<String>,
    pub all_day_start_snapshot: Option<String>,
    pub all_day_end_snapshot: Option<String>,
    pub time_zone_snapshot: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub confirmed_active_ms: i64,
    pub range_effective_ms: i64,
    pub excluded_from_focus_totals: bool,
    pub segments: Vec<HistorySegment>,
    pub active_notes: Vec<ExecutionNote>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportEventRecord {
    pub schema_version: i64,
    pub event_id: String,
    pub operation_id: String,
    pub event_index: i64,
    pub event_type: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub segment_id: Option<String>,
    pub device_id: String,
    pub device_sequence: i64,
    pub occurred_at: String,
    pub recorded_at: String,
    pub display_time_zone: String,
    pub origin: String,
    pub actor: String,
    pub context_only: bool,
    pub payload: serde_json::Value,
}

pub struct ExportSnapshot {
    pub device_id: String,
    pub start_date: String,
    pub end_date: String,
    pub time_zone: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub task_id: Option<String>,
    pub tasks: Vec<Task>,
    pub sessions: Vec<ExportSessionRecord>,
    pub events: Vec<ExportEventRecord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskSummary {
    pub task_id: String,
    pub title: String,
    pub manual_status: String,
    pub planned_target_ms: i64,
    pub effective_focus_ms: i64,
    pub target_duration_ratio: Option<f64>,
    pub completed_cycles: usize,
    pub early_end_count: usize,
    pub cancelled_session_count: usize,
    pub pause_count: usize,
    pub determined_pause_ms: Option<i64>,
    pub start_delay_ms: Option<i64>,
    pub recovery_corrected_ms: i64,
    pub overlap_detected: bool,
    pub data_quality_flags: Vec<String>,
    pub latest_outcomes: Vec<String>,
    pub latest_ratings: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportSummary {
    pub stats_algorithm_version: &'static str,
    pub start_date: String,
    pub end_date: String,
    pub time_zone: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub task_id: Option<String>,
    pub selected_task_count: usize,
    pub completed_task_count: usize,
    pub task_completion_rate: Option<f64>,
    pub task_completion_definition: &'static str,
    pub total_planned_target_ms: i64,
    pub total_effective_focus_ms: i64,
    pub target_duration_ratio: Option<f64>,
    pub completed_cycles: usize,
    pub early_end_count: usize,
    pub cancelled_session_count: usize,
    pub pause_count: usize,
    pub determined_pause_ms: Option<i64>,
    pub recovery_corrected_count: usize,
    pub recovery_corrected_ms: i64,
    pub overlap_detected: bool,
    pub tasks: Vec<TaskSummary>,
}

#[derive(Debug, Serialize)]
struct ManifestFileEntry {
    path: String,
    size_bytes: usize,
    sha256: String,
}

#[derive(Debug, Serialize)]
struct ExportManifest {
    export_schema_version: u32,
    app_version: &'static str,
    export_id: String,
    generated_at: String,
    stats_algorithm_version: &'static str,
    range: serde_json::Value,
    device_scope: String,
    device_id: String,
    coverage: Vec<serde_json::Value>,
    counts: serde_json::Value,
    files: Vec<ManifestFileEntry>,
}

pub fn build_and_write_export(
    snapshot: &ExportSnapshot,
    output_dir: &Path,
    overwrite: bool,
    export_id: &str,
) -> Result<ExportResult, AppError> {
    if !output_dir.exists() {
        return Err(AppError::new(
            "invalid_path",
            "导出目录不存在，请选择有效目录",
        ));
    }
    if !output_dir.is_dir() {
        return Err(AppError::new("invalid_path", "导出路径不是目录"));
    }
    let compact_date = snapshot.start_date.replace('-', "");
    let short_id: String = export_id.chars().filter(|c| *c != '-').take(12).collect();
    let base_name = format!("focus-export-{compact_date}-{short_id}");
    let final_path = output_dir.join(format!("{base_name}.zip"));
    if final_path.exists() && !overwrite {
        return Err(AppError::new(
            "file_exists",
            format!("目标文件已存在：{}", final_path.display()),
        ));
    }

    let summary = compute_summary(snapshot);
    let tasks_jsonl = to_jsonl(&snapshot.tasks)?;
    let sessions_jsonl = to_jsonl(&snapshot.sessions)?;
    let events_jsonl = to_jsonl(&snapshot.events)?;
    let summary_json = serde_json::to_string_pretty(&summary)
        .map_err(|e| AppError::new("serialization", e.to_string()))?;
    let report_md = render_markdown_report(snapshot, &summary);

    let payload_files: Vec<(&str, Vec<u8>)> = vec![
        ("tasks.jsonl", tasks_jsonl.into_bytes()),
        ("sessions.jsonl", sessions_jsonl.into_bytes()),
        ("events.jsonl", events_jsonl.into_bytes()),
        ("summary.json", summary_json.into_bytes()),
        ("report.md", report_md.into_bytes()),
    ];

    let manifest_files: Vec<ManifestFileEntry> = payload_files
        .iter()
        .map(|(name, bytes)| ManifestFileEntry {
            path: format!("{base_name}/{name}"),
            size_bytes: bytes.len(),
            sha256: sha256_hex(bytes),
        })
        .collect();

    let context_only_events = snapshot.events.iter().filter(|e| e.context_only).count();
    let active_notes_count: usize = snapshot.sessions.iter().map(|s| s.active_notes.len()).sum();
    let generated_at = chrono::Utc::now().to_rfc3339();
    let manifest = ExportManifest {
        export_schema_version: EXPORT_SCHEMA_VERSION,
        app_version: env!("CARGO_PKG_VERSION"),
        export_id: export_id.to_owned(),
        generated_at,
        stats_algorithm_version: STATS_ALGORITHM_VERSION,
        range: serde_json::json!({
            "start_date": snapshot.start_date,
            "end_date": snapshot.end_date,
            "time_zone": snapshot.time_zone,
            "start_ms": snapshot.start_ms,
            "end_ms": snapshot.end_ms,
            "boundary_rule": "half_open_[start,end)",
            "task_id": snapshot.task_id,
        }),
        device_scope: "local_only".into(),
        device_id: snapshot.device_id.clone(),
        coverage: vec![serde_json::json!({
            "device_id": snapshot.device_id,
            "from_utc": millis_to_rfc3339(snapshot.start_ms),
            "to_utc": millis_to_rfc3339(snapshot.end_ms),
            "level": "full_local",
        })],
        counts: serde_json::json!({
            "tasks": snapshot.tasks.len(),
            "sessions": snapshot.sessions.len(),
            "events": snapshot.events.len(),
            "context_only_events": context_only_events,
            "active_notes": active_notes_count,
        }),
        files: manifest_files,
    };
    let manifest_bytes = serde_json::to_string_pretty(&manifest)
        .map_err(|e| AppError::new("serialization", e.to_string()))?
        .into_bytes();

    let mut zip_entries: Vec<(String, &[u8])> = Vec::with_capacity(payload_files.len() + 1);
    zip_entries.push((format!("{base_name}/manifest.json"), &manifest_bytes));
    for (name, bytes) in &payload_files {
        zip_entries.push((format!("{base_name}/{name}"), bytes.as_slice()));
    }

    let temp_path = output_dir.join(format!(".{base_name}-{}.tmp", uuid::Uuid::new_v4()));
    let write_result = write_zip_atomic(&temp_path, &final_path, overwrite, &zip_entries);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }

    Ok(ExportResult {
        export_id: export_id.to_owned(),
        file_path: final_path.to_string_lossy().into_owned(),
        tasks_count: snapshot.tasks.len(),
        sessions_count: snapshot.sessions.len(),
        events_count: snapshot.events.len(),
        active_notes_count,
        total_effective_focus_ms: summary.total_effective_focus_ms,
    })
}

fn to_jsonl<T: Serialize>(items: &[T]) -> Result<String, AppError> {
    let mut output = String::new();
    for item in items {
        let line = serde_json::to_string(item)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        output.push_str(&line);
        output.push('\n');
    }
    Ok(output)
}

pub(crate) fn compute_summary(snapshot: &ExportSnapshot) -> ExportSummary {
    let mut task_sessions: BTreeMap<&str, Vec<&ExportSessionRecord>> = BTreeMap::new();
    for session in &snapshot.sessions {
        task_sessions
            .entry(session.task_id.as_str())
            .or_default()
            .push(session);
    }
    let mut task_events: BTreeMap<&str, Vec<&ExportEventRecord>> = BTreeMap::new();
    for event in &snapshot.events {
        if let Some(tid) = event.task_id.as_deref() {
            task_events.entry(tid).or_default().push(event);
        }
    }

    let mut all_valid_intervals: Vec<(i64, i64)> = Vec::new();
    let mut task_summaries = Vec::with_capacity(snapshot.tasks.len());
    let mut total_planned_target_ms = 0i64;
    let mut total_effective_focus_ms = 0i64;
    let mut completed_task_count = 0usize;
    let mut completed_cycles = 0usize;
    let mut early_end_count = 0usize;
    let mut cancelled_session_count = 0usize;
    let mut pause_count = 0usize;
    let mut total_determined_pause_ms = 0i64;
    let mut any_determined_pause = false;
    let mut recovery_corrected_count = 0usize;
    let mut recovery_corrected_ms = 0i64;

    for task in &snapshot.tasks {
        total_planned_target_ms = total_planned_target_ms.saturating_add(task.target_ms);
        if task.status == "completed" {
            completed_task_count += 1;
        }
        let sessions = task_sessions
            .get(task.task_id.as_str())
            .cloned()
            .unwrap_or_default();
        let events = task_events
            .get(task.task_id.as_str())
            .cloned()
            .unwrap_or_default();

        let mut t_effective = 0i64;
        let mut t_completed_cycles = 0usize;
        let mut t_early_end = 0usize;
        let mut t_cancelled = 0usize;
        let mut t_recovery_ms = 0i64;
        let mut t_intervals: Vec<(i64, i64)> = Vec::new();
        let mut latest_outcomes = Vec::new();
        let mut latest_ratings = Vec::new();

        for s in &sessions {
            t_effective += s.range_effective_ms;
            if s.excluded_from_focus_totals {
                t_cancelled += 1;
            } else {
                for seg in &s.segments {
                    if seg.valid && seg.active_ms > 0 {
                        let start = seg.started_at.max(snapshot.start_ms);
                        let end = seg.ended_at.min(snapshot.end_ms);
                        if end > start {
                            t_intervals.push((start, end));
                            all_valid_intervals.push((start, end));
                        }
                    }
                    if seg.valid && seg.recovery_reason.is_some() {
                        t_recovery_ms += seg.active_ms;
                    }
                }
            }
            if s.end_reason.as_deref() == Some("completed")
                && s.ended_at
                    .is_some_and(|e| e >= snapshot.start_ms && e < snapshot.end_ms)
            {
                t_completed_cycles += 1;
            }
            if s.end_reason.as_deref() == Some("early_end")
                && s.ended_at
                    .is_some_and(|e| e >= snapshot.start_ms && e < snapshot.end_ms)
            {
                t_early_end += 1;
            }
            for note in &s.active_notes {
                if note.category == "outcome" {
                    latest_outcomes.push(note.content.clone());
                }
                if let Some(score) = note.rating {
                    latest_ratings.push(score);
                }
            }
        }

        let t_pause_count = events
            .iter()
            .filter(|e| !e.context_only && e.event_type == "focus_paused")
            .count();
        let t_recovery_events = events
            .iter()
            .filter(|e| !e.context_only && e.event_type == "duration_corrected")
            .count();
        let t_determined_pause = compute_determined_pause_ms(&events);
        if let Some(ms) = t_determined_pause {
            total_determined_pause_ms += ms;
            any_determined_pause = true;
        }
        let start_delay_ms = compute_start_delay_ms(task, &sessions);
        let t_overlap = has_overlap(&mut t_intervals);

        let mut flags = vec!["coverage:full_local".to_string()];
        if t_cancelled > 0 {
            flags.push("has_cancelled_sessions".into());
        }
        if t_recovery_ms > 0 || t_recovery_events > 0 {
            flags.push("has_recovery_correction".into());
        }
        if t_overlap {
            flags.push("has_time_overlap".into());
        }

        total_effective_focus_ms += t_effective;
        completed_cycles += t_completed_cycles;
        early_end_count += t_early_end;
        cancelled_session_count += t_cancelled;
        pause_count += t_pause_count;
        recovery_corrected_count += t_recovery_events;
        recovery_corrected_ms += t_recovery_ms;

        task_summaries.push(TaskSummary {
            task_id: task.task_id.clone(),
            title: task.title.clone(),
            manual_status: task.status.clone(),
            planned_target_ms: task.target_ms,
            effective_focus_ms: t_effective,
            target_duration_ratio: if task.target_ms > 0 {
                Some(t_effective as f64 / task.target_ms as f64)
            } else {
                None
            },
            completed_cycles: t_completed_cycles,
            early_end_count: t_early_end,
            cancelled_session_count: t_cancelled,
            pause_count: t_pause_count,
            determined_pause_ms: t_determined_pause,
            start_delay_ms,
            recovery_corrected_ms: t_recovery_ms,
            overlap_detected: t_overlap,
            data_quality_flags: flags,
            latest_outcomes,
            latest_ratings,
        });
    }

    let selected_task_count = snapshot.tasks.len();
    let overlap_detected = has_overlap(&mut all_valid_intervals);
    ExportSummary {
        stats_algorithm_version: STATS_ALGORITHM_VERSION,
        start_date: snapshot.start_date.clone(),
        end_date: snapshot.end_date.clone(),
        time_zone: snapshot.time_zone.clone(),
        start_ms: snapshot.start_ms,
        end_ms: snapshot.end_ms,
        task_id: snapshot.task_id.clone(),
        selected_task_count,
        completed_task_count,
        task_completion_rate: if selected_task_count > 0 {
            Some(completed_task_count as f64 / selected_task_count as f64)
        } else {
            None
        },
        task_completion_definition: "manual_task_status_completed_over_selected_tasks",
        total_planned_target_ms,
        total_effective_focus_ms,
        target_duration_ratio: if total_planned_target_ms > 0 {
            Some(total_effective_focus_ms as f64 / total_planned_target_ms as f64)
        } else {
            None
        },
        completed_cycles,
        early_end_count,
        cancelled_session_count,
        pause_count,
        determined_pause_ms: if any_determined_pause {
            Some(total_determined_pause_ms)
        } else {
            None
        },
        recovery_corrected_count,
        recovery_corrected_ms,
        overlap_detected,
        tasks: task_summaries,
    }
}

fn compute_determined_pause_ms(events: &[&ExportEventRecord]) -> Option<i64> {
    let mut paused_at_by_session: BTreeMap<&str, i64> = BTreeMap::new();
    let mut total = 0i64;
    let mut found = false;
    for event in events {
        let Some(sid) = event.session_id.as_deref() else {
            continue;
        };
        let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&event.occurred_at) else {
            continue;
        };
        let ts = dt.timestamp_millis();
        match event.event_type.as_str() {
            "focus_paused" => {
                paused_at_by_session.insert(sid, ts);
            }
            "focus_resumed" => {
                if let Some(start_ts) = paused_at_by_session.remove(sid) {
                    if !event.context_only && ts >= start_ts {
                        total += ts - start_ts;
                        found = true;
                    }
                }
            }
            "recovery_required" | "session_ended" | "session_cancelled" => {
                paused_at_by_session.remove(sid);
            }
            _ => {}
        }
    }
    if found {
        Some(total)
    } else {
        None
    }
}

fn compute_start_delay_ms(task: &Task, sessions: &[&ExportSessionRecord]) -> Option<i64> {
    let planned_start = task.planned_start_utc.as_deref()?;
    let planned_ms = chrono::DateTime::parse_from_rfc3339(planned_start)
        .ok()?
        .timestamp_millis();
    let first_start = sessions.iter().map(|s| s.started_at).min()?;
    Some(first_start - planned_ms)
}

fn has_overlap(intervals: &mut [(i64, i64)]) -> bool {
    intervals.sort_by_key(|(s, e)| (*s, *e));
    for pair in intervals.windows(2) {
        if pair[1].0 < pair[0].1 {
            return true;
        }
    }
    false
}

fn render_markdown_report(snapshot: &ExportSnapshot, summary: &ExportSummary) -> String {
    let mut md = String::new();
    md.push_str("# Focus Calendar 执行报告\n\n");
    md.push_str(&format!(
        "- 统计口径版本：`{}`（导出格式 v{}）\n",
        summary.stats_algorithm_version, EXPORT_SCHEMA_VERSION
    ));
    md.push_str(&format!(
        "- 报告范围：`{}` 至 `{}`（时区 `{}`，半开区间 `[start, end)`）\n",
        snapshot.start_date, snapshot.end_date, snapshot.time_zone
    ));
    md.push_str("- 数据覆盖：`full_local`（仅包含本机记录；不含未同步的其他设备日志）\n\n");

    md.push_str("## 总体统计\n\n");
    md.push_str(&format!(
        "- 所选任务总数：{}，手动标记完成：{}，任务完成率：{}\n",
        summary.selected_task_count,
        summary.completed_task_count,
        summary
            .task_completion_rate
            .map(|r| format!("{:.1}%", r * 100.0))
            .unwrap_or_else(|| "未知（无所选任务）".into())
    ));
    md.push_str(&format!(
        "- 区间有效专注：{}（目标时长总计 {}，目标时长达成比例：{}）\n",
        format_ms(summary.total_effective_focus_ms),
        format_ms(summary.total_planned_target_ms),
        summary
            .target_duration_ratio
            .map(|r| format!("{:.1}%", r * 100.0))
            .unwrap_or_else(|| "未知".into())
    ));
    md.push_str(&format!(
        "- 完整周期：{}，提前结束：{}，取消周期（不计有效统计）：{}\n",
        summary.completed_cycles, summary.early_end_count, summary.cancelled_session_count
    ));
    md.push_str(&format!(
        "- 暂停次数：{}，可确定暂停时长：{}\n",
        summary.pause_count,
        summary
            .determined_pause_ms
            .map(format_ms)
            .unwrap_or_else(|| "未知".into())
    ));
    md.push_str(&format!(
        "- 恢复修正：{} 次（用户确认补计 {}）；时间重叠检测：{}\n\n",
        summary.recovery_corrected_count,
        format_ms(summary.recovery_corrected_ms),
        if summary.overlap_detected {
            "检测到重叠片段（已按原记录保留）"
        } else {
            "无"
        }
    ));

    md.push_str("## 任务执行明细\n\n");
    if summary.tasks.is_empty() {
        md.push_str("所选范围内暂无任务记录。\n\n");
    } else {
        md.push_str("| 任务 | 手动状态 | 有效专注 | 目标时长 | 时长达成比例 | 完整周期 | 提前结束 | 取消 | 暂停 |\n");
        md.push_str("| --- | --- | --- | --- | --- | ---: | ---: | ---: | ---: |\n");
        for t in &summary.tasks {
            let ratio = t
                .target_duration_ratio
                .map(|r| format!("{:.1}%", r * 100.0))
                .unwrap_or_else(|| "-".into());
            md.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                escape_md_inline(&t.title),
                if t.manual_status == "completed" {
                    "已完成"
                } else {
                    "待完成"
                },
                format_ms(t.effective_focus_ms),
                format_ms(t.planned_target_ms),
                ratio,
                t.completed_cycles,
                t.early_end_count,
                t.cancelled_session_count,
                t.pause_count
            ));
        }
        md.push('\n');
        for t in &summary.tasks {
            if !t.latest_outcomes.is_empty() || !t.latest_ratings.is_empty() {
                md.push_str(&format!("### {}\n\n", escape_md_inline(&t.title)));
                if !t.latest_ratings.is_empty() {
                    let scores: Vec<String> =
                        t.latest_ratings.iter().map(|s| format!("{s}/5")).collect();
                    md.push_str(&format!(
                        "- 主观专注评分（用户自述）：{}\n",
                        scores.join("、")
                    ));
                }
                for outcome in &t.latest_outcomes {
                    md.push_str(&format!(
                        "- 实际产出（用户自述）：{}\n",
                        escape_md_inline(outcome)
                    ));
                }
                md.push('\n');
            }
        }
    }

    md.push_str("## 说明\n\n");
    md.push_str("- 本报告由本地程序基于一致性 SQLite 快照生成，未使用模型推断。\n");
    md.push_str("- 区分“手动任务完成状态”、“用户自述产出”与“目标时长达成比例”；取消周期与未确认异常间隙均排除有效统计。\n");
    md
}

fn escape_md_inline(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '`' => out.push_str("\\`"),
            '\r' => {}
            '\n' => out.push_str("<br>"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_ms(ms: i64) -> String {
    let secs = ms / 1000;
    format!("{} 分 {} 秒", secs / 60, secs % 60)
}

fn millis_to_rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.to_rfc3339())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".into())
}

fn write_zip_atomic(
    temp_path: &Path,
    final_path: &Path,
    overwrite: bool,
    entries: &[(String, &[u8])],
) -> Result<(), AppError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp_path)
        .map_err(|e| AppError::new("io", format!("无法创建导出临时文件：{e}")))?;
    write_zip_stream(&mut file, entries)
        .map_err(|e| AppError::new("io", format!("写入导出包失败：{e}")))?;
    file.sync_all()
        .map_err(|e| AppError::new("io", format!("刷新导出文件失败：{e}")))?;
    drop(file);

    if final_path.exists() {
        if !overwrite {
            return Err(AppError::new(
                "file_exists",
                format!("目标文件已存在：{}", final_path.display()),
            ));
        }
        fs::remove_file(final_path)
            .map_err(|e| AppError::new("io", format!("覆盖已有导出文件失败：{e}")))?;
    }
    fs::rename(temp_path, final_path)
        .map_err(|e| AppError::new("io", format!("保存导出文件失败：{e}")))?;
    Ok(())
}

fn write_zip_stream<W: Write>(writer: &mut W, entries: &[(String, &[u8])]) -> std::io::Result<()> {
    struct CentralDirRecord {
        name: Vec<u8>,
        crc: u32,
        size: u32,
        offset: u32,
    }
    let mut offset: u32 = 0;
    let mut records = Vec::with_capacity(entries.len());

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let size = u32::try_from(data.len()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "Entry exceeds 4 GiB")
        })?;
        let crc = crc32_ieee(data);
        // Local file header (30 bytes + name)
        writer.write_all(&0x0403_4b50u32.to_le_bytes())?;
        writer.write_all(&20u16.to_le_bytes())?; // version needed 2.0
        writer.write_all(&0x0800u16.to_le_bytes())?; // UTF-8 filename flag
        writer.write_all(&0u16.to_le_bytes())?; // method: stored
        writer.write_all(&0u16.to_le_bytes())?; // mod time
        writer.write_all(&0u16.to_le_bytes())?; // mod date
        writer.write_all(&crc.to_le_bytes())?;
        writer.write_all(&size.to_le_bytes())?;
        writer.write_all(&size.to_le_bytes())?;
        writer.write_all(&(name_bytes.len() as u16).to_le_bytes())?;
        writer.write_all(&0u16.to_le_bytes())?; // extra len
        writer.write_all(name_bytes)?;
        writer.write_all(data)?;

        records.push(CentralDirRecord {
            name: name_bytes.to_vec(),
            crc,
            size,
            offset,
        });
        offset = offset
            .checked_add(30 + name_bytes.len() as u32 + size)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "Archive exceeds 4 GiB")
            })?;
    }

    let central_start = offset;
    let mut central_size: u32 = 0;
    for rec in &records {
        writer.write_all(&0x0201_4b50u32.to_le_bytes())?;
        writer.write_all(&20u16.to_le_bytes())?; // version made by
        writer.write_all(&20u16.to_le_bytes())?; // version needed
        writer.write_all(&0x0800u16.to_le_bytes())?; // UTF-8 flag
        writer.write_all(&0u16.to_le_bytes())?; // stored
        writer.write_all(&0u16.to_le_bytes())?;
        writer.write_all(&0u16.to_le_bytes())?;
        writer.write_all(&rec.crc.to_le_bytes())?;
        writer.write_all(&rec.size.to_le_bytes())?;
        writer.write_all(&rec.size.to_le_bytes())?;
        writer.write_all(&(rec.name.len() as u16).to_le_bytes())?;
        writer.write_all(&0u16.to_le_bytes())?; // extra len
        writer.write_all(&0u16.to_le_bytes())?; // comment len
        writer.write_all(&0u16.to_le_bytes())?; // disk start
        writer.write_all(&0u16.to_le_bytes())?; // internal attr
        writer.write_all(&0u32.to_le_bytes())?; // external attr
        writer.write_all(&rec.offset.to_le_bytes())?;
        writer.write_all(&rec.name)?;
        central_size += 46 + rec.name.len() as u32;
    }

    // End of central directory record (22 bytes)
    let count = records.len() as u16;
    writer.write_all(&0x0605_4b50u32.to_le_bytes())?;
    writer.write_all(&0u16.to_le_bytes())?;
    writer.write_all(&0u16.to_le_bytes())?;
    writer.write_all(&count.to_le_bytes())?;
    writer.write_all(&count.to_le_bytes())?;
    writer.write_all(&central_size.to_le_bytes())?;
    writer.write_all(&central_start.to_le_bytes())?;
    writer.write_all(&0u16.to_le_bytes())?;
    writer.flush()
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = sha256_bytes(data);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
