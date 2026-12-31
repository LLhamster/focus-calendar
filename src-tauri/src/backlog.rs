use crate::auth::{
    ensure_valid_access_token, percent_encode, CredentialStore, HttpTransport, OAuthEndpoints,
};
use crate::cross_device::FC_SCHEMA_VERSION;
use crate::database::repositories::{BacklogSyncStore, TaskRepository};
use crate::google_sync::{CalendarApiEndpoints, GoogleEvent};
use crate::tasks::AppError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const BACKLOG_SYNC_SCHEMA_VERSION: u32 = 1;
const DEVICE_FILE_PREFIX: &str = "backlog-device-";
const DEVICE_FILE_SUFFIX: &str = ".json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BacklogItem {
    pub item_id: String,
    pub title: String,
    pub note: String,
    pub status: String,
    pub promoted_task_id: Option<String>,
    pub origin_device_id: String,
    pub revision: i64,
    pub created_at_utc: i64,
    pub updated_at_utc: i64,
    pub deleted_at_utc: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BacklogInput {
    pub title: String,
    #[serde(default)]
    pub note: String,
}

impl BacklogInput {
    pub fn validate(mut self) -> Result<Self, AppError> {
        self.title = self.title.trim().to_owned();
        self.note = self.note.trim().to_owned();
        if self.title.is_empty() || self.title.chars().count() > 200 {
            return Err(AppError::new("validation", "待计划内容需为 1–200 个字符"));
        }
        if self.note.chars().count() > 4000 {
            return Err(AppError::new("validation", "备注不能超过 4000 个字符"));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BacklogSyncSettings {
    pub sync_dir: String,
    pub last_synced_at: Option<String>,
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedCloudFolder {
    pub provider: String,
    pub suggested_dir: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BacklogSyncReport {
    pub channel: String,
    pub files_scanned: usize,
    pub items_imported: usize,
    pub items_updated: usize,
    pub local_items_written: usize,
    pub synced_at_utc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeviceBacklogFile {
    schema_version: u32,
    device_id: String,
    exported_at_utc: i64,
    items: Vec<BacklogItem>,
}

pub fn backlog_event_id(item_id: &str) -> String {
    let hex: String = item_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("fcblg{hex}")
}

/// Returns true if `remote` should win over `local` under deterministic LWW + revision tie-breaker.
pub fn remote_wins(local: &BacklogItem, remote: &BacklogItem) -> bool {
    (
        remote.updated_at_utc,
        remote.revision,
        remote.origin_device_id.as_str(),
    ) > (
        local.updated_at_utc,
        local.revision,
        local.origin_device_id.as_str(),
    )
}

/// Detect common local cloud-drive sync folders (Google Drive, OneDrive, iCloud Drive, Nutstore).
pub fn detect_cloud_sync_dirs() -> Vec<DetectedCloudFolder> {
    let mut found = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut push_if_exists = |provider: &str, base: PathBuf| {
        if base.is_dir() {
            let suggested = base.join("FocusCalendarSync");
            let key = suggested.to_string_lossy().to_lowercase();
            if seen.insert(key) {
                found.push(DetectedCloudFolder {
                    provider: provider.to_owned(),
                    suggested_dir: suggested.to_string_lossy().into_owned(),
                });
            }
        }
    };

    // Windows Google Drive for Desktop mount points & standard folders
    for drive in ["G", "H", "I", "D", "E"] {
        for sub in ["我的云端硬盘", "My Drive"] {
            push_if_exists(
                "Google Drive（谷歌云盘）",
                PathBuf::from(format!("{drive}:\\{sub}")),
            );
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let home = PathBuf::from(&profile);
        push_if_exists("Google Drive（谷歌云盘）", home.join("Google Drive"));
        push_if_exists("OneDrive", home.join("OneDrive"));
        push_if_exists("iCloud Drive", home.join("iCloudDrive"));
        push_if_exists("坚果云", home.join("Documents").join("Nutstore"));
    }
    if let Ok(onedrive) = std::env::var("OneDrive") {
        if !onedrive.trim().is_empty() {
            push_if_exists("OneDrive", PathBuf::from(onedrive));
        }
    }
    if let Ok(home_unix) = std::env::var("HOME") {
        let home = PathBuf::from(&home_unix);
        push_if_exists(
            "Google Drive（谷歌云盘）",
            home.join("Library").join("CloudStorage"),
        );
        push_if_exists("Google Drive（谷歌云盘）", home.join("Google Drive"));
        push_if_exists(
            "iCloud Drive",
            home.join("Library")
                .join("Mobile Documents")
                .join("com~apple~CloudDocs"),
        );
        push_if_exists("OneDrive", home.join("OneDrive"));
    }
    found
}

fn sanitize_device_filename(device_id: &str) -> String {
    let clean: String = device_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!("{DEVICE_FILE_PREFIX}{clean}{DEVICE_FILE_SUFFIX}")
}

/// Synchronize backlog items through a local cloud-synced folder (e.g., Google Drive / OneDrive / iCloud).
/// Each device only writes its own `backlog-device-<id>.json` file and reads peers' files to avoid conflicts.
pub fn sync_backlog_folder<S: BacklogSyncStore>(
    repo: &mut S,
    sync_dir_override: Option<&str>,
) -> Result<BacklogSyncReport, AppError> {
    let settings = repo.backlog_sync_settings()?;
    let sync_dir_str = sync_dir_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(settings.sync_dir.trim());
    if sync_dir_str.is_empty() {
        return Err(AppError::new(
            "validation",
            "请先配置同步目录（例如 Google Drive、OneDrive 或坚果云同步文件夹）",
        ));
    }
    let dir = Path::new(sync_dir_str);
    if !dir.is_absolute() {
        return Err(AppError::new("validation", "同步目录必须是绝对路径"));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| AppError::new("io", format!("无法访问或创建同步目录：{e}")))?;

    let own_file_name = sanitize_device_filename(&settings.device_id);
    let mut files_scanned = 0usize;
    let mut incoming = Vec::new();

    let entries = std::fs::read_dir(dir)
        .map_err(|e| AppError::new("io", format!("读取同步目录失败：{e}")))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(DEVICE_FILE_PREFIX)
            || !name.ends_with(DEVICE_FILE_SUFFIX)
            || name == own_file_name
        {
            continue;
        }
        files_scanned += 1;
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<DeviceBacklogFile>(&raw) else {
            continue;
        };
        if parsed.schema_version != BACKLOG_SYNC_SCHEMA_VERSION {
            continue;
        }
        incoming.extend(parsed.items);
    }

    let (items_imported, items_updated) = repo.merge_backlog_items(&incoming)?;
    let all_items = repo.list_backlog_all_for_sync()?;

    let now_ms = chrono::Utc::now().timestamp_millis();
    let payload = DeviceBacklogFile {
        schema_version: BACKLOG_SYNC_SCHEMA_VERSION,
        device_id: settings.device_id.clone(),
        exported_at_utc: now_ms,
        items: all_items,
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| AppError::new("serialization", e.to_string()))?;

    // Atomic temp-file write + rename so cloud sync clients never upload partial JSON.
    let target = dir.join(&own_file_name);
    let temp = dir.join(format!(".{own_file_name}.tmp-{}", uuid::Uuid::new_v4()));
    std::fs::write(&temp, json.as_bytes())
        .map_err(|e| AppError::new("io", format!("写入同步文件失败：{e}")))?;
    if let Err(rename_err) = std::fs::rename(&temp, &target) {
        // On Windows, rename over an existing file can fail if locked momentarily; fall back to copy + remove.
        if let Err(copy_err) = std::fs::copy(&temp, &target) {
            let _ = std::fs::remove_file(&temp);
            return Err(AppError::new(
                "io",
                format!("更新同步文件失败：{rename_err}; {copy_err}"),
            ));
        }
        let _ = std::fs::remove_file(&temp);
    }

    let synced_at_utc = chrono::Utc::now().to_rfc3339();
    repo.record_backlog_sync_time(&synced_at_utc)?;

    Ok(BacklogSyncReport {
        channel: "folder".into(),
        files_scanned,
        items_imported,
        items_updated,
        local_items_written: payload.items.len(),
        synced_at_utc,
    })
}

#[derive(Deserialize)]
struct EventsListResp {
    #[serde(default)]
    items: Vec<GoogleEvent>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

fn parse_backlog_from_event(event: &GoogleEvent) -> Option<BacklogItem> {
    let props = &event.extended_properties.as_ref()?.private;
    if props.get("fc_schema").map(String::as_str) != Some(FC_SCHEMA_VERSION) {
        return None;
    }
    if props.get("fc_kind").map(String::as_str) != Some("backlog_item") {
        return None;
    }
    let item_id = props.get("fc_item_id")?.clone();
    let status = props.get("fc_status")?.clone();
    if !matches!(status.as_str(), "open" | "promoted" | "archived") {
        return None;
    }
    let origin_device_id = props.get("fc_device_id").cloned().unwrap_or_default();
    let revision = props.get("fc_revision")?.parse::<i64>().ok()?;
    let created_at_utc = props.get("fc_created_at")?.parse::<i64>().ok()?;
    let updated_at_utc = props.get("fc_updated_at")?.parse::<i64>().ok()?;
    let deleted_at_utc = props
        .get("fc_deleted_at")
        .and_then(|v| v.parse::<i64>().ok())
        .or_else(|| {
            if event.status.as_deref() == Some("cancelled") {
                Some(updated_at_utc)
            } else {
                None
            }
        });
    let promoted_task_id = props
        .get("fc_promoted_task_id")
        .filter(|s| !s.is_empty())
        .cloned();
    let title = event
        .summary
        .clone()
        .unwrap_or_default()
        .trim_start_matches("[待计划] ")
        .to_owned();
    let note = event.description.clone().unwrap_or_default();
    Some(BacklogItem {
        item_id,
        title,
        note,
        status,
        promoted_task_id,
        origin_device_id,
        revision,
        created_at_utc,
        updated_at_utc,
        deleted_at_utc,
    })
}

fn build_backlog_event_body(item: &BacklogItem) -> serde_json::Value {
    let mut priv_props = BTreeMap::new();
    priv_props.insert("fc_schema", FC_SCHEMA_VERSION.to_owned());
    priv_props.insert("fc_kind", "backlog_item".to_owned());
    priv_props.insert("fc_item_id", item.item_id.clone());
    priv_props.insert("fc_status", item.status.clone());
    priv_props.insert("fc_device_id", item.origin_device_id.clone());
    priv_props.insert("fc_revision", item.revision.to_string());
    priv_props.insert("fc_created_at", item.created_at_utc.to_string());
    priv_props.insert("fc_updated_at", item.updated_at_utc.to_string());
    if let Some(ref tid) = item.promoted_task_id {
        priv_props.insert("fc_promoted_task_id", tid.clone());
    }
    if let Some(del) = item.deleted_at_utc {
        priv_props.insert("fc_deleted_at", del.to_string());
    }
    let anchor = chrono::DateTime::from_timestamp_millis(item.created_at_utc)
        .unwrap_or_else(chrono::Utc::now);
    let end = anchor + chrono::Duration::minutes(15);
    serde_json::json!({
        "id": backlog_event_id(&item.item_id),
        "summary": format!("[待计划] {}", item.title),
        "description": item.note,
        "start": { "dateTime": anchor.to_rfc3339() },
        "end": { "dateTime": end.to_rfc3339() },
        "extendedProperties": { "private": priv_props }
    })
}

/// Synchronize backlog items through the already-bound Google `Focus Records` private calendar.
pub fn sync_backlog_google(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    now_ms: i64,
) -> Result<BacklogSyncReport, AppError> {
    let Some(records_cal) = repo.bound_records_calendar(account_id)? else {
        return Err(AppError::new(
            "records_not_bound",
            "尚未绑定 Google Focus Records 专用日历，请先在「偏好设置」连接 Google 并绑定专用日历",
        ));
    };
    let token = ensure_valid_access_token(repo, creds, http, oauth_endpoints, account_id, now_ms)?;
    let cal_enc = percent_encode(&records_cal.calendar_id);

    // 1. Pull remote backlog_item events from Focus Records calendar.
    let mut page_token: Option<String> = None;
    let mut remote_items = Vec::new();
    let mut remote_by_id: BTreeMap<String, BacklogItem> = BTreeMap::new();
    loop {
        let mut url = format!(
            "{}/calendars/{cal_enc}/events?singleEvents=false&showDeleted=true&privateExtendedProperty=fc_kind%3Dbacklog_item",
            api_endpoints.base_url
        );
        if let Some(ref pt) = page_token {
            url.push_str(&format!("&pageToken={}", percent_encode(pt)));
        }
        let resp = http.get_bearer(&url, &token)?;
        if resp.status == 401 {
            repo.set_account_status(account_id, "reauth_required")?;
            return Err(AppError::new("reauth_required", "Google 授权已失效"));
        }
        if resp.status >= 400 {
            return Err(AppError::new(
                "calendar_api",
                format!("拉取 Google 云端待计划池失败（HTTP {}）", resp.status),
            ));
        }
        let parsed: EventsListResp = serde_json::from_str(&resp.body)
            .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
        for ev in parsed.items {
            if let Some(item) = parse_backlog_from_event(&ev) {
                remote_by_id.insert(item.item_id.clone(), item.clone());
                remote_items.push(item);
            }
        }
        if let Some(pt) = parsed.next_page_token {
            page_token = Some(pt);
        } else {
            break;
        }
    }

    let (items_imported, items_updated) = repo.merge_backlog_items(&remote_items)?;

    // 2. Push local items that are newer than remote (or absent remotely).
    let local_items = repo.list_backlog_all_for_sync()?;
    let mut pushed = 0usize;
    for item in &local_items {
        let should_push = match remote_by_id.get(&item.item_id) {
            None => true,
            Some(remote) => remote_wins(remote, item),
        };
        if !should_push {
            continue;
        }
        let body = build_backlog_event_body(item).to_string();
        let ev_id = backlog_event_id(&item.item_id);
        let put_url = format!(
            "{}/calendars/{cal_enc}/events/{ev_id}",
            api_endpoints.base_url
        );
        let resp = http.patch_json_bearer(&put_url, &token, None, &body)?;
        if resp.status == 404 {
            let post_url = format!("{}/calendars/{cal_enc}/events", api_endpoints.base_url);
            let post_resp = http.post_json_bearer(&post_url, &token, &body)?;
            if post_resp.status >= 400 {
                return Err(AppError::new(
                    "calendar_api",
                    format!("上传待计划项到 Google 失败（HTTP {}）", post_resp.status),
                ));
            }
        } else if resp.status >= 400 {
            return Err(AppError::new(
                "calendar_api",
                format!("更新 Google 待计划项失败（HTTP {}）", resp.status),
            ));
        }
        pushed += 1;
    }

    let synced_at_utc = chrono::Utc::now().to_rfc3339();
    repo.record_backlog_sync_time(&synced_at_utc)?;

    Ok(BacklogSyncReport {
        channel: "google".into(),
        files_scanned: remote_items.len(),
        items_imported,
        items_updated,
        local_items_written: pushed,
        synced_at_utc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fc-backlog-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folder_sync_merges_two_devices_without_conflict_and_propagates_promote_and_delete() {
        let sync_dir = temp_dir("shared-cloud");
        let dir_a = temp_dir("dev-a");
        let dir_b = temp_dir("dev-b");

        let mut repo_a = TaskRepository::open(&dir_a.join("focus.sqlite3")).unwrap();
        let mut repo_b = TaskRepository::open(&dir_b.join("focus.sqlite3")).unwrap();

        let item_a = repo_a
            .create_backlog_item(BacklogInput {
                title: "弄懂 Rust Pin/Unpin".into(),
                note: "写异步状态机时遇到".into(),
            })
            .unwrap();
        let item_b = repo_b
            .create_backlog_item(BacklogInput {
                title: "研究 SQLite WAL checkpoint".into(),
                note: "".into(),
            })
            .unwrap();

        let sync_path = sync_dir.to_string_lossy().into_owned();
        repo_a.save_backlog_sync_dir(&sync_path).unwrap();
        repo_b.save_backlog_sync_dir(&sync_path).unwrap();

        // Device A syncs first, then Device B syncs and receives A's item, then Device A syncs and receives B's item.
        let r1 = sync_backlog_folder(&mut repo_a, None).unwrap();
        assert_eq!(r1.local_items_written, 1);

        let r2 = sync_backlog_folder(&mut repo_b, None).unwrap();
        assert_eq!(r2.items_imported, 1);
        assert_eq!(repo_b.list_backlog(false).unwrap().len(), 2);

        let r3 = sync_backlog_folder(&mut repo_a, None).unwrap();
        assert_eq!(r3.items_imported, 1);
        assert_eq!(repo_a.list_backlog(false).unwrap().len(), 2);

        // Device B promotes item_a to Today with explicit 30 min target; Device A deletes item_b.
        let (promoted_item, created_task) = repo_b
            .promote_backlog_item(
                &item_a.item_id,
                item_a.revision,
                30 * 60_000,
                "Asia/Shanghai",
            )
            .unwrap();
        assert_eq!(promoted_item.status, "promoted");
        assert_eq!(created_task.target_ms, 30 * 60_000);
        assert_eq!(created_task.title, "弄懂 Rust Pin/Unpin");
        assert_eq!(created_task.description, item_a.note);
        assert!(created_task.expected_outcome.is_empty());

        repo_a
            .delete_backlog_item(&item_b.item_id, item_b.revision)
            .unwrap();

        sync_backlog_folder(&mut repo_b, None).unwrap();
        let r4 = sync_backlog_folder(&mut repo_a, None).unwrap();
        assert_eq!(r4.items_updated, 1);
        // Device A should see 0 open items now (item_a promoted, item_b deleted).
        assert_eq!(repo_a.list_backlog(false).unwrap().len(), 0);
        let all_a = repo_a.list_backlog(true).unwrap();
        assert_eq!(all_a.len(), 1);
        assert_eq!(all_a[0].status, "promoted");

        // Sync back to B: item_b tombstone propagates so B also has 0 open items.
        sync_backlog_folder(&mut repo_b, None).unwrap();
        assert_eq!(repo_b.list_backlog(false).unwrap().len(), 0);

        let _ = std::fs::remove_dir_all(&sync_dir);
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
