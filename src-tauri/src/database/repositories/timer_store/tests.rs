use super::*;

fn create_task(repository: &mut TaskRepository) -> Task {
    repository
        .create(TaskInput {
            title: "timer test".into(),
            target_ms: 120000,
            description: String::new(),
            expected_outcome: "result".into(),
            time_zone: "UTC".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap()
}

fn start(task: &Task) -> TimerAction {
    TimerAction::Start {
        task_id: task.task_id.clone(),
        focus_ms: 10000,
        short_break_ms: 5000,
        long_break_ms: 15000,
    }
}

#[test]
fn commands_are_durable_idempotent_and_lock_other_processes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = create_task(&mut repo);
    assert!(matches!(
        TaskRepository::open(&path),
        Err(AppError {
            code: "already_running",
            ..
        })
    ));
    let operation = Uuid::new_v4().to_string();
    let first = repo.timer_command(&operation, 0, start(&task)).unwrap();
    let replay = repo.timer_command(&operation, 0, start(&task)).unwrap();
    assert_eq!(
        first.session.as_ref().unwrap().id,
        replay.session.as_ref().unwrap().id
    );
    assert_eq!(
        repo.timer_command(
            &operation,
            first.revision,
            TimerAction::Pause {
                reason_code: None,
                reason_text: None,
            }
        )
        .unwrap_err()
        .code,
        "operation_conflict"
    );
    let (sessions, events): (i64, i64) = repo
        .connection
        .query_row(
            "SELECT (SELECT count(*) FROM focus_sessions),(SELECT count(*) FROM execution_events WHERE session_id IS NOT NULL)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((sessions, events), (1, 1));
    let targets: (i64, i64) = repo
        .connection
        .query_row(
            "SELECT target_ms_snapshot,focus_target_ms FROM focus_sessions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(targets, (120000, 10000));
    drop(repo);
    let mut repo = TaskRepository::open(&path).unwrap();
    assert_eq!(repo.timer_snapshot().unwrap().state, "recovery_required");
    let snapshot = repo.timer_snapshot().unwrap();
    repo.timer_command(
        &Uuid::new_v4().to_string(),
        snapshot.revision,
        TimerAction::Cancel,
    )
    .unwrap();
    assert_eq!(
        repo.connection
            .query_row(
                "SELECT count(*) FROM focus_segments WHERE valid=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(repo.list().unwrap()[0].status, "open");
}

#[test]
fn failed_atomic_start_leaves_no_session_event_or_operation() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = create_task(&mut repo);
    repo.connection.execute_batch("CREATE TRIGGER fail_event BEFORE INSERT ON execution_events BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let operation = Uuid::new_v4().to_string();
    assert!(repo.timer_command(&operation, 0, start(&task)).is_err());
    assert_eq!(repo.timer_snapshot().unwrap().state, "idle");
    for table in ["focus_sessions", "focus_segments", "timer_operations"] {
        let count: i64 = repo
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    let session_events: i64 = repo
        .connection
        .query_row(
            "SELECT count(*) FROM execution_events WHERE session_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(session_events, 0);
}

#[test]
fn stale_revision_and_second_start_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = create_task(&mut repo);
    let snapshot = repo
        .timer_command(&Uuid::new_v4().to_string(), 0, start(&task))
        .unwrap();
    assert_eq!(
        repo.timer_command(
            &Uuid::new_v4().to_string(),
            0,
            TimerAction::Pause {
                reason_code: None,
                reason_text: None,
            }
        )
        .unwrap_err()
        .code,
        "conflict"
    );
    assert_eq!(
        repo.timer_command(&Uuid::new_v4().to_string(), snapshot.revision, start(&task))
            .unwrap_err()
            .code,
        "invalid_transition"
    );
    let paused = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            snapshot.revision,
            TimerAction::Pause {
                reason_code: None,
                reason_text: None,
            },
        )
        .unwrap();
    let saved = paused.session.as_ref().unwrap().active_ms;
    drop(repo);
    let repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    assert_eq!(repo.timer_snapshot().unwrap().state, "paused");
    assert_eq!(
        repo.timer_snapshot().unwrap().session.unwrap().active_ms,
        saved
    );
}

#[test]
fn upgrade_from_v1_keeps_tasks_and_creates_readable_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../../migrations/001_initial.sql"))
        .unwrap();
    connection.execute("INSERT INTO tasks(task_id,title,target_ms,time_zone) VALUES('existing','keep',1500000,'UTC')",[]).unwrap();
    connection
        .execute("INSERT INTO schema_migrations VALUES(1,0)", [])
        .unwrap();
    connection.pragma_update(None, "user_version", 1).unwrap();
    drop(connection);
    let repo = TaskRepository::open(&path).unwrap();
    assert_eq!(repo.list().unwrap()[0].title, "keep");
    assert_eq!(
        repo.connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    let backup = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("focus-before-v2-")
        })
        .unwrap();
    let connection = Connection::open(backup).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT title FROM tasks", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "keep"
    );
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn exit_saves_paused_state_and_confirmation_or_cancel_is_durable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = create_task(&mut repo);
    repo.timer_command(&Uuid::new_v4().to_string(), 0, start(&task))
        .unwrap();
    assert!(repo.request_exit().unwrap());
    let snapshot = repo.timer_snapshot().unwrap();
    assert_eq!(snapshot.state, "paused");
    assert!(snapshot.exit_requested);
    let revision = snapshot.revision;
    assert!(repo.request_exit().unwrap());
    assert_eq!(repo.timer_snapshot().unwrap().revision, revision);
    repo.timer_command(
        &Uuid::new_v4().to_string(),
        revision,
        TimerAction::CancelExit,
    )
    .unwrap();
    assert!(!repo.timer_snapshot().unwrap().exit_requested);
    assert!(repo.request_exit().unwrap());
    let revision = repo.timer_snapshot().unwrap().revision;
    repo.timer_command(
        &Uuid::new_v4().to_string(),
        revision,
        TimerAction::Exit { finish: false },
    )
    .unwrap();
    drop(repo);
    let repo = TaskRepository::open(&path).unwrap();
    assert_eq!(repo.timer_snapshot().unwrap().state, "paused");
    assert!(!repo.timer_snapshot().unwrap().exit_requested);
}

#[test]
fn suspend_resume_preserves_boundary_and_never_restarts_focus() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = create_task(&mut repo);
    repo.timer_command(&Uuid::new_v4().to_string(), 0, start(&task))
        .unwrap();
    repo.suspend_timer().unwrap();
    let paused = repo.timer_snapshot().unwrap();
    repo.resume_system().unwrap();
    let resumed = repo.timer_snapshot().unwrap();
    assert_eq!(resumed.state, "recovery_required");
    assert_eq!(
        resumed.session.as_ref().unwrap().active_ms,
        paused.session.as_ref().unwrap().active_ms
    );
    assert_eq!(resumed.recovery.as_ref().unwrap().max_credit_ms, 0);
    let revision = resumed.revision;
    repo.resume_system().unwrap();
    assert_eq!(repo.timer_snapshot().unwrap().revision, revision);
}

#[test]
fn sqlite_full_rolls_back_start_without_false_success() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let mut task = create_task(&mut repo);
    let mut input = TaskInput {
        title: task.title.clone(),
        target_ms: task.target_ms,
        description: String::new(),
        expected_outcome: "x".repeat(4000),
        time_zone: "UTC".into(),
        planned_start_utc: None,
        planned_end_utc: None,
        all_day_start_date: None,
        all_day_end_date: None,
    };
    input.title = "full".into();
    task = repo
        .update(&task.task_id, task.local_revision, input)
        .unwrap();
    let pages: i64 = repo
        .connection
        .pragma_query_value(None, "page_count", |r| r.get(0))
        .unwrap();
    repo.connection
        .pragma_update(None, "max_page_count", pages)
        .unwrap();
    let result = repo.timer_command(&Uuid::new_v4().to_string(), 0, start(&task));
    assert!(matches!(
        result,
        Err(AppError {
            code: "database",
            ..
        })
    ));
    assert_eq!(repo.timer_snapshot().unwrap().state, "idle");
    assert_eq!(
        repo.connection
            .query_row("SELECT count(*) FROM focus_sessions", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn recovery_credit_rolls_back_on_failure_and_retry_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = create_task(&mut repo);
    repo.timer_command(&Uuid::new_v4().to_string(), 0, start(&task))
        .unwrap();
    let mut next = repo.timer.clone();
    next.recover_at("restart", next.last_utc + 10000);
    repo.persist_timer(
        &next,
        Some("recovery_required"),
        &Uuid::new_v4().to_string(),
        None,
        None,
    )
    .unwrap();
    repo.timer = next;
    let before = repo.timer_snapshot().unwrap();
    repo.connection.execute_batch("CREATE TRIGGER fail_correction BEFORE INSERT ON execution_events WHEN NEW.event_type='duration_corrected' BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    let id = Uuid::new_v4().to_string();
    assert!(repo
        .timer_command(
            &id,
            before.revision,
            TimerAction::ResolveRecovery {
                add_ms: 1000,
                continue_focus: false
            }
        )
        .is_err());
    assert_eq!(
        repo.timer_snapshot().unwrap().session.unwrap().active_ms,
        before.session.as_ref().unwrap().active_ms
    );
    repo.connection
        .execute_batch("DROP TRIGGER fail_correction")
        .unwrap();
    let fixed = repo
        .timer_command(
            &id,
            before.revision,
            TimerAction::ResolveRecovery {
                add_ms: 1000,
                continue_focus: false,
            },
        )
        .unwrap();
    let replay = repo
        .timer_command(
            &id,
            before.revision,
            TimerAction::ResolveRecovery {
                add_ms: 1000,
                continue_focus: false,
            },
        )
        .unwrap();
    assert_eq!(
        fixed.session.as_ref().unwrap().active_ms,
        replay.session.as_ref().unwrap().active_ms
    );
    assert_eq!(
        repo.connection
            .query_row(
                "SELECT count(*) FROM execution_events WHERE event_type='duration_corrected'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    drop(repo);
    let repo = TaskRepository::open(&path).unwrap();
    assert!(repo.timer_snapshot().unwrap().recovery.unwrap().resolved);
}

#[test]
fn legacy_pending_recovery_can_be_resolved_without_credit() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = create_task(&mut repo);
    repo.timer_command(&Uuid::new_v4().to_string(), 0, start(&task))
        .unwrap();
    repo.suspend_timer().unwrap();
    let mut legacy = serde_json::to_value(repo.timer_snapshot().unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("recovery");
    legacy.as_object_mut().unwrap().remove("exit_requested");
    repo.connection
        .execute(
            "UPDATE settings SET value=?1 WHERE key='timer_snapshot'",
            [legacy.to_string()],
        )
        .unwrap();
    drop(repo);
    let mut repo = TaskRepository::open(&path).unwrap();
    let state = repo.timer_snapshot().unwrap();
    assert_eq!(state.recovery.as_ref().unwrap().reason, "legacy_recovery");
    assert_eq!(state.recovery.as_ref().unwrap().max_credit_ms, 0);
    let fixed = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            state.revision,
            TimerAction::ResolveRecovery {
                add_ms: 0,
                continue_focus: false,
            },
        )
        .unwrap();
    assert_eq!(fixed.state, "paused");
}
