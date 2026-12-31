use crate::tasks::{AppError, Task, TaskInput};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::{path::Path, time::Duration};
use uuid::Uuid;

mod account_store;
mod analysis_store;
mod backlog_store;
mod cross_device_store;
mod export_store;
pub mod maintenance_store;
mod report_store;
mod sync_store;
mod timer_store;

const INITIAL_SCHEMA: &str = include_str!("../migrations/001_initial.sql");
const CURRENT_SCHEMA_VERSION: i64 = 7;

pub(super) struct NewEvent<'a> {
    pub operation_id: &'a str,
    pub event_index: i64,
    pub event_type: &'a str,
    pub task_id: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub segment_id: Option<&'a str>,
    pub occurred_at: &'a str,
    pub display_time_zone: &'a str,
    pub origin: &'a str,
    pub actor: &'a str,
    pub payload: &'a str,
}

pub use backlog_store::BacklogSyncStore;

pub struct BacklogRepository {
    connection: Connection,
}

pub struct TaskRepository {
    connection: Connection,
    db_path: std::path::PathBuf,
    timer: crate::timer::TimerEngine,
    clock_origin: std::time::Instant,
    timer_error: Option<String>,
    _process_lock: std::fs::File,
}

fn open_and_migrate_connection(path: &Path) -> Result<Connection, AppError> {
    let existed = path.exists();
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(AppError::new(
            "schema_version",
            "数据库由更新版本创建，请升级应用；原数据未修改",
        ));
    }
    if version == 0 {
        if existed {
            let backup = path.with_file_name(format!("focus-before-v1-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        TaskRepository::migrate(&mut connection, INITIAL_SCHEMA)?;
    }
    if version < 2 {
        if version == 1 {
            let backup = path.with_file_name(format!("focus-before-v2-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/002_timer.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(2,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 2)?;
        transaction.commit()?;
    }
    if version < 3 {
        if version == 2 {
            let backup = path.with_file_name(format!("focus-before-v3-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/003_notes.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(3,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 3)?;
        transaction.commit()?;
    }
    if version < 4 {
        if version == 3 {
            let backup = path.with_file_name(format!("focus-before-v4-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/004_google_sync.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(4,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 4)?;
        transaction.commit()?;
    }
    if version < 5 {
        if version == 4 {
            let backup = path.with_file_name(format!("focus-before-v5-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/005_cross_device_sync.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(5,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 5)?;
        transaction.commit()?;
    }
    if version < 6 {
        if version == 5 {
            let backup = path.with_file_name(format!("focus-before-v6-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/006_analysis.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(6,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 6)?;
        transaction.commit()?;
    }
    if version < 7 {
        if version == 6 {
            let backup = path.with_file_name(format!("focus-before-v7-{}.sqlite3", Uuid::new_v4()));
            connection.backup("main", backup, rusqlite::backup::NO_PROGRESS)?;
        }
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(include_str!("../migrations/007_backlog.sql"))?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES(7,?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 7)?;
        transaction.commit()?;
    }
    let journal_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        connection.pragma_update(None, "journal_mode", "WAL")?;
    }
    connection.pragma_update(None, "synchronous", "FULL")?;
    Ok(connection)
}

impl BacklogRepository {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| AppError::new("storage", e.to_string()))?;
            }
        }
        let connection = open_and_migrate_connection(path)?;
        Ok(Self { connection })
    }
}

impl TaskRepository {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        let process_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(|e| AppError::new("storage", e.to_string()))?;
        process_lock.try_lock().map_err(|_| {
            AppError::new(
                "already_running",
                "此数据目录已由另一实例使用，请切换到已打开的窗口",
            )
        })?;
        let connection = open_and_migrate_connection(path)?;
        let mut repository = Self {
            connection,
            db_path: path.to_path_buf(),
            timer: crate::timer::TimerEngine::new(Default::default(), 0, 0),
            clock_origin: std::time::Instant::now(),
            timer_error: None,
            _process_lock: process_lock,
        };
        repository.initialize_timer()?;
        Ok(repository)
    }

    fn migrate(connection: &mut Connection, sql: &str) -> Result<(), AppError> {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute_batch(sql)?;
        transaction.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES(1, ?1)",
            [chrono::Utc::now().timestamp_millis()],
        )?;
        transaction.pragma_update(None, "user_version", 1)?;
        transaction.commit()?;
        Ok(())
    }

    const TASK_QUERY: &'static str = "
        SELECT task_id,title,status,target_ms,expected_outcome,time_zone,planned_start_utc,
               planned_end_utc,all_day_start_date,all_day_end_date,local_revision,deleted_at,
               source_kind,account_id,managed,
               COALESCE((SELECT value FROM settings WHERE key='task_description:'||tasks.task_id),'')
        FROM tasks";

    pub fn list(&self) -> Result<Vec<Task>, AppError> {
        let mut statement = self.connection.prepare(&format!(
            "{} WHERE deleted_at IS NULL AND (account_id IS NULL OR account_id IN
                (SELECT account_id FROM accounts WHERE status!='signed_out')) ORDER BY rowid DESC",
            Self::TASK_QUERY
        ))?;
        let rows = statement.query_map([], Self::read_task)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn read_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
        Ok(Task {
            task_id: row.get(0)?,
            title: row.get(1)?,
            status: row.get(2)?,
            target_ms: row.get(3)?,
            description: row.get(15)?,
            expected_outcome: row.get(4)?,
            time_zone: row.get(5)?,
            planned_start_utc: row.get(6)?,
            planned_end_utc: row.get(7)?,
            all_day_start_date: row.get(8)?,
            all_day_end_date: row.get(9)?,
            local_revision: row.get(10)?,
            deleted_at: row.get(11)?,
            source_kind: row.get(12)?,
            account_id: row.get(13)?,
            managed: row.get::<_, i64>(14)? != 0,
        })
    }

    fn lookup_task(connection: &Connection, id: &str) -> rusqlite::Result<Option<Task>> {
        connection
            .query_row(
                &format!("{} WHERE task_id=?1", Self::TASK_QUERY),
                [id],
                Self::read_task,
            )
            .optional()
    }

    fn find(connection: &Connection, id: &str) -> Result<Task, AppError> {
        Self::lookup_task(connection, id)?
            .filter(|task| task.deleted_at.is_none())
            .ok_or_else(|| AppError::new("not_found", "任务不存在或已删除"))
    }

    pub(super) fn ensure_device_id(connection: &Connection) -> Result<String, AppError> {
        let device: String = connection
            .query_row(
                "SELECT value FROM settings WHERE key='device_id'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        connection.execute(
            "INSERT OR IGNORE INTO settings(key,value) VALUES('device_id',?1)",
            [&device],
        )?;
        Ok(device)
    }

    pub(super) fn append_event(
        connection: &Connection,
        event: NewEvent<'_>,
    ) -> Result<(), AppError> {
        let device = Self::ensure_device_id(connection)?;
        connection.execute(
            "INSERT INTO execution_events(event_id,operation_id,event_index,event_type,task_id,session_id,segment_id,device_id,occurred_at,recorded_at,display_time_zone,origin,actor,payload) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                Uuid::new_v4().to_string(),
                event.operation_id,
                event.event_index,
                event.event_type,
                event.task_id,
                event.session_id,
                event.segment_id,
                device,
                event.occurred_at,
                chrono::Utc::now().to_rfc3339(),
                event.display_time_zone,
                event.origin,
                event.actor,
                event.payload,
            ],
        )?;
        Ok(())
    }

    fn save_description(connection: &Connection, id: &str, text: &str) -> Result<(), AppError> {
        let key = format!("task_description:{id}");
        if text.is_empty() {
            connection.execute("DELETE FROM settings WHERE key=?1", [key])?;
        } else {
            connection.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, text],
            )?;
        }
        Ok(())
    }

    pub fn create(&mut self, input: TaskInput) -> Result<Task, AppError> {
        let input = input.validate()?;
        let id = Uuid::new_v4().to_string();
        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let transaction = self.connection.transaction()?;
        transaction.execute("INSERT INTO tasks(task_id,title,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![id,input.title,input.target_ms,input.expected_outcome,input.time_zone,input.planned_start_utc,input.planned_end_utc,input.all_day_start_date,input.all_day_end_date])?;
        Self::save_description(&transaction, &id, &input.description)?;
        let task = Self::find(&transaction, &id)?;
        let payload = serde_json::json!({ "after": &task }).to_string();
        Self::append_event(
            &transaction,
            NewEvent {
                operation_id: &operation_id,
                event_index: 0,
                event_type: "task_created",
                task_id: Some(&task.task_id),
                session_id: None,
                segment_id: None,
                occurred_at: &now,
                display_time_zone: &task.time_zone,
                origin: "local",
                actor: "user",
                payload: &payload,
            },
        )?;
        transaction.commit()?;
        Ok(task)
    }

    pub fn update(&mut self, id: &str, revision: i64, input: TaskInput) -> Result<Task, AppError> {
        let input = input.validate()?;
        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = Self::check_revision(&transaction, id, revision)?;
        transaction.execute("UPDATE tasks SET title=?1,target_ms=?2,expected_outcome=?3,time_zone=?4,planned_start_utc=?5,planned_end_utc=?6,all_day_start_date=?7,all_day_end_date=?8,local_revision=local_revision+1 WHERE task_id=?9",
            params![input.title,input.target_ms,input.expected_outcome,input.time_zone,input.planned_start_utc,input.planned_end_utc,input.all_day_start_date,input.all_day_end_date,id])?;
        Self::save_description(&transaction, id, &input.description)?;
        let task = Self::find(&transaction, id)?;
        let payload = serde_json::json!({ "before": &before, "after": &task }).to_string();
        Self::append_event(
            &transaction,
            NewEvent {
                operation_id: &operation_id,
                event_index: 0,
                event_type: "plan_changed",
                task_id: Some(&task.task_id),
                session_id: None,
                segment_id: None,
                occurred_at: &now,
                display_time_zone: &task.time_zone,
                origin: "local",
                actor: "user",
                payload: &payload,
            },
        )?;
        transaction.commit()?;
        Ok(task)
    }

    fn check_revision(connection: &Connection, id: &str, revision: i64) -> Result<Task, AppError> {
        let task = Self::find(connection, id)?;
        if task.local_revision != revision {
            return Err(AppError::new("conflict", "任务已更改，请刷新后重试"));
        }
        Ok(task)
    }

    pub fn set_completed(
        &mut self,
        id: &str,
        revision: i64,
        completed: bool,
    ) -> Result<Task, AppError> {
        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = Self::check_revision(&transaction, id, revision)?;
        let status = if completed { "completed" } else { "open" };
        if before.status != status {
            transaction.execute(
                "UPDATE tasks SET status=?1,local_revision=local_revision+1 WHERE task_id=?2",
                params![status, id],
            )?;
            let task = Self::find(&transaction, id)?;
            let payload = serde_json::json!({
                "title": &task.title,
                "before_status": &before.status,
                "after_status": &task.status,
            })
            .to_string();
            Self::append_event(
                &transaction,
                NewEvent {
                    operation_id: &operation_id,
                    event_index: 0,
                    event_type: if completed {
                        "task_completed"
                    } else {
                        "task_reopened"
                    },
                    task_id: Some(&task.task_id),
                    session_id: None,
                    segment_id: None,
                    occurred_at: &now,
                    display_time_zone: &task.time_zone,
                    origin: "local",
                    actor: "user",
                    payload: &payload,
                },
            )?;
            transaction.commit()?;
            return Ok(task);
        }
        transaction.commit()?;
        Ok(before)
    }

    pub fn delete(&mut self, id: &str, revision: i64) -> Result<(), AppError> {
        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = Self::check_revision(&transaction, id, revision)?;
        transaction.execute(
            "UPDATE tasks SET deleted_at=?1,local_revision=local_revision+1 WHERE task_id=?2",
            params![chrono::Utc::now().timestamp_millis(), id],
        )?;
        let payload = serde_json::json!({
            "title": &before.title,
            "status": &before.status,
        })
        .to_string();
        Self::append_event(
            &transaction,
            NewEvent {
                operation_id: &operation_id,
                event_index: 0,
                event_type: "task_deleted",
                task_id: Some(&before.task_id),
                session_id: None,
                segment_id: None,
                occurred_at: &now,
                display_time_zone: &before.time_zone,
                origin: "local",
                actor: "user",
                payload: &payload,
            },
        )?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
