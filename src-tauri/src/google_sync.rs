use crate::auth::{
    ensure_valid_access_token, percent_encode, CredentialStore, HttpTransport, OAuthEndpoints,
    SCOPE_EVENTS_OWNED_RW,
};
use crate::database::repositories::TaskRepository;
use crate::export::sha256_bytes;
use crate::tasks::{AppError, Task};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const MAIN_QUERY_FINGERPRINT: &str = "singleEvents=false&showDeleted=true";

#[derive(Debug, Clone)]
pub struct CalendarApiEndpoints {
    pub base_url: String,
}

impl Default for CalendarApiEndpoints {
    fn default() -> Self {
        Self {
            base_url: "https://www.googleapis.com/calendar/v3".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleCalendar {
    pub account_id: String,
    pub calendar_id: String,
    pub summary: String,
    pub role: String,
    pub selected: bool,
    pub records_calendar: bool,
    pub time_zone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlanFields {
    pub title: String,
    pub expected_outcome: String,
    pub time_zone: String,
    pub planned_start_utc: Option<String>,
    pub planned_end_utc: Option<String>,
    pub all_day_start_date: Option<String>,
    pub all_day_end_date: Option<String>,
}

impl PlanFields {
    pub fn from_task(task: &Task) -> Self {
        Self {
            title: task.title.clone(),
            expected_outcome: task.expected_outcome.clone(),
            time_zone: task.time_zone.clone(),
            planned_start_utc: task.planned_start_utc.clone(),
            planned_end_utc: task.planned_end_utc.clone(),
            all_day_start_date: task.all_day_start_date.clone(),
            all_day_end_date: task.all_day_end_date.clone(),
        }
    }

    pub fn from_google_event(event: &GoogleEvent, fallback_zone: &str) -> Self {
        let title = event
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("（无标题计划）")
            .to_owned();
        let expected_outcome = event
            .description
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let time_zone = event
            .start
            .as_ref()
            .and_then(|s| s.time_zone.clone())
            .or_else(|| event.end.as_ref().and_then(|e| e.time_zone.clone()))
            .filter(|z| z.parse::<chrono_tz::Tz>().is_ok())
            .unwrap_or_else(|| {
                if fallback_zone.parse::<chrono_tz::Tz>().is_ok() {
                    fallback_zone.to_owned()
                } else {
                    "UTC".into()
                }
            });
        let (planned_start_utc, planned_end_utc, all_day_start_date, all_day_end_date) =
            match (&event.start, &event.end) {
                (Some(s), Some(e)) if s.date_time.is_some() && e.date_time.is_some() => {
                    let start = s
                        .date_time
                        .as_deref()
                        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                        .map(|d| {
                            d.to_utc()
                                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                        });
                    let end = e
                        .date_time
                        .as_deref()
                        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
                        .map(|d| {
                            d.to_utc()
                                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                        });
                    if start.is_some() && end.is_some() && end > start {
                        (start, end, None, None)
                    } else {
                        (None, None, None, None)
                    }
                }
                (Some(s), Some(e)) if s.date.is_some() && e.date.is_some() => {
                    let start = s.date.clone();
                    let end = e.date.clone();
                    if end > start {
                        (None, None, start, end)
                    } else {
                        (None, None, None, None)
                    }
                }
                _ => (None, None, None, None),
            };
        Self {
            title,
            expected_outcome,
            time_zone,
            planned_start_utc,
            planned_end_utc,
            all_day_start_date,
            all_day_end_date,
        }
    }

    fn schedule_key(&self) -> (&str, Option<&str>, Option<&str>, Option<&str>, Option<&str>) {
        (
            self.time_zone.as_str(),
            self.planned_start_utc.as_deref(),
            self.planned_end_utc.as_deref(),
            self.all_day_start_date.as_deref(),
            self.all_day_end_date.as_deref(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreeWayOutcome {
    AcceptRemote(PlanFields),
    PushMerged(PlanFields),
    Conflict { fields: Vec<String> },
}

pub fn three_way_merge(
    base: &PlanFields,
    local: &PlanFields,
    remote: &PlanFields,
) -> ThreeWayOutcome {
    let mut merged = remote.clone();
    let mut conflicts = Vec::new();
    let mut needs_push = false;

    if local.title != base.title {
        if remote.title == base.title || remote.title == local.title {
            merged.title = local.title.clone();
            if remote.title != local.title {
                needs_push = true;
            }
        } else {
            conflicts.push("title".into());
        }
    }

    if local.expected_outcome != base.expected_outcome {
        if remote.expected_outcome == base.expected_outcome
            || remote.expected_outcome == local.expected_outcome
        {
            merged.expected_outcome = local.expected_outcome.clone();
            if remote.expected_outcome != local.expected_outcome {
                needs_push = true;
            }
        } else {
            conflicts.push("description".into());
        }
    }

    if local.schedule_key() != base.schedule_key() {
        if remote.schedule_key() == base.schedule_key()
            || remote.schedule_key() == local.schedule_key()
        {
            merged.time_zone = local.time_zone.clone();
            merged.planned_start_utc = local.planned_start_utc.clone();
            merged.planned_end_utc = local.planned_end_utc.clone();
            merged.all_day_start_date = local.all_day_start_date.clone();
            merged.all_day_end_date = local.all_day_end_date.clone();
            if remote.schedule_key() != local.schedule_key() {
                needs_push = true;
            }
        } else {
            conflicts.push("schedule".into());
        }
    }

    if !conflicts.is_empty() {
        ThreeWayOutcome::Conflict { fields: conflicts }
    } else if needs_push {
        ThreeWayOutcome::PushMerged(merged)
    } else {
        ThreeWayOutcome::AcceptRemote(merged)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventDateTime {
    #[serde(rename = "dateTime", skip_serializing_if = "Option::is_none")]
    pub date_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(rename = "timeZone", skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventExtendedProperties {
    #[serde(default)]
    pub private: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GoogleEvent {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub start: Option<EventDateTime>,
    #[serde(default)]
    pub end: Option<EventDateTime>,
    #[serde(default)]
    pub attendees: Option<Vec<serde_json::Value>>,
    #[serde(rename = "conferenceData", default)]
    pub conference_data: Option<serde_json::Value>,
    #[serde(default)]
    pub recurrence: Option<Vec<String>>,
    #[serde(rename = "recurringEventId", default)]
    pub recurring_event_id: Option<String>,
    #[serde(rename = "originalStartTime", default)]
    pub original_start_time: Option<EventDateTime>,
    #[serde(rename = "extendedProperties", default)]
    pub extended_properties: Option<EventExtendedProperties>,
}

impl GoogleEvent {
    pub fn is_meeting(&self) -> bool {
        self.attendees.as_ref().is_some_and(|a| !a.is_empty()) || self.conference_data.is_some()
    }

    pub fn is_recurring_master(&self) -> bool {
        self.recurrence.as_ref().is_some_and(|r| !r.is_empty())
    }

    pub fn is_recurring_instance(&self) -> bool {
        self.recurring_event_id.is_some()
    }

    pub fn is_readonly_plan(&self) -> bool {
        self.is_meeting() || self.is_recurring_master() || self.is_recurring_instance()
    }

    pub fn original_start_key(&self) -> Option<String> {
        self.original_start_time
            .as_ref()
            .and_then(|ost| ost.date_time.clone().or_else(|| ost.date.clone()))
    }

    pub fn fc_task_id(&self) -> Option<&str> {
        self.extended_properties
            .as_ref()
            .and_then(|ep| ep.private.get("fc_task_id"))
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxEntry {
    pub operation_id: String,
    pub account_id: String,
    pub entity_key: String,
    pub operation_kind: String,
    pub payload: String,
    pub base_etag: Option<String>,
    pub depends_on: Option<String>,
    pub attempt_count: i64,
    pub retry_at: Option<i64>,
    pub state: String,
    pub last_error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConflict {
    pub conflict_id: String,
    pub account_id: String,
    pub entity_key: String,
    pub base_json: Option<String>,
    pub local_json: Option<String>,
    pub remote_json: Option<String>,
    pub field_set: String,
    pub resolution: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncStatusSummary {
    pub account_id: String,
    pub account_status: String,
    pub has_write_scope: bool,
    pub selected_calendars_count: usize,
    pub last_success_at: Option<String>,
    pub pending_outbox_count: usize,
    pub failed_outbox_count: usize,
    pub open_conflicts_count: usize,
    pub state: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncRunReport {
    pub calendars_synced: usize,
    pub pulled_events: usize,
    pub recurring_instances_pulled: usize,
    pub rebuilt_410_count: usize,
    pub pushed_operations: usize,
    pub conflicts_created: usize,
    pub retries_scheduled: usize,
}

pub fn deterministic_task_id(google_sub: &str, calendar_id: &str, event_key: &str) -> String {
    let input = format!("fc:v1:task\0{google_sub}\0{calendar_id}\0{event_key}");
    let digest = sha256_bytes(input.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0F) | 0x50;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    Uuid::from_bytes(bytes).to_string()
}

pub fn custom_google_event_id(task_id: &str) -> String {
    let hex: String = task_id
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    format!("fc{hex}")
}

pub fn backoff_delay_ms(attempt_count: i64) -> i64 {
    let shift = attempt_count.clamp(0, 9) as u32;
    (1_000i64.saturating_mul(1i64 << shift)).min(300_000)
}

#[derive(Deserialize)]
struct CalendarListResponse {
    #[serde(default)]
    items: Vec<CalendarListItem>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct CalendarListItem {
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(rename = "accessRole", default)]
    access_role: String,
    #[serde(rename = "timeZone", default)]
    time_zone: String,
}

#[derive(Deserialize)]
struct EventsListResponse {
    #[serde(default)]
    items: Vec<GoogleEvent>,
    #[serde(rename = "nextPageToken", default)]
    next_page_token: Option<String>,
    #[serde(rename = "nextSyncToken", default)]
    next_sync_token: Option<String>,
}

pub fn refresh_calendars(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
) -> Result<Vec<GoogleCalendar>, AppError> {
    let token = ensure_valid_access_token(
        repo,
        creds,
        http,
        oauth_endpoints,
        account_id,
        chrono::Utc::now().timestamp_millis(),
    )?;
    let mut page_token: Option<String> = None;
    let mut owned = Vec::new();
    loop {
        let mut url = format!("{}/users/me/calendarList", api_endpoints.base_url);
        if let Some(pt) = page_token.as_deref() {
            url.push_str(&format!("?pageToken={}", percent_encode(pt)));
        }
        let resp = http.get_bearer(&url, &token)?;
        if resp.status == 401 {
            repo.set_account_status(account_id, "reauth_required")?;
            return Err(AppError::new(
                "reauth_required",
                "Google 授权已失效，请重新登录",
            ));
        }
        if resp.status >= 400 {
            return Err(AppError::new(
                "calendar_api",
                format!("读取日历列表失败（HTTP {}）", resp.status),
            ));
        }
        let parsed: CalendarListResponse = serde_json::from_str(&resp.body)
            .map_err(|e| AppError::new("calendar_api", format!("解析日历列表失败：{e}")))?;
        for item in parsed.items {
            if item.access_role == "owner" {
                owned.push(GoogleCalendar {
                    account_id: account_id.to_owned(),
                    calendar_id: item.id,
                    summary: item.summary,
                    role: item.access_role,
                    selected: false,
                    records_calendar: false,
                    time_zone: if item.time_zone.is_empty() {
                        "UTC".into()
                    } else {
                        item.time_zone
                    },
                });
            }
        }
        page_token = parsed.next_page_token;
        if page_token.is_none() {
            break;
        }
    }
    repo.upsert_calendars(account_id, &owned)?;
    repo.list_calendars(account_id)
}

pub fn pull_calendar(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    calendar: &GoogleCalendar,
) -> Result<(usize, bool), AppError> {
    let account = repo.account_by_id(account_id)?;
    let token = ensure_valid_access_token(
        repo,
        creds,
        http,
        oauth_endpoints,
        account_id,
        chrono::Utc::now().timestamp_millis(),
    )?;
    let mut rebuilt = false;
    loop {
        let cursor =
            repo.get_sync_cursor(account_id, &calendar.calendar_id, MAIN_QUERY_FINGERPRINT)?;
        let mut page_token: Option<String> = None;
        let mut collected = Vec::new();
        let mut next_sync_token: Option<String> = None;
        let mut hit_410 = false;

        loop {
            let cal_encoded = percent_encode(&calendar.calendar_id);
            let mut url = format!(
                "{}/calendars/{cal_encoded}/events?singleEvents=false&showDeleted=true",
                api_endpoints.base_url
            );
            if let Some(ref st) = cursor {
                url.push_str(&format!("&syncToken={}", percent_encode(st)));
            }
            if let Some(pt) = page_token.as_deref() {
                url.push_str(&format!("&pageToken={}", percent_encode(pt)));
            }
            let resp = http.get_bearer(&url, &token)?;
            if resp.status == 410 && cursor.is_some() && !rebuilt {
                repo.reset_sync_cursor_for_410(
                    account_id,
                    &calendar.calendar_id,
                    MAIN_QUERY_FINGERPRINT,
                )?;
                rebuilt = true;
                hit_410 = true;
                break;
            }
            if resp.status == 401 {
                repo.set_account_status(account_id, "reauth_required")?;
                return Err(AppError::new(
                    "reauth_required",
                    "Google 授权已失效，请重新登录",
                ));
            }
            if resp.status >= 400 {
                return Err(AppError::new(
                    "calendar_api",
                    format!("拉取日历事件失败（HTTP {}）", resp.status),
                ));
            }
            let parsed: EventsListResponse = serde_json::from_str(&resp.body)
                .map_err(|e| AppError::new("calendar_api", format!("解析事件列表失败：{e}")))?;
            collected.extend(parsed.items);
            if parsed.next_sync_token.is_some() {
                next_sync_token = parsed.next_sync_token;
            }
            page_token = parsed.next_page_token;
            if page_token.is_none() {
                break;
            }
        }

        if hit_410 {
            continue;
        }
        let count = collected.len();
        repo.apply_remote_pull_batch(
            &account,
            calendar,
            &collected,
            next_sync_token.as_deref(),
            MAIN_QUERY_FINGERPRINT,
        )?;
        return Ok((count, rebuilt));
    }
}

pub fn pull_recurring_instances(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    calendar: &GoogleCalendar,
    now_ms: i64,
) -> Result<usize, AppError> {
    let account_id = calendar.account_id.as_str();
    let account = repo.account_by_id(account_id)?;
    let token = ensure_valid_access_token(repo, creds, http, oauth_endpoints, account_id, now_ms)?;
    let thirty_days_ms = 30i64 * 24 * 3600 * 1000;
    let time_min = chrono::DateTime::from_timestamp_millis(now_ms - thirty_days_ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();
    let time_max = chrono::DateTime::from_timestamp_millis(now_ms + thirty_days_ms)
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();

    let mut page_token: Option<String> = None;
    let mut instances = Vec::new();
    loop {
        let cal_encoded = percent_encode(&calendar.calendar_id);
        let mut url = format!(
            "{}/calendars/{cal_encoded}/events?singleEvents=true&showDeleted=true&timeMin={}&timeMax={}",
            api_endpoints.base_url,
            percent_encode(&time_min),
            percent_encode(&time_max),
        );
        if let Some(pt) = page_token.as_deref() {
            url.push_str(&format!("&pageToken={}", percent_encode(pt)));
        }
        let resp = http.get_bearer(&url, &token)?;
        if resp.status == 401 {
            repo.set_account_status(account_id, "reauth_required")?;
            return Err(AppError::new(
                "reauth_required",
                "Google 授权已失效，请重新登录",
            ));
        }
        if resp.status >= 400 {
            return Err(AppError::new(
                "calendar_api",
                format!("拉取重复事件实例窗口失败（HTTP {}）", resp.status),
            ));
        }
        let parsed: EventsListResponse = serde_json::from_str(&resp.body)
            .map_err(|e| AppError::new("calendar_api", format!("解析重复实例失败：{e}")))?;
        for item in parsed.items {
            if item.is_recurring_instance() {
                instances.push(item);
            }
        }
        page_token = parsed.next_page_token;
        if page_token.is_none() {
            break;
        }
    }
    let count = instances.len();
    repo.apply_recurring_instances(&account, calendar, &instances)?;
    Ok(count)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxPlanPayload {
    pub task_id: String,
    pub calendar_id: String,
    pub event_id: String,
    pub fields: PlanFields,
}

fn build_event_json(
    payload: &OutboxPlanPayload,
    include_id: bool,
    existing_private_props: Option<&BTreeMap<String, String>>,
) -> serde_json::Value {
    let mut private = existing_private_props.cloned().unwrap_or_default();
    private.insert("fc_task_id".into(), payload.task_id.clone());
    let (start, end) = if let (Some(s), Some(e)) = (
        payload.fields.planned_start_utc.as_ref(),
        payload.fields.planned_end_utc.as_ref(),
    ) {
        (
            serde_json::json!({ "dateTime": s, "timeZone": payload.fields.time_zone }),
            serde_json::json!({ "dateTime": e, "timeZone": payload.fields.time_zone }),
        )
    } else if let (Some(s), Some(e)) = (
        payload.fields.all_day_start_date.as_ref(),
        payload.fields.all_day_end_date.as_ref(),
    ) {
        (
            serde_json::json!({ "date": s }),
            serde_json::json!({ "date": e }),
        )
    } else {
        (serde_json::Value::Null, serde_json::Value::Null)
    };
    let mut obj = serde_json::Map::new();
    if include_id {
        obj.insert("id".into(), serde_json::json!(payload.event_id));
    }
    obj.insert("summary".into(), serde_json::json!(payload.fields.title));
    obj.insert(
        "description".into(),
        serde_json::json!(payload.fields.expected_outcome),
    );
    if !start.is_null() && !end.is_null() {
        obj.insert("start".into(), start);
        obj.insert("end".into(), end);
    }
    obj.insert(
        "extendedProperties".into(),
        serde_json::json!({ "private": private }),
    );
    serde_json::Value::Object(obj)
}

pub fn flush_outbox(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    now_ms: i64,
) -> Result<(usize, usize, usize), AppError> {
    let account = repo.account_by_id(account_id)?;
    if !account
        .granted_scopes
        .iter()
        .any(|s| s == SCOPE_EVENTS_OWNED_RW)
    {
        return Ok((0, 0, 0));
    }
    let due = repo.list_due_outbox(account_id, now_ms)?;
    if due.is_empty() {
        return Ok((0, 0, 0));
    }
    let token = ensure_valid_access_token(repo, creds, http, oauth_endpoints, account_id, now_ms)?;
    let mut pushed = 0usize;
    let mut conflicts = 0usize;
    let mut retries = 0usize;

    for entry in due {
        let payload: OutboxPlanPayload = serde_json::from_str(&entry.payload)
            .map_err(|e| AppError::new("outbox_data", e.to_string()))?;
        let cal_enc = percent_encode(&payload.calendar_id);
        let ev_enc = percent_encode(&payload.event_id);

        match entry.operation_kind.as_str() {
            "insert" => {
                let url = format!("{}/calendars/{cal_enc}/events", api_endpoints.base_url);
                let body = build_event_json(&payload, true, None).to_string();
                let resp = match http.post_json_bearer(&url, &token, &body) {
                    Ok(r) => r,
                    Err(e) => {
                        let delay = backoff_delay_ms(entry.attempt_count);
                        repo.mark_outbox_retry(&entry.operation_id, now_ms + delay, &e.message)?;
                        retries += 1;
                        continue;
                    }
                };
                if resp.status == 200 || resp.status == 201 {
                    let created: GoogleEvent = serde_json::from_str(&resp.body)
                        .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
                    repo.update_event_link_after_push(
                        account_id,
                        &payload.calendar_id,
                        &payload.event_id,
                        &payload.task_id,
                        &created,
                        &payload.fields,
                    )?;
                    repo.mark_outbox_completed(&entry.operation_id)?;
                    pushed += 1;
                } else if resp.status == 409 {
                    // Idempotent check: GET same stable event_id and verify fc_task_id.
                    let get_url = format!(
                        "{}/calendars/{cal_enc}/events/{ev_enc}",
                        api_endpoints.base_url
                    );
                    let get_resp = http.get_bearer(&get_url, &token)?;
                    if get_resp.status == 200 {
                        let existing: GoogleEvent = serde_json::from_str(&get_resp.body)
                            .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
                        if existing.fc_task_id() == Some(payload.task_id.as_str()) {
                            repo.update_event_link_after_push(
                                account_id,
                                &payload.calendar_id,
                                &payload.event_id,
                                &payload.task_id,
                                &existing,
                                &payload.fields,
                            )?;
                            repo.mark_outbox_completed(&entry.operation_id)?;
                            pushed += 1;
                        } else {
                            repo.record_conflict(
                                account_id,
                                &entry.entity_key,
                                None,
                                Some(&serde_json::to_string(&payload.fields).unwrap_or_default()),
                                Some(&get_resp.body),
                                "event_id_collision",
                            )?;
                            repo.mark_outbox_conflicted(
                                &entry.operation_id,
                                "远端已存在不同任务的同 ID 事件",
                            )?;
                            conflicts += 1;
                        }
                    } else {
                        let delay = backoff_delay_ms(entry.attempt_count);
                        repo.mark_outbox_retry(
                            &entry.operation_id,
                            now_ms + delay,
                            &format!("409 确认 GET 失败（HTTP {}）", get_resp.status),
                        )?;
                        retries += 1;
                    }
                } else if resp.status == 429 || resp.status >= 500 {
                    let delay = backoff_delay_ms(entry.attempt_count);
                    repo.mark_outbox_retry(
                        &entry.operation_id,
                        now_ms + delay,
                        &format!("HTTP {} 限流或服务异常", resp.status),
                    )?;
                    retries += 1;
                } else if resp.status == 401 {
                    repo.set_account_status(account_id, "reauth_required")?;
                    return Err(AppError::new("reauth_required", "Google 授权已失效"));
                } else {
                    repo.mark_outbox_failed(
                        &entry.operation_id,
                        &format!("创建计划失败（HTTP {}）", resp.status),
                    )?;
                }
            }
            "patch" => {
                let url = format!(
                    "{}/calendars/{cal_enc}/events/{ev_enc}",
                    api_endpoints.base_url
                );
                let link_info = repo.event_link_by_task(account_id, &payload.task_id)?;
                let existing_props = link_info
                    .as_ref()
                    .and_then(|l| l.remote_snapshot.as_deref())
                    .and_then(|s| serde_json::from_str::<GoogleEvent>(s).ok())
                    .and_then(|e| e.extended_properties)
                    .map(|ep| ep.private);
                let etag = entry
                    .base_etag
                    .as_deref()
                    .or_else(|| link_info.as_ref().and_then(|l| l.etag.as_deref()));
                let body = build_event_json(&payload, false, existing_props.as_ref()).to_string();
                let resp = match http.patch_json_bearer(&url, &token, etag, &body) {
                    Ok(r) => r,
                    Err(e) => {
                        let delay = backoff_delay_ms(entry.attempt_count);
                        repo.mark_outbox_retry(&entry.operation_id, now_ms + delay, &e.message)?;
                        retries += 1;
                        continue;
                    }
                };
                if resp.status == 200 {
                    let updated: GoogleEvent = serde_json::from_str(&resp.body)
                        .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
                    repo.update_event_link_after_push(
                        account_id,
                        &payload.calendar_id,
                        &payload.event_id,
                        &payload.task_id,
                        &updated,
                        &payload.fields,
                    )?;
                    repo.mark_outbox_completed(&entry.operation_id)?;
                    pushed += 1;
                } else if resp.status == 412 {
                    // Re-GET latest remote event and perform 3-way merge.
                    let get_resp = http.get_bearer(&url, &token)?;
                    if get_resp.status == 404 || get_resp.status == 410 {
                        repo.record_conflict(
                            account_id,
                            &entry.entity_key,
                            link_info.as_ref().and_then(|l| l.base_snapshot.as_deref()),
                            Some(&serde_json::to_string(&payload.fields).unwrap_or_default()),
                            None,
                            "remote_deleted",
                        )?;
                        repo.mark_outbox_conflicted(
                            &entry.operation_id,
                            "远端事件已删除，但本地有未同步修改",
                        )?;
                        conflicts += 1;
                        continue;
                    }
                    if get_resp.status != 200 {
                        let delay = backoff_delay_ms(entry.attempt_count);
                        repo.mark_outbox_retry(
                            &entry.operation_id,
                            now_ms + delay,
                            &format!("412 重取远端失败（HTTP {}）", get_resp.status),
                        )?;
                        retries += 1;
                        continue;
                    }
                    let remote_ev: GoogleEvent = serde_json::from_str(&get_resp.body)
                        .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
                    if remote_ev.status.as_deref() == Some("cancelled") {
                        repo.record_conflict(
                            account_id,
                            &entry.entity_key,
                            link_info.as_ref().and_then(|l| l.base_snapshot.as_deref()),
                            Some(&serde_json::to_string(&payload.fields).unwrap_or_default()),
                            None,
                            "remote_deleted",
                        )?;
                        repo.mark_outbox_conflicted(
                            &entry.operation_id,
                            "远端事件已删除，但本地有未同步修改",
                        )?;
                        conflicts += 1;
                        continue;
                    }
                    let remote_fields =
                        PlanFields::from_google_event(&remote_ev, &payload.fields.time_zone);
                    let base_fields = link_info
                        .as_ref()
                        .and_then(|l| l.base_snapshot.as_deref())
                        .and_then(|s| serde_json::from_str::<PlanFields>(s).ok())
                        .unwrap_or_else(|| remote_fields.clone());
                    match three_way_merge(&base_fields, &payload.fields, &remote_fields) {
                        ThreeWayOutcome::AcceptRemote(merged) => {
                            repo.apply_merged_fields_to_task(&payload.task_id, &merged)?;
                            repo.update_event_link_after_push(
                                account_id,
                                &payload.calendar_id,
                                &payload.event_id,
                                &payload.task_id,
                                &remote_ev,
                                &merged,
                            )?;
                            repo.mark_outbox_completed(&entry.operation_id)?;
                            pushed += 1;
                        }
                        ThreeWayOutcome::PushMerged(merged) => {
                            let merged_payload = OutboxPlanPayload {
                                task_id: payload.task_id.clone(),
                                calendar_id: payload.calendar_id.clone(),
                                event_id: payload.event_id.clone(),
                                fields: merged.clone(),
                            };
                            let merged_props =
                                remote_ev.extended_properties.as_ref().map(|ep| &ep.private);
                            let retry_body =
                                build_event_json(&merged_payload, false, merged_props).to_string();
                            let retry_resp = http.patch_json_bearer(
                                &url,
                                &token,
                                remote_ev.etag.as_deref(),
                                &retry_body,
                            )?;
                            if retry_resp.status == 200 {
                                let final_ev: GoogleEvent = serde_json::from_str(&retry_resp.body)
                                    .map_err(|e| AppError::new("calendar_api", e.to_string()))?;
                                repo.apply_merged_fields_to_task(&payload.task_id, &merged)?;
                                repo.update_event_link_after_push(
                                    account_id,
                                    &payload.calendar_id,
                                    &payload.event_id,
                                    &payload.task_id,
                                    &final_ev,
                                    &merged,
                                )?;
                                repo.mark_outbox_completed(&entry.operation_id)?;
                                pushed += 1;
                            } else {
                                let delay = backoff_delay_ms(entry.attempt_count);
                                repo.mark_outbox_retry(
                                    &entry.operation_id,
                                    now_ms + delay,
                                    &format!("三方合并后提交失败（HTTP {}）", retry_resp.status),
                                )?;
                                retries += 1;
                            }
                        }
                        ThreeWayOutcome::Conflict { fields } => {
                            repo.record_conflict(
                                account_id,
                                &entry.entity_key,
                                Some(&serde_json::to_string(&base_fields).unwrap_or_default()),
                                Some(&serde_json::to_string(&payload.fields).unwrap_or_default()),
                                Some(&serde_json::to_string(&remote_fields).unwrap_or_default()),
                                &fields.join(","),
                            )?;
                            repo.update_event_link_remote_only(
                                account_id,
                                &payload.calendar_id,
                                &payload.event_id,
                                &remote_ev,
                            )?;
                            repo.mark_outbox_conflicted(
                                &entry.operation_id,
                                &format!("并发修改冲突：{}", fields.join(",")),
                            )?;
                            conflicts += 1;
                        }
                    }
                } else if resp.status == 429 || resp.status >= 500 {
                    let delay = backoff_delay_ms(entry.attempt_count);
                    repo.mark_outbox_retry(
                        &entry.operation_id,
                        now_ms + delay,
                        &format!("HTTP {} 限流或服务异常", resp.status),
                    )?;
                    retries += 1;
                } else if resp.status == 401 {
                    repo.set_account_status(account_id, "reauth_required")?;
                    return Err(AppError::new("reauth_required", "Google 授权已失效"));
                } else {
                    repo.mark_outbox_failed(
                        &entry.operation_id,
                        &format!("更新计划失败（HTTP {}）", resp.status),
                    )?;
                }
            }
            "delete" => {
                let url = format!(
                    "{}/calendars/{cal_enc}/events/{ev_enc}",
                    api_endpoints.base_url
                );
                let resp = match http.delete_bearer(&url, &token, entry.base_etag.as_deref()) {
                    Ok(r) => r,
                    Err(e) => {
                        let delay = backoff_delay_ms(entry.attempt_count);
                        repo.mark_outbox_retry(&entry.operation_id, now_ms + delay, &e.message)?;
                        retries += 1;
                        continue;
                    }
                };
                if resp.status == 204
                    || resp.status == 200
                    || resp.status == 404
                    || resp.status == 410
                {
                    repo.ack_tombstone(account_id, &entry.entity_key)?;
                    repo.mark_outbox_completed(&entry.operation_id)?;
                    pushed += 1;
                } else if resp.status == 412 {
                    let get_resp = http.get_bearer(&url, &token)?;
                    let remote_json = if get_resp.status == 200 {
                        Some(get_resp.body)
                    } else {
                        None
                    };
                    repo.record_conflict(
                        account_id,
                        &entry.entity_key,
                        None,
                        Some("{\"deleted\":true}"),
                        remote_json.as_deref(),
                        "delete_vs_remote_edit",
                    )?;
                    repo.mark_outbox_conflicted(
                        &entry.operation_id,
                        "本地删除但远端已修改，需人工确认",
                    )?;
                    conflicts += 1;
                } else if resp.status == 429 || resp.status >= 500 {
                    let delay = backoff_delay_ms(entry.attempt_count);
                    repo.mark_outbox_retry(
                        &entry.operation_id,
                        now_ms + delay,
                        &format!("HTTP {} 限流或服务异常", resp.status),
                    )?;
                    retries += 1;
                } else if resp.status == 401 {
                    repo.set_account_status(account_id, "reauth_required")?;
                    return Err(AppError::new("reauth_required", "Google 授权已失效"));
                } else {
                    repo.mark_outbox_failed(
                        &entry.operation_id,
                        &format!("删除计划失败（HTTP {}）", resp.status),
                    )?;
                }
            }
            _ => {
                repo.mark_outbox_failed(&entry.operation_id, "未知的同步操作类型")?;
            }
        }
    }
    Ok((pushed, conflicts, retries))
}

pub fn sync_account(
    repo: &mut TaskRepository,
    creds: &dyn CredentialStore,
    http: &dyn HttpTransport,
    oauth_endpoints: &OAuthEndpoints,
    api_endpoints: &CalendarApiEndpoints,
    account_id: &str,
    now_ms: i64,
) -> Result<SyncRunReport, AppError> {
    let mut report = SyncRunReport::default();
    let calendars: Vec<GoogleCalendar> = repo
        .list_calendars(account_id)?
        .into_iter()
        .filter(|c| c.selected)
        .collect();
    for cal in &calendars {
        let (pulled, rebuilt) = pull_calendar(
            repo,
            creds,
            http,
            oauth_endpoints,
            api_endpoints,
            account_id,
            cal,
        )?;
        report.calendars_synced += 1;
        report.pulled_events += pulled;
        if rebuilt {
            report.rebuilt_410_count += 1;
        }
        let recurring_count = pull_recurring_instances(
            repo,
            creds,
            http,
            oauth_endpoints,
            api_endpoints,
            cal,
            now_ms,
        )?;
        report.recurring_instances_pulled += recurring_count;
    }
    let (pushed, conflicts, retries) = flush_outbox(
        repo,
        creds,
        http,
        oauth_endpoints,
        api_endpoints,
        account_id,
        now_ms,
    )?;
    report.pushed_operations = pushed;
    report.conflicts_created = conflicts;
    report.retries_scheduled = retries;
    Ok(report)
}
