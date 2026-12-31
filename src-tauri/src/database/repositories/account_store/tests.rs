use super::*;
use crate::auth::{
    build_authorization_url, complete_oauth_exchange, ensure_valid_access_token,
    pkce_s256_challenge, sign_out_account, start_loopback_listener, wait_for_loopback_callback,
    CredentialStore, InMemoryCredentialStore, OAuthClientConfig, OAuthEndpoints,
    PlainHttpTransport,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;

#[test]
fn pkce_s256_and_loopback_callback_verify_state_and_code() {
    // RFC 7636 Appendix B test vector.
    assert_eq!(
        pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );

    let config = OAuthClientConfig {
        client_id: "demo-client.apps.googleusercontent.com".into(),
        client_secret: None,
    };
    let url = build_authorization_url(
        &config,
        &OAuthEndpoints::default(),
        "http://127.0.0.1:43210/callback",
        "state-123",
        "challenge-xyz",
        false,
        false,
    );
    assert!(url.contains("code_challenge_method=S256"));
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("calendar.events.owned.readonly"));

    // State mismatch is rejected.
    let (listener, redirect) = start_loopback_listener().unwrap();
    let addr = redirect
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let handle = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /callback?code=abc&state=wrong HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
    });
    assert_eq!(
        wait_for_loopback_callback(listener, "expected-state", Duration::from_secs(3))
            .unwrap_err()
            .code,
        "oauth_state_mismatch"
    );
    handle.join().unwrap();

    // Valid state returns authorization code.
    let (listener, redirect) = start_loopback_listener().unwrap();
    let addr = redirect
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let handle = std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(
            b"GET /callback?code=auth-code-99&state=good-state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .unwrap();
    });
    assert_eq!(
        wait_for_loopback_callback(listener, "good-state", Duration::from_secs(3)).unwrap(),
        "auth-code-99"
    );
    handle.join().unwrap();
}

#[test]
fn oauth_exchange_refresh_invalid_grant_and_account_isolation() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let refresh_step = Arc::new(AtomicUsize::new(0));
    let refresh_step_bg = refresh_step.clone();

    let server_thread = std::thread::spawn(move || {
        // Expect 4 requests: exchange token, userinfo, refresh ok, refresh invalid_grant.
        for _ in 0..4 {
            let (mut stream, _) = server.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if req.starts_with("GET /userinfo") {
                (
                    "200 OK",
                    r#"{"sub":"google-sub-001","email":"tester@example.com","name":"Tester"}"#,
                )
            } else if req.contains("grant_type=authorization_code") {
                (
                    "200 OK",
                    r#"{"access_token":"secret-access-v1","refresh_token":"secret-refresh-v1","expires_in":3600,"scope":"openid email https://www.googleapis.com/auth/calendar.events.owned.readonly"}"#,
                )
            } else if req.contains("grant_type=refresh_token") {
                let step = refresh_step_bg.fetch_add(1, Ordering::SeqCst);
                if step == 0 {
                    (
                        "200 OK",
                        r#"{"access_token":"secret-access-v2","expires_in":3600}"#,
                    )
                } else {
                    (
                        "400 Bad Request",
                        r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
                    )
                }
            } else {
                ("404 Not Found", r#"{"error":"not_found"}"#)
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("focus.sqlite3");
    let mut repo = TaskRepository::open(&db_path).unwrap();
    let config = repo
        .save_oauth_client_config(OAuthClientConfig {
            client_id: "demo-client".into(),
            client_secret: None,
        })
        .unwrap();
    let creds = InMemoryCredentialStore::default();
    let http = PlainHttpTransport;
    let endpoints = OAuthEndpoints {
        auth_url: format!("http://127.0.0.1:{port}/auth"),
        token_url: format!("http://127.0.0.1:{port}/token"),
        userinfo_url: format!("http://127.0.0.1:{port}/userinfo"),
    };

    // Create an offline local task first.
    let local_task = repo
        .create(TaskInput {
            title: "纯本地任务".into(),
            target_ms: 1_500_000,
            description: String::new(),
            expected_outcome: "".into(),
            time_zone: "UTC".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();

    let account = complete_oauth_exchange(
        &mut repo,
        &creds,
        &http,
        &config,
        &endpoints,
        crate::auth::OAuthExchangeInput {
            code: "code-1",
            redirect_uri: "http://127.0.0.1:1234/callback",
            code_verifier: "verifier-1",
        },
    )
    .unwrap();
    assert_eq!(account.status, "connected");
    assert_eq!(account.google_sub, "google-sub-001");

    // Seed an account-scoped task and an outbox entry to verify retention on reauth/sign-out.
    repo.connection
        .execute(
            "INSERT INTO tasks(task_id,title,target_ms,time_zone,source_kind,account_id,managed) VALUES('remote-task-1','Google 计划',1500000,'UTC','google_calendar',?1,1)",
            [&account.account_id],
        )
        .unwrap();
    repo.connection
        .execute(
            "INSERT INTO outbox(operation_id,account_id,entity_key,operation_kind,payload,state,created_at) VALUES('op-keep',?1,'task:remote-task-1','patch','{}','pending','2026-12-24T00:00:00Z')",
            [&account.account_id],
        )
        .unwrap();

    // Verify tokens are NEVER stored in SQLite.
    let raw_db = std::fs::read(&db_path).unwrap();
    let raw_lossy = String::from_utf8_lossy(&raw_db);
    assert!(!raw_lossy.contains("secret-access-v1"));
    assert!(!raw_lossy.contains("secret-refresh-v1"));

    // Valid token returned without refresh; expired token triggers refresh.
    let now = chrono::Utc::now().timestamp_millis();
    assert_eq!(
        ensure_valid_access_token(
            &mut repo,
            &creds,
            &http,
            &endpoints,
            &account.account_id,
            now
        )
        .unwrap(),
        "secret-access-v1"
    );
    let refreshed = ensure_valid_access_token(
        &mut repo,
        &creds,
        &http,
        &endpoints,
        &account.account_id,
        now + 7_200_000,
    )
    .unwrap();
    assert_eq!(refreshed, "secret-access-v2");

    // Second refresh returns invalid_grant -> reauth_required, credentials cleared, local data + outbox preserved.
    let err = ensure_valid_access_token(
        &mut repo,
        &creds,
        &http,
        &endpoints,
        &account.account_id,
        now + 20_000_000,
    )
    .unwrap_err();
    assert_eq!(err.code, "reauth_required");
    assert_eq!(
        repo.account_by_id(&account.account_id).unwrap().status,
        "reauth_required"
    );
    assert!(creds.load(&account.credential_ref).unwrap().is_none());
    let outbox_count: i64 = repo
        .connection
        .query_row("SELECT count(*) FROM outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(outbox_count, 1);

    // Sign out isolates account tasks while preserving local offline tasks.
    let signed_out = sign_out_account(&mut repo, &creds, &account.account_id).unwrap();
    assert_eq!(signed_out.status, "signed_out");
    let visible = repo.list().unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].task_id, local_task.task_id);

    server_thread.join().unwrap();
}

#[test]
fn upgrade_from_v3_creates_backup_and_preserves_local_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("focus.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../../migrations/001_initial.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../../migrations/002_timer.sql"))
        .unwrap();
    conn.execute_batch(include_str!("../../migrations/003_notes.sql"))
        .unwrap();
    conn.execute(
        "INSERT INTO tasks(task_id,title,target_ms,time_zone) VALUES('t3','v3 local',1500000,'UTC')",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO schema_migrations VALUES(1,0),(2,0),(3,0)", [])
        .unwrap();
    conn.pragma_update(None, "user_version", 3).unwrap();
    drop(conn);

    let repo = TaskRepository::open(&path).unwrap();
    assert_eq!(
        repo.connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    let backup = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("focus-before-v4-")
        });
    assert!(backup.is_some());
    let tasks = repo.list().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].source_kind, "local");
    assert!(tasks[0].account_id.is_none());
}
