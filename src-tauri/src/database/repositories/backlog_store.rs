use super::{BacklogRepository, TaskRepository};
use crate::backlog::{remote_wins, BacklogInput, BacklogItem, BacklogSyncSettings};
use crate::tasks::{AppError, Task, TaskInput};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

pub trait BacklogSyncStore {
    fn backlog_sync_settings(&mut self) -> Result<BacklogSyncSettings, AppError>;
    fn merge_backlog_items(&mut self, incoming: &[BacklogItem])
        -> Result<(usize, usize), AppError>;
    fn list_backlog_all_for_sync(&self) -> Result<Vec<BacklogItem>, AppError>;
    fn record_backlog_sync_time(&mut self, iso_utc: &str) -> Result<(), AppError>;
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

fn find_backlog_item(conn: &Connection, item_id: &str) -> Result<BacklogItem, AppError> {
    conn.query_row(
        "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
         FROM backlog_items WHERE item_id=?1 AND deleted_at_utc IS NULL",
        [item_id],
        read_backlog_item,
    )
    .optional()?
    .ok_or_else(|| AppError::new("not_found", "待计划条目不存在或已删除"))
}

fn list_backlog_on_conn(
    conn: &Connection,
    include_closed: bool,
) -> Result<Vec<BacklogItem>, AppError> {
    let sql = if include_closed {
        "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
         FROM backlog_items WHERE deleted_at_utc IS NULL \
         ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'promoted' THEN 1 ELSE 2 END, updated_at_utc DESC"
    } else {
        "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
         FROM backlog_items WHERE deleted_at_utc IS NULL AND status='open' \
         ORDER BY created_at_utc DESC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], read_backlog_item)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn list_backlog_all_for_sync_on_conn(conn: &Connection) -> Result<Vec<BacklogItem>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
         FROM backlog_items ORDER BY updated_at_utc DESC",
    )?;
    let rows = stmt.query_map([], read_backlog_item)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn create_backlog_on_conn(
    conn: &mut Connection,
    input: BacklogInput,
) -> Result<BacklogItem, AppError> {
    let input = input.validate()?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let item_id = Uuid::new_v4().to_string();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let device_id = TaskRepository::ensure_device_id(&tx)?;
    tx.execute(
        "INSERT INTO backlog_items(item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc) \
         VALUES(?1,?2,?3,'open',NULL,?4,1,?5,?5,NULL)",
        params![item_id, input.title, input.note, device_id, now_ms],
    )?;
    let item = find_backlog_item(&tx, &item_id)?;
    tx.commit()?;
    Ok(item)
}

fn merge_backlog_on_conn(
    conn: &mut Connection,
    incoming: &[BacklogItem],
) -> Result<(usize, usize), AppError> {
    let mut imported = 0usize;
    let mut updated = 0usize;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
                read_backlog_item,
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

fn backlog_sync_settings_on_conn(conn: &mut Connection) -> Result<BacklogSyncSettings, AppError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let device_id = TaskRepository::ensure_device_id(&tx)?;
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

fn record_backlog_sync_time_on_conn(conn: &Connection, iso_utc: &str) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO settings(key,value) VALUES('backlog_sync_last_at',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [iso_utc],
    )?;
    Ok(())
}

impl BacklogSyncStore for TaskRepository {
    fn backlog_sync_settings(&mut self) -> Result<BacklogSyncSettings, AppError> {
        backlog_sync_settings_on_conn(&mut self.connection)
    }

    fn merge_backlog_items(
        &mut self,
        incoming: &[BacklogItem],
    ) -> Result<(usize, usize), AppError> {
        merge_backlog_on_conn(&mut self.connection, incoming)
    }

    fn list_backlog_all_for_sync(&self) -> Result<Vec<BacklogItem>, AppError> {
        list_backlog_all_for_sync_on_conn(&self.connection)
    }

    fn record_backlog_sync_time(&mut self, iso_utc: &str) -> Result<(), AppError> {
        record_backlog_sync_time_on_conn(&self.connection, iso_utc)
    }
}

impl BacklogSyncStore for BacklogRepository {
    fn backlog_sync_settings(&mut self) -> Result<BacklogSyncSettings, AppError> {
        backlog_sync_settings_on_conn(&mut self.connection)
    }

    fn merge_backlog_items(
        &mut self,
        incoming: &[BacklogItem],
    ) -> Result<(usize, usize), AppError> {
        merge_backlog_on_conn(&mut self.connection, incoming)
    }

    fn list_backlog_all_for_sync(&self) -> Result<Vec<BacklogItem>, AppError> {
        list_backlog_all_for_sync_on_conn(&self.connection)
    }

    fn record_backlog_sync_time(&mut self, iso_utc: &str) -> Result<(), AppError> {
        record_backlog_sync_time_on_conn(&self.connection, iso_utc)
    }
}

impl BacklogRepository {
    pub fn search_backlog_items(
        &self,
        query: Option<&str>,
        status: Option<&str>,
        limit: usize,
    ) -> Result<Vec<BacklogItem>, AppError> {
        let status_norm = status
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("open");
        if !matches!(status_norm, "open" | "promoted" | "archived" | "all") {
            return Err(AppError::new(
                "validation",
                "status 仅支持 open、promoted、archived 或 all",
            ));
        }
        let max_items = limit.clamp(1, 100);
        let tokens: Vec<String> = query
            .unwrap_or("")
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let mut stmt = self.connection.prepare(
            "SELECT item_id,title,note,status,promoted_task_id,origin_device_id,revision,created_at_utc,updated_at_utc,deleted_at_utc \
             FROM backlog_items \
             WHERE deleted_at_utc IS NULL AND (?1 = 'all' OR status = ?1) \
             ORDER BY updated_at_utc DESC",
        )?;
        let rows = stmt.query_map([status_norm], read_backlog_item)?;
        let mut matched = Vec::new();
        for row in rows {
            let item = row?;
            if !tokens.is_empty() {
                let title_lc = item.title.to_lowercase();
                let note_lc = item.note.to_lowercase();
                if !tokens
                    .iter()
                    .all(|tok| title_lc.contains(tok) || note_lc.contains(tok))
                {
                    continue;
                }
            }
            matched.push(item);
            if matched.len() >= max_items {
                break;
            }
        }
        Ok(matched)
    }

    pub fn create_backlog_item(&mut self, input: BacklogInput) -> Result<BacklogItem, AppError> {
        create_backlog_on_conn(&mut self.connection, input)
    }

    pub fn append_or_update_backlog_item(
        &mut self,
        item_id: &str,
        title: Option<&str>,
        append_note: Option<&str>,
        replace_note: Option<&str>,
        status: Option<&str>,
    ) -> Result<BacklogItem, AppError> {
        if append_note.is_some() && replace_note.is_some() {
            return Err(AppError::new(
                "validation",
                "append_note 与 replace_note 不能同时传入",
            ));
        }
        if title.is_none() && append_note.is_none() && replace_note.is_none() && status.is_none() {
            return Err(AppError::new("validation", "至少需提供一项更新内容"));
        }
        if let Some(st) = status {
            if !matches!(st, "open" | "archived") {
                return Err(AppError::new(
                    "validation",
                    "status 仅支持 open 或 archived",
                ));
            }
        }

        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = find_backlog_item(&tx, item_id)?;
        let next_title = match title {
            Some(t) => t.trim().to_owned(),
            None => current.title.clone(),
        };
        let next_note = if let Some(rep) = replace_note {
            rep.trim().to_owned()
        } else if let Some(app) = append_note {
            let trimmed = app.trim();
            if trimmed.is_empty() {
                current.note.clone()
            } else if current.note.trim().is_empty() {
                trimmed.to_owned()
            } else {
                format!("{}\n\n---\n{}", current.note.trim_end(), trimmed)
            }
        } else {
            current.note.clone()
        };
        let validated = BacklogInput {
            title: next_title,
            note: next_note,
        }
        .validate()?;
        let next_status = status.unwrap_or(&current.status);
        let next_rev = current.revision + 1;
        tx.execute(
            "UPDATE backlog_items SET title=?1, note=?2, status=?3, revision=?4, updated_at_utc=?5 WHERE item_id=?6",
            params![
                validated.title,
                validated.note,
                next_status,
                next_rev,
                now_ms,
                item_id
            ],
        )?;
        let updated = find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn archive_or_delete_backlog_item(
        &mut self,
        item_id: &str,
        delete_tombstone: bool,
    ) -> Result<Option<BacklogItem>, AppError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = find_backlog_item(&tx, item_id)?;
        let next_rev = current.revision + 1;
        if delete_tombstone {
            tx.execute(
                "UPDATE backlog_items SET deleted_at_utc=?1, updated_at_utc=?1, revision=?2 WHERE item_id=?3",
                params![now_ms, next_rev, item_id],
            )?;
            tx.commit()?;
            Ok(None)
        } else {
            tx.execute(
                "UPDATE backlog_items SET status='archived', updated_at_utc=?1, revision=?2 WHERE item_id=?3",
                params![now_ms, next_rev, item_id],
            )?;
            let updated = find_backlog_item(&tx, item_id)?;
            tx.commit()?;
            Ok(Some(updated))
        }
    }
}

impl TaskRepository {
    pub fn list_backlog(&self, include_closed: bool) -> Result<Vec<BacklogItem>, AppError> {
        list_backlog_on_conn(&self.connection, include_closed)
    }

    pub fn list_backlog_all_for_sync(&self) -> Result<Vec<BacklogItem>, AppError> {
        list_backlog_all_for_sync_on_conn(&self.connection)
    }

    pub fn create_backlog_item(&mut self, input: BacklogInput) -> Result<BacklogItem, AppError> {
        create_backlog_on_conn(&mut self.connection, input)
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
        let current = find_backlog_item(&tx, item_id)?;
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
        let updated = find_backlog_item(&tx, item_id)?;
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
        let current = find_backlog_item(&tx, item_id)?;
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
        let updated = find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok(updated)
    }

    pub fn delete_backlog_item(&mut self, item_id: &str, revision: i64) -> Result<(), AppError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = find_backlog_item(&tx, item_id)?;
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
        let current = find_backlog_item(&self.connection, item_id)?;
        if current.revision != revision {
            return Err(AppError::new(
                "conflict",
                "该条目已被其他操作更新，请刷新后重试",
            ));
        }
        let task = self.create(TaskInput {
            title: current.title.clone(),
            target_ms,
            description: current.note.clone(),
            expected_outcome: String::new(),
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
        let updated = find_backlog_item(&tx, item_id)?;
        tx.commit()?;
        Ok((updated, task))
    }

    pub fn merge_backlog_items(
        &mut self,
        incoming: &[BacklogItem],
    ) -> Result<(usize, usize), AppError> {
        merge_backlog_on_conn(&mut self.connection, incoming)
    }

    pub fn backlog_sync_settings(&mut self) -> Result<BacklogSyncSettings, AppError> {
        backlog_sync_settings_on_conn(&mut self.connection)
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
        record_backlog_sync_time_on_conn(&self.connection, iso_utc)
    }
}
