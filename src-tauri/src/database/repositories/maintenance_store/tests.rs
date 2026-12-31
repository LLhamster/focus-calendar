use super::*;
use std::path::Path;

#[test]
fn backup_verify_restore_preserves_safety_copy_and_rejects_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("focus.sqlite3");
    let backup_dir = dir.path().join("backups");
    std::fs::create_dir_all(&backup_dir).unwrap();

    let mut repo = TaskRepository::open(&db_path).unwrap();
    let original_task = repo
        .create(TaskInput {
            title: "备份前任务".into(),
            target_ms: 1_500_000,
            description: String::new(),
            expected_outcome: "原始成果".into(),
            time_zone: "Asia/Shanghai".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();

    let backup = repo.backup_database(&backup_dir.to_string_lossy()).unwrap();
    assert!(backup.integrity_ok);
    assert_eq!(backup.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(backup.sha256.len(), 64);

    let verified = TaskRepository::verify_backup_file(&backup.file_path).unwrap();
    assert_eq!(verified.tasks_count, 1);

    // Mutate current database after backup.
    repo.create(TaskInput {
        title: "备份后新增任务".into(),
        target_ms: 600_000,
        description: String::new(),
        expected_outcome: "".into(),
        time_zone: "Asia/Shanghai".into(),
        planned_start_utc: None,
        planned_end_utc: None,
        all_day_start_date: None,
        all_day_end_date: None,
    })
    .unwrap();
    assert_eq!(repo.list().unwrap().len(), 2);

    // Reject corrupt backup without touching live database.
    let corrupt_path = backup_dir.join("corrupt.sqlite3");
    std::fs::write(&corrupt_path, b"not-a-valid-sqlite-database").unwrap();
    assert_eq!(
        repo.restore_database(&corrupt_path.to_string_lossy())
            .unwrap_err()
            .code,
        "backup_invalid"
    );
    assert_eq!(repo.list().unwrap().len(), 2);

    // Restore valid backup: live DB returns to 1 task and safety backup preserves the 2-task state.
    let restored = repo.restore_database(&backup.file_path).unwrap();
    assert!(Path::new(&restored.safety_backup_path).exists());
    let live_tasks = repo.list().unwrap();
    assert_eq!(live_tasks.len(), 1);
    assert_eq!(live_tasks[0].task_id, original_task.task_id);
    let safety_verified = TaskRepository::verify_backup_file(&restored.safety_backup_path).unwrap();
    assert_eq!(safety_verified.tasks_count, 2);
}

#[test]
fn scale_health_check_handles_hundreds_of_tasks_and_thousands_of_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("scale.sqlite3")).unwrap();
    {
        let tx = repo.connection.transaction().unwrap();
        for i in 0..200 {
            tx.execute(
                "INSERT INTO tasks(task_id,title,target_ms,time_zone) VALUES(?1,?2,1500000,'UTC')",
                params![format!("t-{i}"), format!("规模任务 {i}")],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES(?1,?2,'dev','finished',?3,'',1500000,1500000,'UTC',1700000000000,1700000600000,'completed',1700000600000,600000)",
                params![format!("s-{i}"), format!("t-{i}"), format!("规模任务 {i}")],
            )
            .unwrap();
            for j in 0..5 {
                tx.execute(
                    "INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid) VALUES(?1,?2,?3,1700000000000,1700000120000,120000,1)",
                    params![format!("g-{i}-{j}"), format!("s-{i}"), j],
                )
                .unwrap();
            }
            for k in 0..10 {
                tx.execute(
                    "INSERT INTO execution_events(event_id,operation_id,event_index,event_type,task_id,session_id,device_id,occurred_at,recorded_at,display_time_zone,origin,actor,payload) VALUES(?1,?2,0,'session_started',?3,?4,'dev','2026-12-25T00:00:00Z','2026-12-25T00:00:00Z','UTC','local','user','{}')",
                    params![format!("e-{i}-{k}"), format!("op-{i}-{k}"), format!("t-{i}"), format!("s-{i}")],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let health = repo.diagnostics_health().unwrap();
    assert_eq!(health.integrity_check, "ok");
    assert_eq!(health.tasks_count, 200);
    assert_eq!(health.segments_count, 1000);
    assert_eq!(health.events_count, 2000);
    assert!(health.query_elapsed_ms < 2000);
}
