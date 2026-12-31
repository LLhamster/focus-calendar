use super::*;

fn seed(repo: &mut TaskRepository, id: &str, start: i64, end: i64, active: i64, cancelled: bool) {
    repo.connection.execute("INSERT OR IGNORE INTO tasks(task_id,title,target_ms,time_zone) VALUES('task','Task',1500000,'UTC')",[]).unwrap();
    repo.connection.execute("INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES(?1,'task','device',?2,'Original','result',1500000,'UTC',?3,?4,?5,?4,?6)",params![id,if cancelled{"cancelled"}else{"finished"},start,end,if cancelled{"cancelled"}else{"completed"},active]).unwrap();
    repo.connection.execute("INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid) VALUES(?1,?1,0,?2,?3,?4,?5)",params![id,start,end,active,!cancelled]).unwrap();
}

#[test]
fn cross_midnight_reports_conserve_time_and_exclude_cancelled() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let (start, _) = day_range("2026-12-02", "UTC").unwrap();
    seed(
        &mut repo,
        "cross",
        start - 60000,
        start + 60000,
        120000,
        false,
    );
    seed(&mut repo, "cancelled", start, start + 30000, 30000, true);
    let before = repo.day_report("2026-12-01", "UTC").unwrap();
    let after = repo.day_report("2026-12-02", "UTC").unwrap();
    assert_eq!(before.total_active_ms, 60000);
    assert_eq!(after.total_active_ms, 60000);
    assert_eq!(after.cumulative_task_totals["task"], 120000);
    assert!(after
        .sessions
        .iter()
        .any(|s| s.state == "cancelled" && s.day_active_ms == 0));
    assert_eq!(
        repo.day_report("2026-12-02", "Asia/Shanghai")
            .unwrap()
            .total_active_ms,
        120000
    );
}

#[test]
fn settings_survive_reopen_and_invalid_settings_do_not_overwrite() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let mut settings = repo.desktop_settings().unwrap();
    settings.time_zone = "America/New_York".into();
    settings.notifications_enabled = false;
    repo.save_desktop_settings(settings).unwrap();
    let mut bad = repo.desktop_settings().unwrap();
    bad.focus_ms = 0;
    assert!(repo.save_desktop_settings(bad).is_err());
    drop(repo);
    let repo = TaskRepository::open(&path).unwrap();
    let settings = repo.desktop_settings().unwrap();
    assert_eq!(settings.time_zone, "America/New_York");
    assert!(!settings.notifications_enabled);
    assert_eq!(settings.focus_ms, 1500000);
}

#[test]
fn notification_claim_is_durable_and_disabled_completion_is_not_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = repo
        .create(TaskInput {
            title: "Notify".into(),
            target_ms: 1000,
            description: String::new(),
            expected_outcome: "".into(),
            time_zone: "UTC".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();
    let mut engine = repo.timer.clone();
    engine
        .apply(
            &crate::timer::TimerAction::Start {
                task_id: task.task_id.clone(),
                focus_ms: 1000,
                short_break_ms: 1000,
                long_break_ms: 1000,
            },
            Some(task.clone()),
            0,
            0,
        )
        .unwrap();
    engine.tick(1000, 1000);
    repo.timer = engine;
    assert_eq!(
        repo.claim_completion_notification().unwrap().as_deref(),
        Some("Notify")
    );
    assert!(repo.claim_completion_notification().unwrap().is_none());
    let mut settings = repo.desktop_settings().unwrap();
    settings.notifications_enabled = false;
    repo.save_desktop_settings(settings).unwrap();
    repo.timer.snapshot.session.as_mut().unwrap().id = "disabled-session".into();
    assert!(repo.claim_completion_notification().unwrap().is_none());
    let mut settings = repo.desktop_settings().unwrap();
    settings.notifications_enabled = true;
    repo.save_desktop_settings(settings).unwrap();
    assert!(repo.claim_completion_notification().unwrap().is_none());
    assert_eq!(
        repo.connection
            .query_row(
                "SELECT count(*) FROM settings WHERE key LIKE 'completion_notification:%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}

#[test]
fn task_and_session_timeline_tracks_full_lifecycle_and_pause_reasons() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let mut repo = TaskRepository::open(&path).unwrap();
    let task = repo
        .create(TaskInput {
            title: "复盘闭环任务".into(),
            target_ms: 1_500_000,
            description: String::new(),
            expected_outcome: "完成设计并验证".into(),
            time_zone: "Asia/Shanghai".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();
    let task = repo
        .update(
            &task.task_id,
            task.local_revision,
            TaskInput {
                title: "复盘闭环任务（更新）".into(),
                target_ms: 1_800_000,
                description: String::new(),
                expected_outcome: "完成设计、代码与复盘".into(),
                time_zone: "Asia/Shanghai".into(),
                planned_start_utc: None,
                planned_end_utc: None,
                all_day_start_date: None,
                all_day_end_date: None,
            },
        )
        .unwrap();
    let started = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            0,
            crate::timer::TimerAction::Start {
                task_id: task.task_id.clone(),
                focus_ms: 60_000,
                short_break_ms: 10_000,
                long_break_ms: 20_000,
            },
        )
        .unwrap();
    let session_id = started.session.as_ref().unwrap().id.clone();
    let paused = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            started.revision,
            crate::timer::TimerAction::Pause {
                reason_code: Some("external_interruption".into()),
                reason_text: Some("临时电话沟通".into()),
            },
        )
        .unwrap();
    let resumed = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            paused.revision,
            crate::timer::TimerAction::Resume,
        )
        .unwrap();
    let finished = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            resumed.revision,
            crate::timer::TimerAction::Finish,
        )
        .unwrap();
    let resting = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            finished.revision,
            crate::timer::TimerAction::StartBreak,
        )
        .unwrap();
    repo.timer_command(
        &Uuid::new_v4().to_string(),
        resting.revision,
        crate::timer::TimerAction::SkipBreak,
    )
    .unwrap();

    let note_op = Uuid::new_v4().to_string();
    let note_v1 = repo
        .save_note(
            &note_op,
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "outcome".into(),
                content: "第一版产出".into(),
                rating: Some(4),
                supersedes_id: None,
            },
        )
        .unwrap();
    assert_eq!(note_v1.version, 1);
    assert!(note_v1.is_active);
    let replay = repo
        .save_note(
            &note_op,
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "outcome".into(),
                content: "第一版产出".into(),
                rating: Some(4),
                supersedes_id: None,
            },
        )
        .unwrap();
    assert_eq!(replay.note_id, note_v1.note_id);
    assert_eq!(
        repo.save_note(
            &note_op,
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "outcome".into(),
                content: "篡改内容".into(),
                rating: Some(4),
                supersedes_id: None,
            },
        )
        .unwrap_err()
        .code,
        "operation_conflict"
    );

    let note_v2 = repo
        .save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "outcome".into(),
                content: "修订后的产出".into(),
                rating: Some(5),
                supersedes_id: Some(note_v1.note_id.clone()),
            },
        )
        .unwrap();
    assert_eq!(note_v2.version, 2);
    assert_eq!(
        repo.save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "outcome".into(),
                content: "陈旧分支".into(),
                rating: None,
                supersedes_id: Some(note_v1.note_id.clone()),
            },
        )
        .unwrap_err()
        .code,
        "conflict"
    );

    let task = repo
        .set_completed(&task.task_id, task.local_revision, true)
        .unwrap();
    repo.set_completed(&task.task_id, task.local_revision, false)
        .unwrap();
    drop(repo);

    let repo = TaskRepository::open(&path).unwrap();
    let notes = repo.list_notes(None, Some(&session_id)).unwrap();
    assert_eq!(notes.len(), 2);
    assert!(!notes[0].is_active);
    assert!(notes[1].is_active);
    assert_eq!(notes[1].content, "修订后的产出");

    let timeline = repo.task_timeline(&task.task_id).unwrap();
    let types: Vec<&str> = timeline.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(
        types,
        vec![
            "task_created",
            "plan_changed",
            "session_started",
            "focus_paused",
            "focus_resumed",
            "session_ended",
            "break_started",
            "break_skipped",
            "note_added",
            "note_revised",
            "task_completed",
            "task_reopened",
        ]
    );
    let pause_event = timeline
        .iter()
        .find(|e| e.event_type == "focus_paused")
        .unwrap();
    assert_eq!(
        pause_event.payload["pause_reason"]["code"],
        "external_interruption"
    );
    assert_eq!(pause_event.payload["pause_reason"]["text"], "临时电话沟通");
    let break_started = timeline
        .iter()
        .find(|e| e.event_type == "break_started")
        .unwrap();
    let break_skipped = timeline
        .iter()
        .find(|e| e.event_type == "break_skipped")
        .unwrap();
    assert_eq!(
        break_started.payload["break_id"],
        break_skipped.payload["break_id"]
    );
    assert_eq!(break_started.payload["source_session_id"], session_id);
}

#[test]
fn cancelled_session_marks_excluded_and_note_deletion_clears_versions_and_redacts_events() {
    let directory = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = repo
        .create(TaskInput {
            title: "取消与隐私清理".into(),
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
    let started = repo
        .timer_command(
            &Uuid::new_v4().to_string(),
            0,
            crate::timer::TimerAction::Start {
                task_id: task.task_id.clone(),
                focus_ms: 60_000,
                short_break_ms: 10_000,
                long_break_ms: 20_000,
            },
        )
        .unwrap();
    let session_id = started.session.as_ref().unwrap().id.clone();
    repo.timer_command(
        &Uuid::new_v4().to_string(),
        started.revision,
        crate::timer::TimerAction::Cancel,
    )
    .unwrap();
    let v1 = repo
        .save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "reflection".into(),
                content: "敏感隐私内容 v1".into(),
                rating: None,
                supersedes_id: None,
            },
        )
        .unwrap();
    let v2 = repo
        .save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(session_id.clone()),
                category: "reflection".into(),
                content: "敏感隐私内容 v2".into(),
                rating: None,
                supersedes_id: Some(v1.note_id.clone()),
            },
        )
        .unwrap();
    repo.delete_note(&v2.note_id).unwrap();
    assert!(repo.list_notes(None, Some(&session_id)).unwrap().is_empty());
    let events = repo.session_events(&session_id).unwrap();
    let cancel_event = events
        .iter()
        .find(|e| e.event_type == "session_cancelled")
        .unwrap();
    assert_eq!(cancel_event.payload["excluded_from_focus_totals"], true);
    for note_event in events
        .iter()
        .filter(|e| matches!(e.event_type.as_str(), "note_added" | "note_revised"))
    {
        assert_eq!(note_event.payload, serde_json::json!({ "redacted": true }));
    }
}

#[test]
fn upgrade_from_v2_creates_backup_and_adds_execution_notes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../../migrations/001_initial.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!("../../migrations/002_timer.sql"))
        .unwrap();
    connection
        .execute(
            "INSERT INTO tasks(task_id,title,target_ms,time_zone) VALUES('t2','v2 task',1500000,'UTC')",
            [],
        )
        .unwrap();
    connection
        .execute("INSERT INTO schema_migrations VALUES(1,0),(2,0)", [])
        .unwrap();
    connection.pragma_update(None, "user_version", 2).unwrap();
    drop(connection);

    let mut repo = TaskRepository::open(&path).unwrap();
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
                .starts_with("focus-before-v3-")
        });
    assert!(backup.is_some());
    let note = repo
        .save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: "t2".into(),
                session_id: None,
                category: "rating".into(),
                content: "".into(),
                rating: Some(5),
                supersedes_id: None,
            },
        )
        .unwrap();
    assert_eq!(note.content, "主观专注评分 5/5");
}
