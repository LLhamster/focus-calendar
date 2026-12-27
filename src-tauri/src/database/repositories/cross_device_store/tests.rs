use super::*;
use crate::auth::{
    CredentialStore, InMemoryCredentialStore, OAuthClientConfig, OAuthEndpoints,
    PlainHttpTransport, StoredTokens, SCOPE_CALENDAR_APP_CREATED, SCOPE_CALENDAR_LIST_RO,
    SCOPE_EVENTS_OWNED_RW, SCOPE_OPENID,
};
use crate::cross_device::{
    acquire_active_lease, compute_segment_payload_hash, create_records_calendar,
    discover_records_calendars, renew_active_lease, sync_focus_records, LeaseContext,
    SegmentRecord, ACTIVE_LEASE_EVENT_ID, FOCUS_RECORDS_MARKER,
};
use crate::google_sync::CalendarApiEndpoints;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

fn setup_account(repo: &mut TaskRepository, creds: &InMemoryCredentialStore) -> String {
    repo.save_oauth_client_config(OAuthClientConfig {
        client_id: "c1".into(),
        client_secret: None,
    })
    .unwrap();
    let scopes = format!(
        "{SCOPE_OPENID} {SCOPE_CALENDAR_LIST_RO} {SCOPE_EVENTS_OWNED_RW} {SCOPE_CALENDAR_APP_CREATED}"
    );
    let acc = repo
        .upsert_account("sub-dual", Some("dual@example.com"), Some("Dual"), &scopes)
        .unwrap();
    let tokens = StoredTokens {
        access_token: "tok-dual".into(),
        refresh_token: Some("ref-dual".into()),
        expires_at_ms: chrono::Utc::now().timestamp_millis() + 3_600_000,
        scope: scopes,
    };
    creds
        .save(
            &acc.credential_ref,
            &serde_json::to_string(&tokens).unwrap(),
        )
        .unwrap();
    acc.account_id
}

#[derive(Default)]
struct MockCalendarState {
    calendars: Vec<serde_json::Value>,
    events: BTreeMap<String, serde_json::Value>,
    etag_seq: u64,
    calendar_deleted: bool,
}

fn spawn_stateful_mock_server(
    state: Arc<Mutex<MockCalendarState>>,
    max_requests: usize,
) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 16384];
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let first_line = req.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("GET");
            let path = parts.next().unwrap_or("/");
            let body = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
            let if_match = req
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("if-match:"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_owned());

            let mut st = state.lock().unwrap();
            let (status, resp_body) = if st.calendar_deleted && path.contains("/calendars/") {
                ("404 Not Found", r#"{"error":{"code":404}}"#.into())
            } else if method == "GET" && path.starts_with("/calendar/v3/users/me/calendarList") {
                (
                    "200 OK",
                    serde_json::json!({ "items": st.calendars }).to_string(),
                )
            } else if method == "POST" && path == "/calendar/v3/calendars" {
                let mut val: serde_json::Value = serde_json::from_str(body).unwrap();
                val["id"] = serde_json::json!("cal-records-1");
                val["accessRole"] = serde_json::json!("owner");
                st.calendars.push(val.clone());
                ("200 OK", val.to_string())
            } else if method == "GET" && path.contains("/events/") {
                let ev_id = path
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .split('?')
                    .next()
                    .unwrap_or("");
                if let Some(ev) = st.events.get(ev_id) {
                    ("200 OK", ev.to_string())
                } else {
                    ("404 Not Found", r#"{"error":{"code":404}}"#.into())
                }
            } else if method == "GET" && path.contains("/events") {
                let items: Vec<_> = st.events.values().cloned().collect();
                (
                    "200 OK",
                    serde_json::json!({ "items": items, "nextSyncToken": "rec-tok" }).to_string(),
                )
            } else if method == "POST" && path.contains("/events") {
                let mut val: serde_json::Value = serde_json::from_str(body).unwrap();
                let id = val["id"].as_str().unwrap_or("").to_owned();
                if st.events.contains_key(&id) {
                    ("409 Conflict", r#"{"error":{"code":409}}"#.into())
                } else {
                    st.etag_seq += 1;
                    val["etag"] = serde_json::json!(format!("\"et-{}\"", st.etag_seq));
                    st.events.insert(id, val.clone());
                    ("200 OK", val.to_string())
                }
            } else if method == "PATCH" && path.contains("/events/") {
                let ev_id = path
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .split('?')
                    .next()
                    .unwrap_or("");
                if let Some(existing) = st.events.get(ev_id).cloned() {
                    let cur_etag = existing["etag"].as_str().unwrap_or("");
                    if let Some(ref wanted) = if_match {
                        if wanted != cur_etag {
                            let resp = "HTTP/1.1 412 Precondition Failed\r\nContent-Type: application/json\r\nContent-Length: 22\r\nConnection: close\r\n\r\n{\"error\":{\"code\":412}}";
                            let _ = stream.write_all(resp.as_bytes());
                            continue;
                        }
                    }
                    let patch: serde_json::Value = serde_json::from_str(body).unwrap();
                    let mut updated = existing;
                    if let Some(ep) = patch.get("extendedProperties") {
                        updated["extendedProperties"] = ep.clone();
                    }
                    st.etag_seq += 1;
                    updated["etag"] = serde_json::json!(format!("\"et-{}\"", st.etag_seq));
                    st.events.insert(ev_id.to_owned(), updated.clone());
                    ("200 OK", updated.to_string())
                } else {
                    ("404 Not Found", r#"{"error":{"code":404}}"#.into())
                }
            } else {
                ("404 Not Found", r#"{"error":{"code":404}}"#.into())
            };
            drop(st);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (port, handle)
}

#[test]
fn dual_device_segments_completeness_task_state_and_overlap_simulation() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let mut repo_a = TaskRepository::open(&dir_a.path().join("a.sqlite3")).unwrap();
    let mut repo_b = TaskRepository::open(&dir_b.path().join("b.sqlite3")).unwrap();
    let creds_a = InMemoryCredentialStore::default();
    let creds_b = InMemoryCredentialStore::default();
    let acc_a = setup_account(&mut repo_a, &creds_a);
    let acc_b = setup_account(&mut repo_b, &creds_b);
    let http = PlainHttpTransport;
    let oauth = OAuthEndpoints::default();

    let state = Arc::new(Mutex::new(MockCalendarState::default()));
    let (port, server) = spawn_stateful_mock_server(state.clone(), 16);
    let api = CalendarApiEndpoints {
        base_url: format!("http://127.0.0.1:{port}/calendar/v3"),
    };

    // Device A creates Focus Records; Device B discovers and binds the same calendar.
    let cal_a = create_records_calendar(
        &mut repo_a,
        &creds_a,
        &http,
        &oauth,
        &api,
        &acc_a,
        "Asia/Shanghai",
    )
    .unwrap();
    let cands_b =
        discover_records_calendars(&mut repo_b, &creds_b, &http, &oauth, &api, &acc_b).unwrap();
    assert_eq!(cands_b.len(), 1);
    assert_eq!(cands_b[0].calendar_id, cal_a.calendar_id);
    repo_b
        .bind_records_calendar(
            &acc_b,
            &cands_b[0].calendar_id,
            &cands_b[0].summary,
            &cands_b[0].time_zone,
        )
        .unwrap();

    // Seed same task on A and B, and a finished 2-segment session on Device A (45s + 30s = 75s).
    let shared_task_id = "task-shared-1";
    for (repo, acc) in [(&mut repo_a, &acc_a), (&mut repo_b, &acc_b)] {
        repo.connection
            .execute(
                "INSERT INTO tasks(task_id,title,status,target_ms,time_zone,source_kind,account_id,managed) VALUES(?1,'跨设备任务','open',1500000,'UTC','google_calendar',?2,1)",
                params![shared_task_id, acc],
            )
            .unwrap();
    }
    let dev_a = repo_a.local_device_id().unwrap();
    repo_a
        .connection
        .execute(
            "INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES('sess-a1',?1,?2,'finished','跨设备任务','',1500000,1500000,'UTC',1700000000000,1700000100000,'completed',1700000100000,75000)",
            params![shared_task_id, dev_a],
        )
        .unwrap();
    repo_a
        .connection
        .execute(
            "INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid,sync_state) VALUES('seg-a-0','sess-a1',0,1700000000000,1700000045000,45000,1,'local'),('seg-a-1','sess-a1',1,1700000070000,1700000100000,30000,1,'local')",
            [],
        )
        .unwrap();
    // Mark task completed on Device A.
    repo_a
        .connection
        .execute(
            "UPDATE tasks SET status='completed' WHERE task_id=?1",
            [shared_task_id],
        )
        .unwrap();

    // Device A syncs -> uploads 2 segments + 1 task_state.
    let now = chrono::Utc::now().timestamp_millis();
    let rep_a =
        sync_focus_records(&mut repo_a, &creds_a, &http, &oauth, &api, &acc_a, now).unwrap();
    assert_eq!(rep_a.segments_uploaded, 2);
    assert_eq!(rep_a.task_states_synced, 1);

    // Check incomplete session protection on Device B: insert only 1 of 2 segments locally first.
    let mut partial = SegmentRecord {
        segment_id: "partial-0".into(),
        event_id: "fcsegpartial0".into(),
        task_id: shared_task_id.into(),
        session_id: "sess-incomplete".into(),
        device_id: "dev-other".into(),
        ordinal: 0,
        segment_count: 2,
        active_ms: 20_000,
        started_at_utc: 1700000200000,
        ended_at_utc: 1700000220000,
        session_start_utc: 1700000200000,
        session_end_utc: 1700000250000,
        end_reason: "completed".into(),
        target_ms: 60_000,
        source_calendar: None,
        source_event: None,
        payload_hash: String::new(),
        deleted: false,
    };
    partial.payload_hash = compute_segment_payload_hash(&partial);
    repo_b.upsert_remote_segment(&acc_b, &partial).unwrap();
    let sum_before = repo_b.cross_device_summary(&acc_b).unwrap();
    assert_eq!(sum_before.complete_sessions_count, 0);
    assert_eq!(sum_before.incomplete_sessions_count, 1);
    assert_eq!(sum_before.total_cloud_active_ms, 0);

    // Device B syncs -> pulls Device A's 2 segments + task_state -> reconstructs exact 75_000ms and completed status!
    let rep_b =
        sync_focus_records(&mut repo_b, &creds_b, &http, &oauth, &api, &acc_b, now).unwrap();
    assert_eq!(rep_b.segments_pulled, 2);
    let sum_b = repo_b.cross_device_summary(&acc_b).unwrap();
    assert_eq!(sum_b.complete_sessions_count, 1);
    assert_eq!(sum_b.total_cloud_active_ms, 75_000);
    assert_eq!(sum_b.task_cloud_totals[shared_task_id], 75_000);
    assert_eq!(
        repo_b
            .find_task_including_deleted(shared_task_id)
            .unwrap()
            .status,
        "completed"
    );

    // Device B records an overlapping segment on a different device_id -> overlap warning detected!
    let dev_b = repo_b.local_device_id().unwrap();
    repo_b
        .connection
        .execute(
            "INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES('sess-b1',?1,?2,'finished','跨设备任务','',1500000,1500000,'UTC',1700000010000,1700000040000,'completed',1700000040000,30000)",
            params![shared_task_id, dev_b],
        )
        .unwrap();
    repo_b
        .connection
        .execute(
            "INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid,sync_state) VALUES('seg-b-0','sess-b1',0,1700000010000,1700000040000,30000,1,'local')",
            [],
        )
        .unwrap();
    sync_focus_records(&mut repo_b, &creds_b, &http, &oauth, &api, &acc_b, now).unwrap();
    let sum_overlap = repo_b.cross_device_summary(&acc_b).unwrap();
    assert_eq!(sum_overlap.overlap_warnings.len(), 1);

    // Lease acquire / conflict / expired takeover / renew lease_lost.
    let ctx_a = LeaseContext {
        oauth_endpoints: &oauth,
        api_endpoints: &api,
        account_id: &acc_a,
        now_ms: 1_000_000,
    };
    let lease_a = acquire_active_lease(
        &mut repo_a,
        &creds_a,
        &http,
        &ctx_a,
        "s-a",
        shared_task_id,
        false,
    )
    .unwrap();
    assert_eq!(lease_a.status, "acquired");

    // Device B blocked while A's lease is active.
    let ctx_b_active = LeaseContext {
        oauth_endpoints: &oauth,
        api_endpoints: &api,
        account_id: &acc_b,
        now_ms: 1_050_000,
    };
    let occ = acquire_active_lease(
        &mut repo_b,
        &creds_b,
        &http,
        &ctx_b_active,
        "s-b",
        shared_task_id,
        false,
    )
    .unwrap();
    assert_eq!(occ.status, "occupied");

    // After TTL (120s), Device B takes over with takeover=true; Device A's renew gets lease_lost!
    let ctx_b_expired = LeaseContext {
        oauth_endpoints: &oauth,
        api_endpoints: &api,
        account_id: &acc_b,
        now_ms: 1_200_000,
    };
    let taken = acquire_active_lease(
        &mut repo_b,
        &creds_b,
        &http,
        &ctx_b_expired,
        "s-b",
        shared_task_id,
        true,
    )
    .unwrap();
    assert_eq!(taken.status, "acquired");
    let ctx_a_late = LeaseContext {
        oauth_endpoints: &oauth,
        api_endpoints: &api,
        account_id: &acc_a,
        now_ms: 1_205_000,
    };
    let renew_err = renew_active_lease(
        &mut repo_a,
        &creds_a,
        &http,
        &ctx_a_late,
        lease_a.active_lease.as_ref().unwrap(),
    )
    .unwrap_err();
    assert_eq!(renew_err.code, "lease_lost");
    assert_eq!(ACTIVE_LEASE_EVENT_ID.len(), 32);

    drop(server);
}

#[test]
fn anomalies_multi_candidates_unknown_schema_hash_tamper_and_404_missing_calendar() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let creds = InMemoryCredentialStore::default();
    let acc = setup_account(&mut repo, &creds);
    let http = PlainHttpTransport;
    let oauth = OAuthEndpoints::default();

    let state = Arc::new(Mutex::new(MockCalendarState::default()));
    {
        let mut st = state.lock().unwrap();
        st.calendars.push(serde_json::json!({
            "id": "rec-1", "summary": "Focus Records", "description": FOCUS_RECORDS_MARKER, "accessRole": "owner", "timeZone": "UTC"
        }));
        st.calendars.push(serde_json::json!({
            "id": "rec-2", "summary": "Focus Records Copy", "description": FOCUS_RECORDS_MARKER, "accessRole": "owner", "timeZone": "UTC"
        }));
        st.events.insert(
            "ev-unknown-schema".into(),
            serde_json::json!({
                "id": "ev-unknown-schema",
                "status": "confirmed",
                "extendedProperties": {"private": {"fc_schema": "99", "fc_kind": "segment"}}
            }),
        );
        st.events.insert(
            "ev-tampered".into(),
            serde_json::json!({
                "id": "ev-tampered",
                "status": "confirmed",
                "start": {"dateTime": "2026-12-24T08:00:00Z"},
                "end": {"dateTime": "2026-12-24T08:10:00Z"},
                "extendedProperties": {"private": {
                    "fc_schema": "1", "fc_kind": "segment", "fc_task_id": "t1",
                    "fc_session_id": "s1", "fc_segment_id": "g1", "fc_device_id": "d1",
                    "fc_ordinal": "0", "fc_segment_count": "1", "fc_active_ms": "600000",
                    "fc_session_start": "1", "fc_session_end": "2", "fc_end_reason": "completed",
                    "fc_target_ms": "600000", "fc_payload_hash": "bad-hash"
                }}
            }),
        );
    }
    let (port, server) = spawn_stateful_mock_server(state.clone(), 4);
    let api = CalendarApiEndpoints {
        base_url: format!("http://127.0.0.1:{port}/calendar/v3"),
    };

    // Multi-candidates triggers anomaly and stops auto-binding.
    let cands = discover_records_calendars(&mut repo, &creds, &http, &oauth, &api, &acc).unwrap();
    assert_eq!(cands.len(), 2);
    assert!(repo.bound_records_calendar(&acc).unwrap().is_none());

    // Bind manually, then pull unknown_schema + tampered hash -> both recorded as anomalies.
    repo.bind_records_calendar(&acc, "rec-1", "Focus Records", "UTC")
        .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let rep = sync_focus_records(&mut repo, &creds, &http, &oauth, &api, &acc, now).unwrap();
    assert_eq!(rep.anomalies_recorded, 2);
    assert_eq!(rep.segments_pulled, 0);

    // Delete Focus Records calendar remotely -> 404 stops push and records missing calendar anomaly.
    state.lock().unwrap().calendar_deleted = true;
    let rep_missing =
        sync_focus_records(&mut repo, &creds, &http, &oauth, &api, &acc, now).unwrap();
    assert!(rep_missing.calendar_missing);
    let kinds: Vec<String> = repo
        .list_anomalies(&acc)
        .unwrap()
        .into_iter()
        .map(|a| a.kind)
        .collect();
    assert!(kinds.contains(&"multiple_records_calendars".to_string()));
    assert!(kinds.contains(&"unknown_schema".to_string()));
    assert!(kinds.contains(&"payload_hash_mismatch".to_string()));
    assert!(kinds.contains(&"records_calendar_missing".to_string()));

    drop(server);
}
