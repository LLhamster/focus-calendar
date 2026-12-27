use crate::auth::{
    ensure_valid_access_token, percent_encode, CredentialStore, HttpTransport, OAuthEndpoints,
    SCOPE_CALENDAR_APP_CREATED, SCOPE_EVENTS_OWNED_RW,
};
use crate::database::repositories::TaskRepository;
use crate::export::sha256_hex;
use crate::google_sync::{CalendarApiEndpoints, GoogleCalendar, GoogleEvent};
use crate::tasks::AppError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FC_SCHEMA_VERSION: &str = "1";
pub const FOCUS_RECORDS_MARKER: &str = "FocusCalendar:FocusRecords:v1";
pub const FOCUS_RECORDS_DEFAULT_SUMMARY: &str = "Focus Records";
pub const ACTIVE_LEASE_EVENT_ID: &str = "fcactivelease0000000000000000000";
pub const LEASE_TTL_MS: i64 = 120_000;
pub const MAX_PRIVATE_PROP_LEN: usize = 1024;
pub const RECORDS_QUERY_FINGERPRINT: &str = "focus_records:singleEvents=false&showDeleted=true";

pub fn segment_event_id(segment_id: &str) -> String {
    let hex: String = segment_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("fcseg{hex}")
}

pub fn task_state_event_id(task_id: &str) -> String {
    let hex: String = task_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("fctst{hex}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordsCalendarCandidate {
    pub calendar_id: String,
    pub summary: String,
    pub time_zone: String,
    pub has_marker: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentRecord {
    pub segment_id: String,
    pub event_id: String,
    pub task_id: String,
    pub session_id: String,
    pub device_id: String,
    pub ordinal: i64,
    pub segment_count: i64,
    pub active_ms: i64,
    pub started_at_utc: i64,
    pub ended_at_utc: i64,
    pub session_start_utc: i64,
    pub session_end_utc: i64,
    pub end_reason: String,
    pub target_ms: i64,
    pub source_calendar: Option<String>,
    pub source_event: Option<String>,
    pub payload_hash: String,
    pub deleted: bool,
}

pub fn compute_segment_payload_hash(seg: &SegmentRecord) -> String {
    let canonical = format!(
        "v1|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        seg.task_id,
        seg.session_id,
        seg.segment_id,
        seg.device_id,
        seg.ordinal,
        seg.segment_count,
        seg.active_ms,
        seg.started_at_utc,
        seg.ended_at_utc,
        seg.session_start_utc,
        seg.session_end_utc,
        seg.end_reason,
        seg.target_ms,
        seg.source_calendar.as_deref().unwrap_or(""),
        seg.source_event.as_deref().unwrap_or(""),
    );
    sha256_hex(canonical.as_bytes())
}

pub fn compute_summary_hash(
    task_id: &str,
    total_active_ms: i64,
    complete_sessions: &[String],
) -> String {
    let canonical = format!(
        "summary:v1|{task_id}|{total_active_ms}|{}",
        complete_sessions.join(",")
    );
    sha256_hex(canonical.as_bytes())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStateRecord {
    pub account_id: String,
    pub task_id: String,
    pub manual_status: String,
    pub state_revision: i64,
    pub etag: Option<String>,
    pub managed_writeback: bool,
    pub pending_summary: bool,
    pub summary_hash: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncAnomaly {
    pub anomaly_id: String,
    pub account_id: String,
    pub kind: String,
    pub entity_ref: String,
    pub detail: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlapWarning {
    pub task_id: String,
    pub first_segment_id: String,
    pub first_device_id: String,
    pub second_segment_id: String,
    pub second_device_id: String,
    pub overlap_start_utc: i64,
    pub overlap_end_utc: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrossDeviceSummary {
    pub bound_calendar_id: Option<String>,
    pub complete_sessions_count: usize,
    pub incomplete_sessions_count: usize,
    pub total_cloud_active_ms: i64,
    pub pending_local_active_ms: i64,
    pub task_cloud_totals: BTreeMap<String, i64>,
    pub overlap_warnings: Vec<OverlapWarning>,
    pub anomalies: Vec<SyncAnomaly>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CrossDeviceSyncReport {
    pub segments_uploaded: usize,
    pub segments_pulled: usize,
    pub task_states_synced: usize,
    pub summaries_written: usize,
    pub anomalies_recorded: usize,
    pub calendar_missing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveLeaseInfo {
    pub device_id: String,
    pub session_id: String,
    pub task_id: String,
    pub lease_expires_at: i64,
    pub revision: i64,
    pub etag: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LeaseAcquireResult {
    pub status: String,
    pub active_lease: Option<ActiveLeaseInfo>,
    pub message: String,
}

#[derive(Deserialize)]
struct CalendarListResp {
    #[serde(default)]
    items: Vec<CalendarListEntry>,
}

#[derive(Deserialize)]
struct CalendarListEntry {
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "accessRole", default)]
    access_role: String,
    #[serde(rename = "timeZone", default)]
    time_zone: String,
}

#[derive(Deserialize)]
struct EventsListResp {
    #[serde(default)]
    items: Vec<GoogleEvent>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
    #[serde(rename = "nextSyncToken", default)]
    next_sync_token: Option<String>,
}

pub fn discover_records_calendars(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
) -> Result<Vec<RecordsCalendarCandidate>, AppError> {
    let token = ensure_valid_access_token(
        repo,
        creds,
        http,
        oauth_endpoints,
        account_id,
        chrono::Utc::now().timestamp_millis(),
    )?;
    let url = format!("{}/users/me/calendarList", api_endpoints.base_url);
    let resp = http.get_bearer(&url, &token)?;
    if resp.status == 401 {
        repo.set_account_status(account_id, "reauth_required")?;
        return Err(AppError::new("reauth_required", "Google 授权已失效"));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            "calendar_api",
            format!("扫描 Focus Records 候选日历失败（HTTP {}）", resp.status),
        ));
    }
    let parsed: CalendarListResp = serde_json::from_str(&resp.body)
        .map_err(|e| AppError::new("calendar_api", format!("解析日历列表失败：{e}")))?;
    let candidates: Vec<RecordsCalendarCandidate> = parsed
        .items
        .into_iter()
        .filter(|c| c.access_role == "owner" && c.description.contains(FOCUS_RECORDS_MARKER))
        .map(|c| RecordsCalendarCandidate {
            calendar_id: c.id,
            summary: c.summary,
            time_zone: if c.time_zone.is_empty() {
                "UTC".into()
            } else {
                c.time_zone
            },
            has_marker: true,
        })
        .collect();
    if candidates.len() > 1 {
        repo.record_anomaly(
            account_id,
            "multiple_records_calendars",
            "focus_records",
            &format!(
                "检测到 {} 个 Focus Records 候选日历，已停止自动绑定，请手动选择一个（不会自动删除其他日历）",
                candidates.len()
            ),
        )?;
    }
    Ok(candidates)
}

pub fn create_records_calendar(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    time_zone: &str,
) -> Result<GoogleCalendar, AppError> {
    let account = repo.account_by_id(account_id)?;
    if !account
        .granted_scopes
        .iter()
        .any(|s| s == SCOPE_CALENDAR_APP_CREATED)
    {
        return Err(AppError::new(
            "insufficient_scope",
            "缺少 calendar.app.created 权限，请先授权跨设备专注记录同步",
        ));
    }
    let token = ensure_valid_access_token(
        repo,
        creds,
        http,
        oauth_endpoints,
        account_id,
        chrono::Utc::now().timestamp_millis(),
    )?;
    let url = format!("{}/calendars", api_endpoints.base_url);
    let body = serde_json::json!({
        "summary": FOCUS_RECORDS_DEFAULT_SUMMARY,
        "description": FOCUS_RECORDS_MARKER,
        "timeZone": time_zone,
    })
    .to_string();
    let resp = http.post_json_bearer(&url, &token, &body)?;
    if resp.status == 401 {
        repo.set_account_status(account_id, "reauth_required")?;
        return Err(AppError::new("reauth_required", "Google 授权已失效"));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            "calendar_api",
            format!("创建 Focus Records 专用日历失败（HTTP {}）", resp.status),
        ));
    }
    let created: CalendarListEntry = serde_json::from_str(&resp.body)
        .map_err(|e| AppError::new("calendar_api", format!("解析新建日历响应失败：{e}")))?;
    repo.bind_records_calendar(
        account_id,
        &created.id,
        if created.summary.is_empty() {
            FOCUS_RECORDS_DEFAULT_SUMMARY
        } else {
            &created.summary
        },
        if created.time_zone.is_empty() {
            time_zone
        } else {
            &created.time_zone
        },
    )
}

fn validate_private_props(props: &BTreeMap<String, String>) -> Result<(), AppError> {
    let total_bytes: usize = props.iter().map(|(k, v)| k.len() + v.len()).sum();
    if total_bytes > MAX_PRIVATE_PROP_LEN {
        return Err(AppError::new(
            "validation",
            format!("扩展属性长度（{total_bytes} 字节）超出安全上限，已阻止写入以防截断"),
        ));
    }
    Ok(())
}

fn segment_to_google_event_json(seg: &SegmentRecord) -> Result<String, AppError> {
    let mut private: BTreeMap<String, String> = BTreeMap::new();
    private.insert("fc_schema".into(), FC_SCHEMA_VERSION.into());
    private.insert("fc_kind".into(), "segment".into());
    private.insert("fc_task_id".into(), seg.task_id.clone());
    private.insert("fc_session_id".into(), seg.session_id.clone());
    private.insert("fc_segment_id".into(), seg.segment_id.clone());
    private.insert("fc_device_id".into(), seg.device_id.clone());
    private.insert("fc_ordinal".into(), seg.ordinal.to_string());
    private.insert("fc_segment_count".into(), seg.segment_count.to_string());
    private.insert("fc_active_ms".into(), seg.active_ms.to_string());
    private.insert("fc_session_start".into(), seg.session_start_utc.to_string());
    private.insert("fc_session_end".into(), seg.session_end_utc.to_string());
    private.insert("fc_end_reason".into(), seg.end_reason.clone());
    private.insert("fc_target_ms".into(), seg.target_ms.to_string());
    if let Some(ref cal) = seg.source_calendar {
        private.insert("fc_source_calendar".into(), cal.clone());
    }
    if let Some(ref ev) = seg.source_event {
        private.insert("fc_source_event".into(), ev.clone());
    }
    private.insert("fc_payload_hash".into(), seg.payload_hash.clone());
    validate_private_props(&private)?;

    let start_iso = chrono::DateTime::from_timestamp_millis(seg.started_at_utc)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();
    let end_iso =
        chrono::DateTime::from_timestamp_millis(seg.ended_at_utc.max(seg.started_at_utc + 1000))
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339();

    Ok(serde_json::json!({
        "id": seg.event_id,
        "summary": format!("Focus Segment #{}", seg.ordinal + 1),
        "transparency": "transparent",
        "reminders": { "useDefault": false, "overrides": [] },
        "start": { "dateTime": start_iso },
        "end": { "dateTime": end_iso },
        "extendedProperties": { "private": private },
    })
    .to_string())
}

fn parse_segment_event(ev: &GoogleEvent) -> Result<SegmentRecord, String> {
    let props = &ev
        .extended_properties
        .as_ref()
        .ok_or("缺少 extendedProperties")?
        .private;
    let get = |k: &str| -> Result<String, String> {
        props
            .get(k)
            .cloned()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("缺少字段 {k}"))
    };
    let get_i64 = |k: &str| -> Result<i64, String> {
        get(k)?
            .parse::<i64>()
            .map_err(|_| format!("字段 {k} 不是有效整数"))
    };
    let start_ms = ev
        .start
        .as_ref()
        .and_then(|s| s.date_time.as_deref())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
        .ok_or("缺少有效 start.dateTime")?;
    let end_ms = ev
        .end
        .as_ref()
        .and_then(|s| s.date_time.as_deref())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
        .ok_or("缺少有效 end.dateTime")?;
    let mut seg = SegmentRecord {
        segment_id: get("fc_segment_id")?,
        event_id: ev.id.clone(),
        task_id: get("fc_task_id")?,
        session_id: get("fc_session_id")?,
        device_id: get("fc_device_id")?,
        ordinal: get_i64("fc_ordinal")?,
        segment_count: get_i64("fc_segment_count")?,
        active_ms: get_i64("fc_active_ms")?,
        started_at_utc: start_ms,
        ended_at_utc: end_ms,
        session_start_utc: get_i64("fc_session_start")?,
        session_end_utc: get_i64("fc_session_end")?,
        end_reason: get("fc_end_reason")?,
        target_ms: get_i64("fc_target_ms")?,
        source_calendar: props.get("fc_source_calendar").cloned(),
        source_event: props.get("fc_source_event").cloned(),
        payload_hash: get("fc_payload_hash")?,
        deleted: false,
    };
    if seg.active_ms < 0 || seg.ordinal < 0 || seg.segment_count <= 0 {
        return Err("片段数值字段非法".into());
    }
    let expected_hash = compute_segment_payload_hash(&seg);
    if seg.payload_hash != expected_hash {
        // Also allow checking against event start/end tolerance if end was clamped to +1s for 0ms segments.
        seg.ended_at_utc = start_ms;
        if seg.payload_hash != compute_segment_payload_hash(&seg) {
            return Err("fc_payload_hash 校验不匹配（疑似被外部篡改）".into());
        }
    }
    Ok(seg)
}

pub fn detect_cross_device_overlaps(segments: &[SegmentRecord]) -> Vec<OverlapWarning> {
    let mut by_task: BTreeMap<&str, Vec<&SegmentRecord>> = BTreeMap::new();
    for seg in segments {
        if !seg.deleted && seg.active_ms > 0 {
            by_task.entry(seg.task_id.as_str()).or_default().push(seg);
        }
    }
    let mut warnings = Vec::new();
    for (task_id, mut list) in by_task {
        list.sort_by_key(|s| (s.started_at_utc, s.ended_at_utc));
        for i in 0..list.len() {
            for j in (i + 1)..list.len() {
                if list[j].started_at_utc >= list[i].ended_at_utc {
                    break;
                }
                if list[i].device_id != list[j].device_id {
                    warnings.push(OverlapWarning {
                        task_id: task_id.to_owned(),
                        first_segment_id: list[i].segment_id.clone(),
                        first_device_id: list[i].device_id.clone(),
                        second_segment_id: list[j].segment_id.clone(),
                        second_device_id: list[j].device_id.clone(),
                        overlap_start_utc: list[i].started_at_utc.max(list[j].started_at_utc),
                        overlap_end_utc: list[i].ended_at_utc.min(list[j].ended_at_utc),
                    });
                }
            }
        }
    }
    warnings
}

pub fn complete_session_ids(segments: &[SegmentRecord]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut by_session: BTreeMap<&str, (i64, BTreeSet<i64>)> = BTreeMap::new();
    for seg in segments {
        if seg.deleted {
            continue;
        }
        let entry = by_session
            .entry(seg.session_id.as_str())
            .or_insert_with(|| (seg.segment_count, BTreeSet::new()));
        entry.1.insert(seg.ordinal);
    }
    let mut complete = BTreeSet::new();
    let mut incomplete = BTreeSet::new();
    for (sid, (expected, ordinals)) in by_session {
        let all_present = expected > 0
            && ordinals.len() == expected as usize
            && (0..expected).all(|idx| ordinals.contains(&idx));
        if all_present {
            complete.insert(sid.to_owned());
        } else {
            incomplete.insert(sid.to_owned());
        }
    }
    (complete, incomplete)
}

pub fn sync_focus_records(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    now_ms: i64,
) -> Result<CrossDeviceSyncReport, AppError> {
    let Some(records_cal) = repo.bound_records_calendar(account_id)? else {
        return Err(AppError::new(
            "records_not_bound",
            "尚未绑定 Focus Records 专用日历，请先创建或绑定",
        ));
    };
    let token = ensure_valid_access_token(repo, creds, http, oauth_endpoints, account_id, now_ms)?;
    let mut report = CrossDeviceSyncReport::default();
    let cal_enc = percent_encode(&records_cal.calendar_id);

    // 1. Pull Focus Records events (with pagination & syncToken).
    let cursor = repo.get_sync_cursor(
        account_id,
        &records_cal.calendar_id,
        RECORDS_QUERY_FINGERPRINT,
    )?;
    let mut page_token: Option<String> = None;
    let mut pulled_events = Vec::new();
    let mut next_sync_token: Option<String> = None;
    loop {
        let mut url = format!(
            "{}/calendars/{cal_enc}/events?singleEvents=false&showDeleted=true",
            api_endpoints.base_url
        );
        if let Some(ref st) = cursor {
            url.push_str(&format!("&syncToken={}", percent_encode(st)));
        }
        if let Some(ref pt) = page_token {
            url.push_str(&format!("&pageToken={}", percent_encode(pt)));
        }
        let resp = http.get_bearer(&url, &token)?;
        if resp.status == 404 || resp.status == 403 {
            report.calendar_missing = true;
            repo.record_anomaly(
                account_id,
                "records_calendar_missing",
                &records_cal.calendar_id,
                "绑定的 Focus Records 日历已删除或失去权限，已停止推送；请手动重新绑定，不会自动重建或回灌",
            )?;
            report.anomalies_recorded += 1;
            return Ok(report);
        }
        if resp.status == 401 {
            repo.set_account_status(account_id, "reauth_required")?;
            return Err(AppError::new("reauth_required", "Google 授权已失效"));
        }
        if resp.status >= 400 {
            return Err(AppError::new(
                "calendar_api",
                format!("拉取 Focus Records 失败（HTTP {}）", resp.status),
            ));
        }
        let parsed: EventsListResp = serde_json::from_str(&resp.body)
            .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
        pulled_events.extend(parsed.items);
        if parsed.next_sync_token.is_some() {
            next_sync_token = parsed.next_sync_token;
        }
        page_token = parsed.next_page_token;
        if page_token.is_none() {
            break;
        }
    }

    for ev in &pulled_events {
        let props = ev.extended_properties.as_ref().map(|ep| &ep.private);
        if ev.status.as_deref() == Some("cancelled") {
            repo.mark_remote_segment_deleted_by_event(account_id, &ev.id)?;
            continue;
        }
        let Some(props) = props else {
            continue; // Ignore non-protocol plain calendar events.
        };
        let Some(schema) = props.get("fc_schema") else {
            continue;
        };
        if schema != FC_SCHEMA_VERSION {
            repo.record_anomaly(
                account_id,
                "unknown_schema",
                &ev.id,
                &format!("遇到未知协议版本 fc_schema={schema}，已只读保留，请升级应用"),
            )?;
            report.anomalies_recorded += 1;
            continue;
        }
        match props.get("fc_kind").map(String::as_str) {
            Some("segment") => match parse_segment_event(ev) {
                Ok(seg) => {
                    repo.upsert_remote_segment(account_id, &seg)?;
                    report.segments_pulled += 1;
                }
                Err(reason) => {
                    repo.record_anomaly(account_id, "payload_hash_mismatch", &ev.id, &reason)?;
                    report.anomalies_recorded += 1;
                }
            },
            Some("task_state") => {
                if let (Some(tid), Some(status), Some(rev_str)) = (
                    props.get("fc_task_id"),
                    props.get("fc_status"),
                    props.get("fc_state_revision"),
                ) {
                    if let Ok(rev) = rev_str.parse::<i64>() {
                        if status == "open" || status == "completed" {
                            repo.upsert_task_state_from_remote(
                                account_id,
                                tid,
                                status,
                                rev,
                                ev.etag.as_deref(),
                            )?;
                            report.task_states_synced += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    repo.save_records_cursor(
        account_id,
        &records_cal.calendar_id,
        RECORDS_QUERY_FINGERPRINT,
        next_sync_token.as_deref(),
    )?;

    // 2. Upload local finished, valid, unsynced segments.
    let unsynced = repo.list_unsynced_finished_segments(account_id)?;
    for mut seg in unsynced {
        seg.payload_hash = compute_segment_payload_hash(&seg);
        let body = segment_to_google_event_json(&seg)?;
        let url = format!("{}/calendars/{cal_enc}/events", api_endpoints.base_url);
        let resp = http.post_json_bearer(&url, &token, &body)?;
        if resp.status == 200 || resp.status == 201 {
            repo.mark_local_segment_synced(account_id, &seg)?;
            report.segments_uploaded += 1;
        } else if resp.status == 409 {
            let get_url = format!(
                "{}/calendars/{cal_enc}/events/{}",
                api_endpoints.base_url,
                percent_encode(&seg.event_id)
            );
            let get_resp = http.get_bearer(&get_url, &token)?;
            if get_resp.status == 200 {
                if let Ok(existing) = serde_json::from_str::<GoogleEvent>(&get_resp.body) {
                    if parse_segment_event(&existing)
                        .is_ok_and(|parsed| parsed.payload_hash == seg.payload_hash)
                    {
                        repo.mark_local_segment_synced(account_id, &seg)?;
                        report.segments_uploaded += 1;
                        continue;
                    }
                }
            }
            repo.record_anomaly(
                account_id,
                "segment_collision",
                &seg.event_id,
                "上传片段返回 409 且远端内容哈希不一致",
            )?;
            report.anomalies_recorded += 1;
        } else if resp.status == 404 || resp.status == 403 {
            report.calendar_missing = true;
            repo.record_anomaly(
                account_id,
                "records_calendar_missing",
                &records_cal.calendar_id,
                "上传片段时 Focus Records 日历不可达，已停止推送",
            )?;
            report.anomalies_recorded += 1;
            return Ok(report);
        }
    }

    // 3. Push task_state control events for synced tasks.
    let task_states = repo.list_tasks_for_state_sync(account_id)?;
    for ts in task_states {
        let ev_id = task_state_event_id(&ts.task_id);
        let mut private: BTreeMap<String, String> = BTreeMap::new();
        private.insert("fc_schema".into(), FC_SCHEMA_VERSION.into());
        private.insert("fc_kind".into(), "task_state".into());
        private.insert("fc_task_id".into(), ts.task_id.clone());
        private.insert("fc_status".into(), ts.manual_status.clone());
        private.insert("fc_state_revision".into(), ts.state_revision.to_string());
        validate_private_props(&private)?;

        let ts_iso = chrono::DateTime::from_timestamp_millis(now_ms)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339();
        let end_iso = chrono::DateTime::from_timestamp_millis(now_ms + 60_000)
            .unwrap_or_else(chrono::Utc::now)
            .to_rfc3339();

        let resp = if let Some(ref etag) = ts.etag {
            let patch_url = format!(
                "{}/calendars/{cal_enc}/events/{}",
                api_endpoints.base_url,
                percent_encode(&ev_id)
            );
            let body = serde_json::json!({
                "extendedProperties": { "private": private },
            })
            .to_string();
            http.patch_json_bearer(&patch_url, &token, Some(etag), &body)?
        } else {
            let insert_url = format!("{}/calendars/{cal_enc}/events", api_endpoints.base_url);
            let body = serde_json::json!({
                "id": ev_id,
                "summary": "Focus Task State",
                "transparency": "transparent",
                "reminders": { "useDefault": false, "overrides": [] },
                "start": { "dateTime": ts_iso },
                "end": { "dateTime": end_iso },
                "extendedProperties": { "private": private },
            })
            .to_string();
            http.post_json_bearer(&insert_url, &token, &body)?
        };
        if resp.status == 200 || resp.status == 201 {
            let new_etag = serde_json::from_str::<GoogleEvent>(&resp.body)
                .ok()
                .and_then(|e| e.etag);
            repo.mark_task_state_synced(
                account_id,
                &ts.task_id,
                &ts.manual_status,
                ts.state_revision,
                new_etag.as_deref(),
            )?;
            report.task_states_synced += 1;
        } else if resp.status == 412 {
            repo.record_conflict(
                account_id,
                &format!("task:{}", ts.task_id),
                None,
                Some(&serde_json::json!({"manual_status": ts.manual_status, "revision": ts.state_revision}).to_string()),
                None,
                "task_state",
            )?;
        }
    }

    // 4. Recompute complete-session totals and write back summary to managed original plans.
    let account = repo.account_by_id(account_id)?;
    if account
        .granted_scopes
        .iter()
        .any(|s| s == SCOPE_EVENTS_OWNED_RW)
    {
        let summary = repo.cross_device_summary(account_id)?;
        for (task_id, total_ms) in &summary.task_cloud_totals {
            let Some(link) = repo.event_link_by_task(account_id, task_id)? else {
                continue;
            };
            let Ok(task) = repo.find_task_including_deleted(task_id) else {
                continue;
            };
            if !task.managed {
                continue;
            }
            let actual_seconds = total_ms / 1000;
            let s_hash = compute_summary_hash(task_id, *total_ms, &[]);
            let mut private = link
                .remote_snapshot
                .as_deref()
                .and_then(|s| serde_json::from_str::<GoogleEvent>(s).ok())
                .and_then(|e| e.extended_properties)
                .map(|ep| ep.private)
                .unwrap_or_default();
            private.insert("fc_schema".into(), FC_SCHEMA_VERSION.into());
            private.insert("fc_task_id".into(), task_id.clone());
            private.insert("fc_status".into(), task.status.clone());
            private.insert("fc_actual_seconds".into(), actual_seconds.to_string());
            private.insert("fc_summary_hash".into(), s_hash.clone());
            if validate_private_props(&private).is_err() {
                continue;
            }
            let patch_url = format!(
                "{}/calendars/{}/events/{}",
                api_endpoints.base_url,
                percent_encode(&link.calendar_id),
                percent_encode(&link.event_id),
            );
            let body = serde_json::json!({
                "extendedProperties": { "private": private },
            })
            .to_string();
            let resp = http.patch_json_bearer(&patch_url, &token, link.etag.as_deref(), &body);
            match resp {
                Ok(r) if r.status == 200 => {
                    repo.mark_task_summary_written(account_id, task_id, &s_hash)?;
                    report.summaries_written += 1;
                }
                _ => {
                    repo.mark_task_pending_summary(account_id, task_id, true)?;
                }
            }
        }
    }

    Ok(report)
}

fn parse_lease_event(ev: &GoogleEvent) -> Option<ActiveLeaseInfo> {
    let props = &ev.extended_properties.as_ref()?.private;
    if props.get("fc_kind").map(String::as_str) != Some("active_lease") {
        return None;
    }
    Some(ActiveLeaseInfo {
        device_id: props.get("fc_device_id")?.clone(),
        session_id: props.get("fc_session_id").cloned().unwrap_or_default(),
        task_id: props.get("fc_task_id").cloned().unwrap_or_default(),
        lease_expires_at: props.get("fc_lease_expires_at")?.parse::<i64>().ok()?,
        revision: props.get("fc_lease_revision")?.parse::<i64>().ok()?,
        etag: ev.etag.clone(),
    })
}

pub struct LeaseContext<'a> {
    pub oauth_endpoints: &'a OAuthEndpoints,
    pub api_endpoints: &'a CalendarApiEndpoints,
    pub account_id: &'a str,
    pub now_ms: i64,
}

pub fn acquire_active_lease(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    ctx: &LeaseContext<'_>,
    session_id: &str,
    task_id: &str,
    takeover: bool,
) -> Result<LeaseAcquireResult, AppError> {
    let account_id = ctx.account_id;
    let now_ms = ctx.now_ms;
    let Some(records_cal) = repo.bound_records_calendar(account_id)? else {
        return Ok(LeaseAcquireResult {
            status: "offline_unknown".into(),
            active_lease: None,
            message: "未绑定 Focus Records 日历，无法确认另一设备状态；可选择离线开始本地专注"
                .into(),
        });
    };
    let token =
        match ensure_valid_access_token(repo, creds, http, ctx.oauth_endpoints, account_id, now_ms)
        {
            Ok(t) => t,
            Err(_) => {
                return Ok(LeaseAcquireResult {
                    status: "offline_unknown".into(),
                    active_lease: None,
                    message: "无法确认另一设备状态（离线或授权已失效），请显式确认后开始离线专注"
                        .into(),
                });
            }
        };
    let device_id = repo.local_device_id()?;
    let cal_enc = percent_encode(&records_cal.calendar_id);
    let get_url = format!(
        "{}/calendars/{cal_enc}/events/{ACTIVE_LEASE_EVENT_ID}",
        ctx.api_endpoints.base_url
    );
    let get_resp = match http.get_bearer(&get_url, &token) {
        Ok(r) => r,
        Err(_) => {
            return Ok(LeaseAcquireResult {
                status: "offline_unknown".into(),
                active_lease: None,
                message: "网络不可达，无法确认另一设备状态；请显式确认后开始离线专注".into(),
            });
        }
    };

    let existing = if get_resp.status == 200 {
        serde_json::from_str::<GoogleEvent>(&get_resp.body)
            .ok()
            .and_then(|e| parse_lease_event(&e))
    } else {
        None
    };

    if let Some(ref lease) = existing {
        let same_device = lease.device_id == device_id;
        let active_other =
            !same_device && !lease.session_id.is_empty() && lease.lease_expires_at > now_ms;
        if active_other {
            return Ok(LeaseAcquireResult {
                status: "occupied".into(),
                active_lease: Some(lease.clone()),
                message: format!(
                    "另一设备（{}）正在专注，占用预计到期于 {}；不能自动开始",
                    lease.device_id, lease.lease_expires_at
                ),
            });
        }
        let expired_other =
            !same_device && !lease.session_id.is_empty() && lease.lease_expires_at <= now_ms;
        if expired_other && !takeover {
            return Ok(LeaseAcquireResult {
                status: "occupied".into(),
                active_lease: Some(lease.clone()),
                message: format!(
                    "另一设备（{}）的占用已过期，需要你显式确认接管后才会启动新周期",
                    lease.device_id
                ),
            });
        }
    }

    let next_rev = existing.as_ref().map(|l| l.revision + 1).unwrap_or(1);
    let expires_at = now_ms + LEASE_TTL_MS;
    let mut private: BTreeMap<String, String> = BTreeMap::new();
    private.insert("fc_schema".into(), FC_SCHEMA_VERSION.into());
    private.insert("fc_kind".into(), "active_lease".into());
    private.insert("fc_device_id".into(), device_id.clone());
    private.insert("fc_session_id".into(), session_id.to_owned());
    private.insert("fc_task_id".into(), task_id.to_owned());
    private.insert("fc_lease_expires_at".into(), expires_at.to_string());
    private.insert("fc_lease_revision".into(), next_rev.to_string());

    let start_iso = chrono::DateTime::from_timestamp_millis(now_ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();
    let end_iso = chrono::DateTime::from_timestamp_millis(expires_at)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();

    let write_resp = if let Some(ref lease) = existing {
        let body = serde_json::json!({
            "extendedProperties": { "private": private },
        })
        .to_string();
        http.patch_json_bearer(&get_url, &token, lease.etag.as_deref(), &body)?
    } else {
        let insert_url = format!("{}/calendars/{cal_enc}/events", ctx.api_endpoints.base_url);
        let body = serde_json::json!({
            "id": ACTIVE_LEASE_EVENT_ID,
            "summary": "Focus Active Lease",
            "transparency": "transparent",
            "reminders": { "useDefault": false, "overrides": [] },
            "start": { "dateTime": start_iso },
            "end": { "dateTime": end_iso },
            "extendedProperties": { "private": private },
        })
        .to_string();
        http.post_json_bearer(&insert_url, &token, &body)?
    };
    if write_resp.status == 412 || write_resp.status == 409 {
        return Ok(LeaseAcquireResult {
            status: "occupied".into(),
            active_lease: existing,
            message: "占用槽位刚刚被另一设备更新，请刷新后重试".into(),
        });
    }
    if write_resp.status >= 400 {
        return Ok(LeaseAcquireResult {
            status: "offline_unknown".into(),
            active_lease: None,
            message: format!(
                "获取占用槽位失败（HTTP {}），可选择离线专注",
                write_resp.status
            ),
        });
    }
    let new_etag = serde_json::from_str::<GoogleEvent>(&write_resp.body)
        .ok()
        .and_then(|e| e.etag);
    Ok(LeaseAcquireResult {
        status: "acquired".into(),
        active_lease: Some(ActiveLeaseInfo {
            device_id,
            session_id: session_id.to_owned(),
            task_id: task_id.to_owned(),
            lease_expires_at: expires_at,
            revision: next_rev,
            etag: new_etag,
        }),
        message: "已获取在线专注占用".into(),
    })
}

pub fn renew_active_lease(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    ctx: &LeaseContext<'_>,
    current: &ActiveLeaseInfo,
) -> Result<ActiveLeaseInfo, AppError> {
    let account_id = ctx.account_id;
    let now_ms = ctx.now_ms;
    let records_cal = repo
        .bound_records_calendar(account_id)?
        .ok_or_else(|| AppError::new("records_not_bound", "未绑定 Focus Records 日历"))?;
    let token =
        ensure_valid_access_token(repo, creds, http, ctx.oauth_endpoints, account_id, now_ms)?;
    let cal_enc = percent_encode(&records_cal.calendar_id);
    let url = format!(
        "{}/calendars/{cal_enc}/events/{ACTIVE_LEASE_EVENT_ID}",
        ctx.api_endpoints.base_url
    );
    let next_rev = current.revision + 1;
    let expires_at = now_ms + LEASE_TTL_MS;
    let mut private: BTreeMap<String, String> = BTreeMap::new();
    private.insert("fc_schema".into(), FC_SCHEMA_VERSION.into());
    private.insert("fc_kind".into(), "active_lease".into());
    private.insert("fc_device_id".into(), current.device_id.clone());
    private.insert("fc_session_id".into(), current.session_id.clone());
    private.insert("fc_task_id".into(), current.task_id.clone());
    private.insert("fc_lease_expires_at".into(), expires_at.to_string());
    private.insert("fc_lease_revision".into(), next_rev.to_string());
    let body = serde_json::json!({ "extendedProperties": { "private": private } }).to_string();
    let resp = http.patch_json_bearer(&url, &token, current.etag.as_deref(), &body)?;
    if resp.status == 412 {
        return Err(AppError::new(
            "lease_lost",
            "另一设备已接管专注占用，本机计时已暂停",
        ));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            "network",
            format!("续租失败（HTTP {}）", resp.status),
        ));
    }
    let new_etag = serde_json::from_str::<GoogleEvent>(&resp.body)
        .ok()
        .and_then(|e| e.etag);
    Ok(ActiveLeaseInfo {
        device_id: current.device_id.clone(),
        session_id: current.session_id.clone(),
        task_id: current.task_id.clone(),
        lease_expires_at: expires_at,
        revision: next_rev,
        etag: new_etag,
    })
}
