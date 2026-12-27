use super::*;

fn input(title: &str) -> TaskInput {
    TaskInput {
        title: title.to_owned(),
        target_ms: 1_500_000,
        expected_outcome: "完成一道题".into(),
        time_zone: "Asia/Shanghai".into(),
        planned_start_utc: None,
        planned_end_utc: None,
        all_day_start_date: None,
        all_day_end_date: None,
    }
}

#[test]
fn task_lifecycle_survives_reopening_database() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("focus.sqlite3");
    let mut repository = TaskRepository::open(&path).unwrap();
    let task = repository.create(input("  学习 Rust  ")).unwrap();
    assert_eq!(task.title, "学习 Rust");
    assert!(Uuid::parse_str(&task.task_id).is_ok());
    let mut changes = input("编辑后的任务");
    changes.target_ms = 3_000_000;
    let task = repository
        .update(&task.task_id, task.local_revision, changes)
        .unwrap();
    let task = repository
        .set_completed(&task.task_id, task.local_revision, true)
        .unwrap();
    drop(repository);
    let mut repository = TaskRepository::open(&path).unwrap();
    let tasks = repository.list().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, "completed");
    assert_eq!(tasks[0].target_ms, 3_000_000);
    let task = repository
        .set_completed(&task.task_id, task.local_revision, false)
        .unwrap();
    drop(repository);
    assert_eq!(
        TaskRepository::open(&path).unwrap().list().unwrap()[0].status,
        "open"
    );
    let mut repository = TaskRepository::open(&path).unwrap();
    assert_eq!(
        repository
            .update(&task.task_id, 1, input("stale"))
            .unwrap_err()
            .code,
        "conflict"
    );
    assert_eq!(repository.list().unwrap()[0].title, "编辑后的任务");
}

#[test]
fn invalid_input_does_not_write_any_task() {
    let directory = tempfile::tempdir().unwrap();
    let mut repository = TaskRepository::open(&directory.path().join("db")).unwrap();
    for duration in [0, -1, 86_400_001] {
        let mut draft = input("invalid");
        draft.target_ms = duration;
        assert_eq!(repository.create(draft).unwrap_err().code, "validation");
    }
    assert!(repository.create(input("   ")).is_err());
    let mut draft = input("timezone");
    draft.time_zone = "Not/AZone".into();
    assert!(repository.create(draft).is_err());
    assert!(repository.list().unwrap().is_empty());
}

#[test]
fn schedule_validation_normalizes_utc_and_rejects_ambiguous_dates() {
    let mut draft = input("schedule");
    draft.planned_start_utc = Some("2026-11-23T14:00:00+08:00".into());
    assert!(draft.validate().is_err());
    let mut draft = input("schedule");
    draft.planned_start_utc = Some("2026-11-23T14:00:00+08:00".into());
    draft.planned_end_utc = Some("2026-11-23T15:00:00+08:00".into());
    let mut draft = draft.validate().unwrap();
    assert_eq!(
        draft.planned_start_utc.as_deref(),
        Some("2026-11-23T06:00:00.000Z")
    );
    draft.all_day_start_date = Some("2026-11-23".into());
    draft.all_day_end_date = Some("2026-11-24".into());
    assert!(draft.validate().is_err());
    let mut draft = input("all day");
    draft.all_day_start_date = Some("2026-11-23".into());
    draft.all_day_end_date = Some("2026-11-23".into());
    assert!(draft.validate().is_err());
}

#[test]
fn editing_and_soft_deletion_preserve_session_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let mut repository = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = repository.create(input("original")).unwrap();
    repository.connection.execute("INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,time_zone_snapshot,started_at,last_checkpoint_at) VALUES('session',?1,'device','focusing',?2,?3,?4,?5,0,0)",
        params![task.task_id,task.title,task.expected_outcome,task.target_ms,task.time_zone]).unwrap();
    let task = repository
        .update(&task.task_id, task.local_revision, input("changed"))
        .unwrap();
    repository
        .delete(&task.task_id, task.local_revision)
        .unwrap();
    assert!(repository.list().unwrap().is_empty());
    let snapshot: (String, i64) = repository
        .connection
        .query_row(
            "SELECT title_snapshot,target_ms_snapshot FROM focus_sessions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(snapshot, ("original".into(), 1_500_000));
    assert_eq!(
        repository
            .set_completed(&task.task_id, task.local_revision, true)
            .unwrap_err()
            .code,
        "not_found"
    );
    assert!(repository
        .connection
        .execute("DELETE FROM tasks WHERE task_id=?1", [&task.task_id])
        .is_err());
}

#[test]
fn failed_migration_rolls_back_schema_and_preserves_original_data() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("CREATE TABLE original(value TEXT); INSERT INTO original VALUES('keep');")
        .unwrap();
    assert!(TaskRepository::migrate(
        &mut connection,
        "CREATE TABLE temporary_table(value TEXT); INVALID SQL;"
    )
    .is_err());
    assert_eq!(
        connection
            .query_row("SELECT value FROM original", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "keep"
    );
    assert!(connection.prepare("SELECT * FROM temporary_table").is_err());
    assert_eq!(
        connection
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn existing_database_is_backed_up_before_failed_migration() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("focus.sqlite3");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE tasks(original TEXT); INSERT INTO tasks VALUES('keep');")
        .unwrap();
    drop(connection);
    assert!(TaskRepository::open(&path).is_err());
    let backup = std::fs::read_dir(directory.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("focus-before-v1-")
        })
        .unwrap();
    for candidate in [&path, &backup] {
        assert_eq!(
            Connection::open(candidate)
                .unwrap()
                .query_row("SELECT original FROM tasks", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "keep"
        );
    }
}

#[test]
fn write_and_query_failures_are_not_reported_as_success() {
    let directory = tempfile::tempdir().unwrap();
    let mut repository = TaskRepository::open(&directory.path().join("db")).unwrap();
    let task = repository.create(input("keep")).unwrap();
    repository
        .connection
        .pragma_update(None, "query_only", true)
        .unwrap();
    assert_eq!(
        repository
            .update(&task.task_id, task.local_revision, input("lost"))
            .unwrap_err()
            .code,
        "database"
    );
    assert_eq!(repository.list().unwrap()[0].title, "keep");
    repository
        .connection
        .pragma_update(None, "query_only", false)
        .unwrap();
    repository
        .connection
        .execute("DROP TABLE event_links", [])
        .unwrap();
    repository
        .connection
        .execute("DROP TABLE execution_notes", [])
        .unwrap();
    repository
        .connection
        .execute("DROP TABLE focus_segments", [])
        .unwrap();
    repository
        .connection
        .execute("DROP TABLE focus_sessions", [])
        .unwrap();
    repository
        .connection
        .execute("DROP TABLE tasks", [])
        .unwrap();
    assert!(repository.list().is_err());
}

#[test]
fn newer_schema_is_refused_without_downgrading() {
    let future_version = CURRENT_SCHEMA_VERSION + 1;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("db");
    let connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "user_version", future_version)
        .unwrap();
    drop(connection);
    assert!(matches!(
        TaskRepository::open(&path),
        Err(AppError {
            code: "schema_version",
            ..
        })
    ));
    assert_eq!(
        Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        future_version
    );
}
