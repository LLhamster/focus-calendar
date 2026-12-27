use super::TaskRepository;
use crate::backlog::{remote_wins, BacklogInput, BacklogItem, BacklogSyncSettings};
use crate::tasks::{AppError, Task, TaskInput};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

impl TaskRepository {
    pub fn list_backlog(&self, include_closed: bool) -> Result<Vec<BacklogItem>, AppError> {
        let sql = if include_closed {
            "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
             FROM backlog_items WHERE deleted_at_utc IS NULL \
             ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'promoted' THEN 1 ELSE 2 END, updated_at_utc DESC"
        } else {
            "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
             FROM backlog_items WHERE deleted_at_utc IS NULL AND status='open' \
             ORDER BY created_at_utc DESC"
        };
        let mut stmt = self.connection.prepare(sql)?;
        let rows = stmt.query_map([], Self::read_backlog_item)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn list_backlog_all_for_sync(&self) -> Result<Vec<BacklogItem>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
             FROM backlog_items ORDER BY updated_at_utc DESC",
        )?;
        let rows = stmt.query_map([], Self::read_backlog_item)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    fn read_backlog_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<BacklogItem> {
        Ok(BacklogItem {
            item_id: row.get(0)?,
            title: row.get(1)?,
            note: row.get(2)?,
            status: row.get(3)?,
            promoted_task_id: row.get(4)?,
            origin_device_id: row.get(5)?,
            revision: row.get(6)?,
            created_at_utc: row.get(7)?,
            updated_at_utc: row.get(8)?,
            deleted_at_utc: row.get(9)?,
        })
    }

    fn find_backlog_item(
        conn: &rusqlite::Connection,
        item_id: &str,
    ) -> Result<BacklogItem, AppError> {
        conn.query_row(
            "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
             FROM backlog_items WHERE item_id=?1 AND deleted_at_utc IS NULL",
            [item_id],
            Self::read_backlog_item,
        )
        .optional()?
        .ok_or_else(|| AppError::new("not_found", "待计划条目不存在或已删除"))
    }

    pub fn create_backlog_item(&mut self, input: BacklogInput) -> Result<BacklogItem, AppError> {
        let input = input.validate()?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let item_id = Uuid::new_v4().to_string();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let device_id = Self::ensure_device_id(&tx)?;
        tx.execute(
            "INSERT INTO backlog_items(item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc) \
             VALUES(?1,?2,?3,'open',NULL,?4,1,?5,?5,NULL)",
            params![item_id, input.title, input.note, device_id, now_ms],
        )?;
        let item = Self::find_backlog_item(&tx, &item_id)?;
        tx.commit()?;
        Ok(item)
    }

    pub fn update_backlog_item(
        &mut self,
        item_id: &str,
        revision: i64,
        input: BacklogInput,
    ) -> Result<BacklogItem, AppError> {
        let input = input.validate()?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::find_backlog_item(&tx, item_id)?;
        if current.revision != revision {
            return Err(AppError::new(
                "conflict",
                "该条目已被其他操作更新，请刷新后重试",
            ));
        }
        let next_rev = current.revision + 1;
        tx.execute(
            "UPDATE backlog_items SET title=?1, note=?2, revision=?3, updated_at_utc=?4 WHERE item_id=?5",
            params![input.title, input.note, next_rev, now_ms, item_id],
        )?;
        let updated = Self::find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn set_backlog_status(
        &mut self,
        item_id: &str,
        revision: i64,
        status: &str,
    ) -> Result<BacklogItem, AppError> {
        if !matches!(status, "open" | "archived") {
            return Err(AppError::new("validation", "不支持的待计划状态"));
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::find_backlog_item(&tx, item_id)?;
        if current.revision != revision {
            return Err(AppError::new(
                "conflict",
                "该条目已被其他操作更新，请刷新后重试",
            ));
        }
        let next_rev = current.revision + 1;
        tx.execute(
            "UPDATE backlog_items SET status=?1, revision=?2, updated_at_utc=?3 WHERE item_id=?4",
            params![status, next_rev, now_ms, item_id],
        )?;
        let updated = Self::find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn delete_backlog_item(&mut self, item_id: &str, revision: i64) -> Result<(), AppError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::find_backlog_item(&tx, item_id)?;
        if current.revision != revision {
            return Err(AppError::new(
                "conflict",
                "该条目已被其他操作更新，请刷新后重试",
            ));
        }
        let next_rev = current.revision + 1;
        tx.execute(
            "UPDATE backlog_items SET deleted_at_utc=?1, updated_at_utc=?1, revision=?2 WHERE item_id=?3",
            params![now_ms, next_rev, item_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Promote a backlog item into Today's Focus tasks with an explicit target duration.
    pub fn promote_backlog_item(
        &mut self,
        item_id: &str,
        revision: i64,
        target_ms: i64,
        time_zone: &str,
    ) -> Result<(BacklogItem, Task), AppError> {
        if !(1..=86_400_000).contains(&target_ms) {
            return Err(AppError::new(
                "validation",
                "专注目标需大于 0，且不超过 24 小时",
            ));
        }
        let current = Self::find_backlog_item(&self.connection, item_id)?;
        if current.revision != revision {
            return Err(AppError::new(
                "conflict",
                "该条目已被其他操作更新，请刷新后重试",
            ));
        }
        let task = self.create(TaskInput {
            title: current.title.clone(),
            target_ms,
            expected_outcome: current.note.clone(),
            time_zone: time_zone.to_owned(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })?;

        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let next_rev = current.revision + 1;
        tx.execute(
            "UPDATE backlog_items SET status='promoted', promoted_task_id=?1, revision=?2, updated_at_utc=?3 WHERE item_id=?4",
            params![task.task_id, next_rev, now_ms, item_id],
        )?;
        let updated = Self::find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok((updated, task))
    }

    pub fn merge_backlog_items(
        &mut self,
        incoming: &[BacklogItem],
    ) -> Result<(usize, usize), AppError> {
        let mut imported = 0usize;
        let mut updated = 0usize;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for remote in incoming {
            if remote.item_id.trim().is_empty()
                || !matches!(remote.status.as_str(), "open" | "promoted" | "archived")
            {
                continue;
            }
            let existing: Option<BacklogItem> = tx
                .query_row(
                    "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
                     FROM backlog_items WHERE item_id=?1",
                    [&remote.item_id],
                    Self::read_backlog_item,
                )
                .optional()?;
            match existing {
                None => {
                    tx.execute(
                        "INSERT INTO backlog_items(item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc) \
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                        params![
                            remote.item_id,
                            remote.title,
                            remote.note,
                            remote.status,
                            remote.promoted_task_id,
                            remote.origin_device_id,
                            remote.revision,
                            remote.created_at_utc,
                            remote.updated_at_utc,
                            remote.deleted_at_utc,
                        ],
                    )?;
                    imported += 1;
                }
                Some(local) => {
                    if remote_wins(&local, remote) {
                        tx.execute(
                            "UPDATE backlog_items SET title=?1,note=?2,status=?3,promoted_task_id=?4,origin_device_id=?5,revision=?6,created_at_utc=?7,updated_at_utc=?8,deleted_at_utc=?9 \
                             WHERE item_id=?10",
                            params![
                                remote.title,
                                remote.note,
                                remote.status,
                                remote.promoted_task_id,
                                remote.origin_device_id,
                                remote.revision,
                                remote.created_at_utc,
                                remote.updated_at_utc,
                                remote.deleted_at_utc,
                                remote.item_id,
                            ],
                        )?;
                        updated += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok((imported, updated))
    }

    pub fn backlog_sync_settings(&mut self) -> Result<BacklogSyncSettings, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let device_id = Self::ensure_device_id(&tx)?;
        let sync_dir: String = tx
            .query_row(
                "SELECT value FROM settings WHERE key='backlog_sync_dir'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let last_synced_at: Option<String> = tx
            .query_row(
                "SELECT value FROM settings WHERE key='backlog_sync_last_at'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(BacklogSyncSettings {
            sync_dir,
            last_synced_at,
            device_id,
        })
    }

    pub fn save_backlog_sync_dir(
        &mut self,
        sync_dir: &str,
    ) -> Result<BacklogSyncSettings, AppError> {
        let trimmed = sync_dir.trim();
        if !trimmed.is_empty() && !std::path::Path::new(trimmed).is_absolute() {
            return Err(AppError::new("validation", "同步目录必须是绝对路径"));
        }
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES('backlog_sync_dir',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [trimmed],
        )?;
        self.backlog_sync_settings()
    }

    pub fn record_backlog_sync_time(&mut self, iso_utc: &str) -> Result<(), AppError> {
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES('backlog_sync_last_at',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [iso_utc],
        )?;
        Ok(())
    }
}
