use super::*;
use crate::reports::*;

impl TaskRepository {
    pub fn desktop_settings(&self) -> Result<DesktopSettings, AppError> {
        let saved: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='desktop_settings'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let settings: DesktopSettings = match saved {
            Some(value) => serde_json::from_str(&value)
                .map_err(|e| AppError::new("settings_data", e.to_string()))?,
            None => DesktopSettings::default(),
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn save_desktop_settings(
        &mut self,
        settings: DesktopSettings,
    ) -> Result<DesktopSettings, AppError> {
        settings.validate()?;
        let value = serde_json::to_string(&settings)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute("INSERT INTO settings(key,value) VALUES('desktop_settings',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[value])?;
        Ok(settings)
    }

    pub fn day_report(&self, date: &str, zone: &str) -> Result<DayReport, AppError> {
        let (start, end) = day_range(date, zone)?;
        let mut report = DayReport {
            date: date.into(),
            time_zone: zone.into(),
            start_ms: start,
            end_ms: end,
            total_active_ms: 0,
            task_totals: Default::default(),
            sessions: vec![],
            cumulative_task_totals: Default::default(),
        };
        let mut totals=self.connection.prepare("SELECT s.task_id,SUM(g.active_ms) FROM focus_segments g JOIN focus_sessions s ON s.session_id=g.session_id WHERE g.valid=1 AND s.state!='cancelled' GROUP BY s.task_id")?;
        for row in totals.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (id, total) = row?;
            report.cumulative_task_totals.insert(id, total);
        }
        let mut statement=self.connection.prepare("SELECT session_id,task_id,title_snapshot,state,end_reason,started_at,ended_at,focus_target_ms,confirmed_active_ms,last_checkpoint_at,expected_outcome_snapshot,COALESCE((SELECT value FROM settings WHERE key='session_description:'||focus_sessions.session_id),'') FROM focus_sessions ORDER BY started_at DESC")?;
        let rows = statement.query_map([], |r| {
            Ok((
                HistorySession {
                    session_id: r.get(0)?,
                    task_id: r.get(1)?,
                    title: r.get(2)?,
                    expected_outcome: r.get(10)?,
                    description: r.get(11)?,
                    state: r.get(3)?,
                    end_reason: r.get(4)?,
                    started_at: r.get(5)?,
                    ended_at: r.get(6)?,
                    target_ms: r.get(7)?,
                    confirmed_active_ms: r.get(8)?,
                    day_active_ms: 0,
                    segments: vec![],
                },
                r.get::<_, i64>(9)?,
            ))
        })?;
        for row in rows {
            let (mut session, checkpoint) = row?;
            let mut segments=self.connection.prepare("SELECT segment_id,ordinal,started_at_utc,COALESCE(ended_at_utc,?2),active_ms,valid,recovery_reason FROM focus_segments WHERE session_id=?1 ORDER BY ordinal")?;
            session.segments = segments
                .query_map(params![session.session_id, checkpoint], |r| {
                    Ok(HistorySegment {
                        segment_id: r.get(0)?,
                        ordinal: r.get(1)?,
                        started_at: r.get(2)?,
                        ended_at: r.get(3)?,
                        active_ms: r.get(4)?,
                        valid: r.get(5)?,
                        recovery_reason: r.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let intersects = session
                .segments
                .iter()
                .any(|s| s.started_at < end && s.ended_at >= start);
            for segment in &session.segments {
                if segment.valid && session.state != "cancelled" {
                    session.day_active_ms += slice_duration(
                        segment.started_at,
                        segment.ended_at,
                        segment.active_ms,
                        start,
                        end,
                    );
                }
            }
            if intersects || (session.started_at >= start && session.started_at < end) {
                report.total_active_ms += session.day_active_ms;
                *report
                    .task_totals
                    .entry(session.task_id.clone())
                    .or_default() += session.day_active_ms;
                report.sessions.push(session);
            }
        }
        Ok(report)
    }

    fn query_events(&self, sql: &str, id: &str) -> Result<Vec<HistoryEvent>, AppError> {
        let mut statement = self.connection.prepare(sql)?;
        let rows = statement.query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        })?;
        let mut events = vec![];
        for row in rows {
            let (id, kind, task_id, session_id, occurred, recorded, origin, actor, payload) = row?;
            events.push(HistoryEvent {
                event_id: id,
                event_type: kind,
                task_id,
                session_id,
                occurred_at: occurred,
                recorded_at: recorded,
                origin,
                actor,
                payload: serde_json::from_str(&payload)
                    .map_err(|e| AppError::new("event_data", e.to_string()))?,
            });
        }
        Ok(events)
    }

    pub fn session_events(&self, session_id: &str) -> Result<Vec<HistoryEvent>, AppError> {
        self.query_events(
            "SELECT event_id,event_type,task_id,session_id,occurred_at,recorded_at,origin,actor,payload FROM execution_events WHERE session_id=?1 ORDER BY device_sequence",
            session_id,
        )
    }

    pub fn task_timeline(&self, task_id: &str) -> Result<Vec<HistoryEvent>, AppError> {
        self.query_events(
            "SELECT event_id,event_type,task_id,session_id,occurred_at,recorded_at,origin,actor,payload FROM execution_events WHERE task_id=?1 ORDER BY device_sequence",
            task_id,
        )
    }

    fn read_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExecutionNote> {
        Ok(ExecutionNote {
            note_id: row.get(0)?,
            task_id: row.get(1)?,
            session_id: row.get(2)?,
            version: row.get(3)?,
            category: row.get(4)?,
            content: row.get(5)?,
            rating: row.get(6)?,
            created_at: row.get(7)?,
            supersedes_id: row.get(8)?,
            is_active: row.get(9)?,
        })
    }

    fn find_note(connection: &Connection, note_id: &str) -> Result<ExecutionNote, AppError> {
        connection
            .query_row(
                "SELECT n.note_id,n.task_id,n.session_id,n.version,n.category,n.content,n.rating,n.created_at,n.supersedes_id,NOT EXISTS(SELECT 1 FROM execution_notes child WHERE child.supersedes_id=n.note_id) FROM execution_notes n WHERE n.note_id=?1",
                [note_id],
                Self::read_note,
            )
            .optional()?
            .ok_or_else(|| AppError::new("not_found", "复盘笔记不存在"))
    }

    pub fn save_note(
        &mut self,
        operation_id: &str,
        input: NoteInput,
    ) -> Result<ExecutionNote, AppError> {
        Uuid::parse_str(operation_id).map_err(|_| AppError::new("validation", "操作 ID 无效"))?;
        let input = input.validate()?;
        let request = format!(
            "note:{}",
            serde_json::to_string(&input)
                .map_err(|e| AppError::new("serialization", e.to_string()))?
        );
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = transaction
            .query_row(
                "SELECT request FROM timer_operations WHERE operation_id=?1",
                [operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            if previous != request {
                return Err(AppError::new(
                    "operation_conflict",
                    "同一操作 ID 不可用于不同操作",
                ));
            }
            let payload: String = transaction.query_row(
                "SELECT payload FROM execution_events WHERE operation_id=?1 AND event_index=0",
                [operation_id],
                |r| r.get(0),
            )?;
            let value: serde_json::Value = serde_json::from_str(&payload)
                .map_err(|e| AppError::new("event_data", e.to_string()))?;
            let note_id = value
                .get("note_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| AppError::new("event_data", "历史操作缺少笔记标识"))?;
            return Self::find_note(&transaction, note_id);
        }
        let time_zone: String = transaction
            .query_row(
                "SELECT time_zone FROM tasks WHERE task_id=?1",
                [&input.task_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new("not_found", "关联任务不存在"))?;
        if let Some(session_id) = &input.session_id {
            let session_task: Option<String> = transaction
                .query_row(
                    "SELECT task_id FROM focus_sessions WHERE session_id=?1",
                    [session_id],
                    |r| r.get(0),
                )
                .optional()?;
            match session_task {
                Some(ref owner) if owner == &input.task_id => {}
                Some(_) => {
                    return Err(AppError::new("validation", "所选周期不属于该任务"));
                }
                None => return Err(AppError::new("not_found", "关联专注周期不存在")),
            }
        }
        let (version, event_type) = if let Some(prev_id) = &input.supersedes_id {
            let previous_note = Self::find_note(&transaction, prev_id)?;
            if !previous_note.is_active {
                return Err(AppError::new(
                    "conflict",
                    "该笔记已有更新版本，请刷新后重试",
                ));
            }
            if previous_note.task_id != input.task_id
                || previous_note.session_id != input.session_id
                || previous_note.category != input.category
            {
                return Err(AppError::new(
                    "validation",
                    "修订笔记必须与原笔记属于同一任务、周期和类别",
                ));
            }
            (previous_note.version + 1, "note_revised")
        } else {
            (1, "note_added")
        };
        let note_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        transaction.execute(
            "INSERT INTO execution_notes(note_id,task_id,session_id,version,category,content,rating,created_at,supersedes_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                note_id,
                input.task_id,
                input.session_id,
                version,
                input.category,
                input.content,
                input.rating,
                now,
                input.supersedes_id,
            ],
        )?;
        transaction.execute(
            "INSERT INTO timer_operations(operation_id,request) VALUES(?1,?2)",
            params![operation_id, request],
        )?;
        let payload = serde_json::json!({
            "note_id": &note_id,
            "version": version,
            "category": &input.category,
            "rating": input.rating,
            "supersedes_id": &input.supersedes_id,
            "is_user_statement": true,
        })
        .to_string();
        Self::append_event(
            &transaction,
            NewEvent {
                operation_id,
                event_index: 0,
                event_type,
                task_id: Some(&input.task_id),
                session_id: input.session_id.as_deref(),
                segment_id: None,
                occurred_at: &now,
                display_time_zone: &time_zone,
                origin: "local",
                actor: "user",
                payload: &payload,
            },
        )?;
        let note = Self::find_note(&transaction, &note_id)?;
        transaction.commit()?;
        Ok(note)
    }

    pub fn list_notes(
        &self,
        task_id: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<Vec<ExecutionNote>, AppError> {
        let base = "SELECT n.note_id,n.task_id,n.session_id,n.version,n.category,n.content,n.rating,n.created_at,n.supersedes_id,NOT EXISTS(SELECT 1 FROM execution_notes child WHERE child.supersedes_id=n.note_id) FROM execution_notes n";
        match (task_id, session_id) {
            (_, Some(session_id)) => {
                let mut statement = self.connection.prepare(&format!(
                    "{base} WHERE n.session_id=?1 ORDER BY n.created_at ASC, n.version ASC"
                ))?;
                let rows = statement.query_map([session_id], Self::read_note)?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            }
            (Some(task_id), None) => {
                let mut statement = self.connection.prepare(&format!(
                    "{base} WHERE n.task_id=?1 ORDER BY n.created_at ASC, n.version ASC"
                ))?;
                let rows = statement.query_map([task_id], Self::read_note)?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            }
            (None, None) => Err(AppError::new("validation", "请指定任务或专注周期")),
        }
    }

    pub fn delete_note(&mut self, note_id: &str) -> Result<(), AppError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let target = Self::find_note(&transaction, note_id)?;
        let mut chain = vec![target.note_id.clone()];
        let mut current = target.supersedes_id;
        while let Some(prev_id) = current {
            chain.push(prev_id.clone());
            current = transaction
                .query_row(
                    "SELECT supersedes_id FROM execution_notes WHERE note_id=?1",
                    [&prev_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
        }
        let mut cursor = target.note_id;
        while let Some(next_id) = transaction
            .query_row(
                "SELECT note_id FROM execution_notes WHERE supersedes_id=?1",
                [&cursor],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            chain.push(next_id.clone());
            cursor = next_id;
        }
        for id in &chain {
            transaction.execute(
                "UPDATE execution_notes SET supersedes_id=NULL WHERE note_id=?1",
                [id],
            )?;
        }
        for id in &chain {
            transaction.execute("DELETE FROM execution_notes WHERE note_id=?1", [id])?;
            transaction.execute(
                "UPDATE execution_events SET payload='{\"redacted\":true}' WHERE event_type IN ('note_added','note_revised') AND json_extract(payload,'$.note_id')=?1",
                [id],
            )?;
        }
        // Clear cached analysis runs that could have referenced the deleted private note.
        transaction.execute(
            "DELETE FROM analysis_runs WHERE task_id=?1 OR task_id IS NULL",
            [&target.task_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn claim_completion_notification(&mut self) -> Result<Option<String>, AppError> {
        let enabled = self.desktop_settings()?.notifications_enabled;
        let snapshot = &self.timer.snapshot;
        if snapshot.state != "finished" {
            return Ok(None);
        }
        let Some(session) = snapshot
            .session
            .as_ref()
            .filter(|s| s.end_reason.as_deref() == Some("completed"))
        else {
            return Ok(None);
        };
        let key = format!("completion_notification:{}", session.id);
        let title = session.task.title.clone();
        let changed = self.connection.execute(
            "INSERT OR IGNORE INTO settings(key,value) VALUES(?1,?2)",
            params![key, if enabled { "attempted" } else { "disabled" }],
        )?;
        Ok(if enabled && changed == 1 {
            Some(title)
        } else {
            None
        })
    }

    pub fn record_notification_error(&mut self, error: Option<String>) -> Result<(), AppError> {
        self.connection.execute("INSERT INTO settings(key,value) VALUES('notification_error',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[error.unwrap_or_default()])?;
        Ok(())
    }

    pub fn notification_error(&self) -> Result<String, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='notification_error'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests;
