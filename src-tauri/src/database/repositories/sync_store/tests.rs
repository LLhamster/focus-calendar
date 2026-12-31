use super::*;
use crate::auth::{
    CredentialStore, InMemoryCredentialStore, OAuthClientConfig, OAuthEndpoints,
    PlainHttpTransport, StoredTokens, SCOPE_CALENDAR_LIST_RO, SCOPE_EVENTS_OWNED_RO,
    SCOPE_EVENTS_OWNED_RW, SCOPE_OPENID,
};
use crate::google_sync::{
    backoff_delay_ms, custom_google_event_id, deterministic_task_id, flush_outbox, pull_calendar,
    pull_recurring_instances, refresh_calendars, three_way_merge, CalendarApiEndpoints, PlanFields,
    ThreeWayOutcome,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

fn seed_connected_account(
    repo: &mut TaskRepository,
    creds: &InMemoryCredentialStore,
    write_scope: bool,
) -> GoogleAccount {
    repo.save_oauth_client_config(OAuthClientConfig {
        client_id: "test-client".into(),
        client_secret: None,
    })
    .unwrap();
    let scopes = if write_scope {
        format!("{SCOPE_OPENID} {SCOPE_CALENDAR_LIST_RO} {SCOPE_EVENTS_OWNED_RW}")
    } else {
        format!("{SCOPE_OPENID} {SCOPE_CALENDAR_LIST_RO} {SCOPE_EVENTS_OWNED_RO}")
    };
    let account = repo
        .upsert_account(
            "sub-sync-1",
            Some("sync@example.com"),
            Some("Sync"),
            &scopes,
        )
        .unwrap();
    let tokens = StoredTokens {
        access_token: "valid-token".into(),
        refresh_token: Some("refresh-token".into()),
        expires_at_ms: chrono::Utc::now().timestamp_millis() + 3_600_000,
        scope: scopes,
    };
    creds
        .save(
            &account.credential_ref,
            &serde_json::to_string(&tokens).unwrap(),
        )
        .unwrap();
    account
}

fn spawn_scripted_http_server(
    responses: Vec<(&'static str, String)>,
) -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_bg = recorded.clone();
    let handle = std::thread::spawn(move || {
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            recorded_bg.lock().unwrap().push(req);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });
    (port, recorded, handle)
}

#[test]
fn calendars_paginated_pull_410_rebuild_and_recurring_instances() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let creds = InMemoryCredentialStore::default();
    let account = seed_connected_account(&mut repo, &creds, false);
    let http = PlainHttpTransport;

    // 1. CalendarList returns 1 owner + 1 reader (reader must be filtered out).
    // 2. Initial Events.list page 1 -> page 2 (with timed, all-day, meeting events) -> syncToken "tok-1".
    // 3. Incremental sync with tok-1 -> HTTP 410 -> auto reset & full rebuild -> syncToken "tok-2".
    // 4. Recurring 30d window returns 1 active instance + 1 cancelled instance.
    let (port, recorded, server) = spawn_scripted_http_server(vec![
        (
            "200 OK",
            r#"{"items":[{"id":"cal-own","summary":"我的工作","accessRole":"owner","timeZone":"Asia/Shanghai"},{"id":"cal-shared","summary":"共享日历","accessRole":"reader","timeZone":"UTC"}]}"#.into(),
        ),
        (
            "200 OK",
            r#"{"items":[{"id":"ev-1","etag":"\"e1\"","status":"confirmed","summary":"阅读论文","description":"读完第三章","start":{"dateTime":"2026-12-24T09:00:00+08:00","timeZone":"Asia/Shanghai"},"end":{"dateTime":"2026-12-24T10:00:00+08:00","timeZone":"Asia/Shanghai"}}],"nextPageToken":"p2"}"#.into(),
        ),
        (
            "200 OK",
            r#"{"items":[{"id":"ev-allday","etag":"\"e2\"","status":"confirmed","summary":"全天发布窗口","start":{"date":"2026-12-24"},"end":{"date":"2026-12-25"}},{"id":"ev-meet","etag":"\"e3\"","status":"confirmed","summary":"周会","start":{"dateTime":"2026-12-24T14:00:00+08:00"},"end":{"dateTime":"2026-12-24T15:00:00+08:00"},"attendees":[{"email":"peer@example.com"}]}],"nextSyncToken":"tok-1"}"#.into(),
        ),
        ("410 Gone", r#"{"error":{"code":410,"message":"Sync token expired"}}"#.into()),
        (
            "200 OK",
            r#"{"items":[{"id":"ev-1","etag":"\"e1b\"","status":"confirmed","summary":"阅读论文（已改）","start":{"dateTime":"2026-12-24T09:00:00+08:00","timeZone":"Asia/Shanghai"},"end":{"dateTime":"2026-12-24T10:00:00+08:00","timeZone":"Asia/Shanghai"}}],"nextSyncToken":"tok-2"}"#.into(),
        ),
        (
            "200 OK",
            r#"{"items":[{"id":"rec_20261224","etag":"\"r1\"","status":"confirmed","summary":"每日站会","recurringEventId":"rec-master","originalStartTime":{"dateTime":"2026-12-24T10:00:00+08:00"},"start":{"dateTime":"2026-12-24T10:00:00+08:00","timeZone":"Asia/Shanghai"},"end":{"dateTime":"2026-12-24T10:30:00+08:00","timeZone":"Asia/Shanghai"}},{"id":"rec_20261225","status":"cancelled","recurringEventId":"rec-master","originalStartTime":{"dateTime":"2026-12-25T10:00:00+08:00"}}]}"#.into(),
        ),
    ]);

    let api = CalendarApiEndpoints {
        base_url: format!("http://127.0.0.1:{port}/calendar/v3"),
    };
    let oauth = OAuthEndpoints::default();

    let cals =
        refresh_calendars(&mut repo, &creds, &http, &oauth, &api, &account.account_id).unwrap();
    assert_eq!(cals.len(), 1);
    assert_eq!(cals[0].calendar_id, "cal-own");
    let selected = repo
        .set_calendar_selected(&account.account_id, "cal-own", true)
        .unwrap();
    assert!(selected.selected);

    let (count1, rebuilt1) = pull_calendar(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        &selected,
    )
    .unwrap();
    assert_eq!(count1, 3);
    assert!(!rebuilt1);

    let tasks = repo.list().unwrap();
    assert_eq!(tasks.len(), 3);
    let meeting = tasks.iter().find(|t| t.title == "周会").unwrap();
    assert!(!meeting.managed);
    let allday = tasks.iter().find(|t| t.title == "全天发布窗口").unwrap();
    assert_eq!(allday.all_day_start_date.as_deref(), Some("2026-12-24"));
    assert_eq!(allday.all_day_end_date.as_deref(), Some("2026-12-25"));

    // Verify 410 rebuild updates cursor to tok-2 and preserves remote_sync origin.
    let (count2, rebuilt2) = pull_calendar(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        &selected,
    )
    .unwrap();
    assert_eq!(count2, 1);
    assert!(rebuilt2);
    assert_eq!(
        repo.get_sync_cursor(
            &account.account_id,
            "cal-own",
            crate::google_sync::MAIN_QUERY_FINGERPRINT
        )
        .unwrap()
        .as_deref(),
        Some("tok-2")
    );

    // Pull recurring 30-day instances; verify readonly managed=false and focus timer can start on it.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let rec_count =
        pull_recurring_instances(&mut repo, &creds, &http, &oauth, &api, &selected, now_ms)
            .unwrap();
    assert_eq!(rec_count, 2);
    let rec_task = repo
        .list()
        .unwrap()
        .into_iter()
        .find(|t| t.title == "每日站会")
        .unwrap();
    assert!(!rec_task.managed);
    // Readonly recurring instance refuses edit, but allows starting local focus timer!
    assert_eq!(
        repo.enqueue_google_task_update(
            &rec_task.task_id,
            rec_task.local_revision,
            TaskInput {
                title: "试图改重复实例".into(),
                target_ms: 1_500_000,
                description: String::new(),
                expected_outcome: "".into(),
                time_zone: "Asia/Shanghai".into(),
                planned_start_utc: rec_task.planned_start_utc.clone(),
                planned_end_utc: rec_task.planned_end_utc.clone(),
                all_day_start_date: None,
                all_day_end_date: None,
            },
        )
        .unwrap_err()
        .code,
        "forbidden_event_type"
    );
    let started = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            0,
            crate::timer::TimerAction::Start {
                task_id: rec_task.task_id.clone(),
                focus_ms: 60_000,
                short_break_ms: 10_000,
                long_break_ms: 20_000,
            },
        )
        .unwrap();
    assert_eq!(started.state, "focusing");

    // Verify syncToken request never mixed in timeMin/timeMax.
    let reqs = recorded.lock().unwrap();
    assert!(reqs[3].contains("syncToken=tok-1"));
    assert!(!reqs[3].contains("timeMin="));
    assert!(reqs[5].contains("singleEvents=true"));

    server.join().unwrap();
}

#[test]
fn write_whitelist_409_idempotency_412_three_way_merge_conflicts_and_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let creds = InMemoryCredentialStore::default();
    let account = seed_connected_account(&mut repo, &creds, true);
    repo.upsert_calendars(
        &account.account_id,
        &[GoogleCalendar {
            account_id: account.account_id.clone(),
            calendar_id: "cal-test".into(),
            summary: "测试日历".into(),
            role: "owner".into(),
            selected: true,
            records_calendar: false,
            time_zone: "UTC".into(),
        }],
    )
    .unwrap();

    // Unselected / unknown calendar is rejected.
    assert_eq!(
        repo.enqueue_google_task_create(
            &account.account_id,
            "cal-other",
            TaskInput {
                title: "非法日历".into(),
                target_ms: 1_500_000,
                description: String::new(),
                expected_outcome: "".into(),
                time_zone: "UTC".into(),
                planned_start_utc: Some("2026-12-24T08:00:00Z".into()),
                planned_end_utc: Some("2026-12-24T09:00:00Z".into()),
                all_day_start_date: None,
                all_day_end_date: None,
            },
        )
        .unwrap_err()
        .code,
        "forbidden_calendar"
    );

    // Enqueue create -> verify stable custom event ID format.
    let created = repo
        .enqueue_google_task_create(
            &account.account_id,
            "cal-test",
            TaskInput {
                title: "原始标题".into(),
                target_ms: 1_500_000,
                description: String::new(),
                expected_outcome: "原始描述".into(),
                time_zone: "UTC".into(),
                planned_start_utc: Some("2026-12-24T08:00:00Z".into()),
                planned_end_utc: Some("2026-12-24T09:00:00Z".into()),
                all_day_start_date: None,
                all_day_end_date: None,
            },
        )
        .unwrap();
    let ev_id = custom_google_event_id(&created.task_id);
    assert!(ev_id.starts_with("fc"));
    assert!(!ev_id.contains('-'));
    assert_eq!(
        deterministic_task_id("sub", "cal", "ev"),
        deterministic_task_id("sub", "cal", "ev")
    );

    // Scripted HTTP sequence:
    // 1. POST insert -> 409 Conflict (simulates timeout retry where remote already created it)
    // 2. GET event -> 200 OK with matching fc_task_id & third_party private prop -> idempotent success!
    // 3. PATCH update -> 412 Precondition Failed
    // 4. GET event -> remote changed description only, local changed title only -> auto 3-way merge!
    // 5. PATCH merged -> 200 OK
    // 6. PATCH another edit -> 412 -> GET shows remote also changed title -> Conflict recorded!
    // 7. DELETE -> 429 Too Many Requests -> retry backoff scheduled!
    let ev_get_match = serde_json::json!({
        "id": ev_id,
        "etag": "\"etag-1\"",
        "status": "confirmed",
        "summary": "原始标题",
        "description": "原始描述",
        "start": {"dateTime": "2026-12-24T08:00:00.000Z", "timeZone": "UTC"},
        "end": {"dateTime": "2026-12-24T09:00:00.000Z", "timeZone": "UTC"},
        "extendedProperties": {"private": {"fc_task_id": created.task_id, "third_party": "keep-me"}}
    })
    .to_string();
    let ev_remote_desc_only = serde_json::json!({
        "id": ev_id,
        "etag": "\"etag-2\"",
        "status": "confirmed",
        "summary": "原始标题",
        "description": "远端改了描述",
        "start": {"dateTime": "2026-12-24T08:00:00.000Z", "timeZone": "UTC"},
        "end": {"dateTime": "2026-12-24T09:00:00.000Z", "timeZone": "UTC"},
        "extendedProperties": {"private": {"fc_task_id": created.task_id, "third_party": "keep-me"}}
    })
    .to_string();
    let ev_merged_ok = serde_json::json!({
        "id": ev_id,
        "etag": "\"etag-3\"",
        "status": "confirmed",
        "summary": "本地改了标题",
        "description": "远端改了描述",
        "start": {"dateTime": "2026-12-24T08:00:00.000Z", "timeZone": "UTC"},
        "end": {"dateTime": "2026-12-24T09:00:00.000Z", "timeZone": "UTC"},
        "extendedProperties": {"private": {"fc_task_id": created.task_id, "third_party": "keep-me"}}
    })
    .to_string();
    let ev_remote_title_conflict = serde_json::json!({
        "id": ev_id,
        "etag": "\"etag-4\"",
        "status": "confirmed",
        "summary": "远端冲突标题",
        "description": "远端改了描述",
        "start": {"dateTime": "2026-12-24T08:00:00.000Z", "timeZone": "UTC"},
        "end": {"dateTime": "2026-12-24T09:00:00.000Z", "timeZone": "UTC"},
        "extendedProperties": {"private": {"fc_task_id": created.task_id, "third_party": "keep-me"}}
    })
    .to_string();

    let (port, recorded, server) = spawn_scripted_http_server(vec![
        ("409 Conflict", r#"{"error":{"code":409}}"#.into()),
        ("200 OK", ev_get_match),
        (
            "412 Precondition Failed",
            r#"{"error":{"code":412}}"#.into(),
        ),
        ("200 OK", ev_remote_desc_only),
        ("200 OK", ev_merged_ok),
        (
            "412 Precondition Failed",
            r#"{"error":{"code":412}}"#.into(),
        ),
        ("200 OK", ev_remote_title_conflict),
        ("429 Too Many Requests", r#"{"error":{"code":429}}"#.into()),
    ]);

    let http = PlainHttpTransport;
    let api = CalendarApiEndpoints {
        base_url: format!("http://127.0.0.1:{port}/calendar/v3"),
    };
    let oauth = OAuthEndpoints::default();
    let now = chrono::Utc::now().timestamp_millis();

    // Flush 1: 409 -> GET confirms same fc_task_id -> completed!
    let (pushed, conflicts, retries) = flush_outbox(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        now,
    )
    .unwrap();
    assert_eq!((pushed, conflicts, retries), (1, 0, 0));

    // Edit title locally; remote changed description -> 412 triggers auto 3-way merge.
    let updated = repo
        .enqueue_google_task_update(
            &created.task_id,
            created.local_revision,
            TaskInput {
                title: "本地改了标题".into(),
                target_ms: 1_500_000,
                description: String::new(),
                expected_outcome: "原始描述".into(),
                time_zone: "UTC".into(),
                planned_start_utc: Some("2026-12-24T08:00:00Z".into()),
                planned_end_utc: Some("2026-12-24T09:00:00Z".into()),
                all_day_start_date: None,
                all_day_end_date: None,
            },
        )
        .unwrap();
    let (pushed, conflicts, retries) = flush_outbox(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        now,
    )
    .unwrap();
    assert_eq!((pushed, conflicts, retries), (1, 0, 0));
    let merged_task = repo.list().unwrap().into_iter().next().unwrap();
    assert_eq!(merged_task.title, "本地改了标题");
    assert_eq!(merged_task.expected_outcome, "远端改了描述");

    // Edit title again while remote also edited title -> Conflict recorded!
    repo.enqueue_google_task_update(
        &updated.task_id,
        merged_task.local_revision,
        TaskInput {
            title: "本地冲突标题".into(),
            target_ms: 1_500_000,
            description: String::new(),
            expected_outcome: "远端改了描述".into(),
            time_zone: "UTC".into(),
            planned_start_utc: Some("2026-12-24T08:00:00Z".into()),
            planned_end_utc: Some("2026-12-24T09:00:00Z".into()),
            all_day_start_date: None,
            all_day_end_date: None,
        },
    )
    .unwrap();
    let (pushed, conflicts, retries) = flush_outbox(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        now,
    )
    .unwrap();
    assert_eq!((pushed, conflicts, retries), (0, 1, 0));
    let open_conflicts = repo.list_open_conflicts(&account.account_id).unwrap();
    assert_eq!(open_conflicts.len(), 1);
    assert_eq!(open_conflicts[0].field_set, "title");
    assert_eq!(
        repo.sync_status_summary(&account.account_id).unwrap().state,
        "conflicted"
    );

    // Resolve conflict by accepting remote.
    repo.resolve_conflict_in_db(&open_conflicts[0].conflict_id, "keep_remote")
        .unwrap();
    let after_resolve = repo.list().unwrap().into_iter().next().unwrap();
    assert_eq!(after_resolve.title, "远端冲突标题");

    // Delete task -> 429 schedules exponential backoff retry.
    repo.enqueue_google_task_delete(&after_resolve.task_id, after_resolve.local_revision)
        .unwrap();
    let (pushed, conflicts, retries) = flush_outbox(
        &mut repo,
        &creds,
        &http,
        &oauth,
        &api,
        &account.account_id,
        now,
    )
    .unwrap();
    assert_eq!((pushed, conflicts, retries), (0, 0, 1));
    assert_eq!(backoff_delay_ms(0), 1_000);
    assert_eq!(backoff_delay_ms(3), 8_000);
    assert_eq!(backoff_delay_ms(20), 300_000);

    // Verify PATCH preserved third_party extended property.
    let reqs = recorded.lock().unwrap();
    assert!(reqs[4].contains("\"third_party\":\"keep-me\""));

    server.join().unwrap();
}

#[test]
fn three_way_merge_unit_cases() {
    let base = PlanFields {
        title: "A".into(),
        expected_outcome: "D".into(),
        time_zone: "UTC".into(),
        planned_start_utc: Some("2026-12-24T08:00:00.000Z".into()),
        planned_end_utc: Some("2026-12-24T09:00:00.000Z".into()),
        all_day_start_date: None,
        all_day_end_date: None,
    };
    let mut local = base.clone();
    local.title = "B".into();
    let mut remote = base.clone();
    remote.title = "B".into();
    assert_eq!(
        three_way_merge(&base, &local, &remote),
        ThreeWayOutcome::AcceptRemote(remote.clone())
    );
    remote.title = "C".into();
    assert_eq!(
        three_way_merge(&base, &local, &remote),
        ThreeWayOutcome::Conflict {
            fields: vec!["title".into()]
        }
    );
}
