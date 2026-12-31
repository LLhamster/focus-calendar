use super::*;
use crate::timer::{TimerAction, TimerEngine, TimerSnapshot};

impl TaskRepository {
    pub fn suspend_timer(&mut self) -> Result<(), AppError> {
        self.timer_tick()?;
        let mut next = self.timer.clone();
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(event) = next.recover_at("suspend", now) {
            self.persist_timer(&next, Some(event), &Uuid::new_v4().to_string(), None, None)?;
            self.timer = next;
            self.timer_error = None;
        }
        Ok(())
    }

    pub fn resume_system(&mut self) -> Result<(), AppError> {
        let mut next = self.timer.clone();
        let now = chrono::Utc::now().timestamp_millis();
        let event = if next.snapshot.state == "focusing" {
            next.recover_at("resume_without_suspend", now)
        } else if let Some(recovery) = next
            .snapshot
            .recovery
            .as_mut()
            .filter(|r| !r.resolved && r.reason == "suspend")
        {
            recovery.to_utc = now;
            recovery.reason = "suspend_resumed".into();
            next.snapshot.revision += 1;
            Some("system_resumed")
        } else {
            None
        };
        if let Some(event) = event {
            self.persist_timer(&next, Some(event), &Uuid::new_v4().to_string(), None, None)?;
            self.timer = next;
            self.timer_error = None;
        }
        Ok(())
    }

    pub fn request_exit(&mut self) -> Result<bool, AppError> {
        if self.timer.snapshot.exit_requested {
            return Ok(true);
        }
        if !matches!(
            self.timer.snapshot.state.as_str(),
            "focusing" | "paused" | "recovery_required" | "resting"
        ) {
            return Ok(false);
        }
        self.timer_tick()?;
        let mut next = self.timer.clone();
        let mono = self.clock_origin.elapsed().as_millis() as u64;
        let now = chrono::Utc::now().timestamp_millis();
        if next.snapshot.state == "focusing" {
            next.apply(
                &TimerAction::Pause {
                    reason_code: None,
                    reason_text: None,
                },
                None,
                mono,
                now,
            )?;
        }
        if next.snapshot.state == "resting" {
            next.apply(&TimerAction::SkipBreak, None, mono, now)?;
        }
        next.snapshot.exit_requested = true;
        next.snapshot.revision += 1;
        self.persist_timer(
            &next,
            Some("exit_requested"),
            &Uuid::new_v4().to_string(),
            None,
            None,
        )?;
        self.timer = next;
        self.timer_error = None;
        Ok(true)
    }

    pub fn lifecycle_error(&mut self, error: &AppError) {
        self.timer_error = Some(format!(
            "系统状态保存失败，退出已阻止；请恢复存储后重试：{error}"
        ));
    }
    pub(super) fn initialize_timer(&mut self) -> Result<(), AppError> {
        let saved: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='timer_snapshot'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let mut snapshot: TimerSnapshot = match saved {
            Some(json) => serde_json::from_str(&json).map_err(|e| {
                AppError::new("timer_data", format!("计时状态损坏，原数据保留：{e}"))
            })?,
            None => TimerSnapshot::default(),
        };
        snapshot.exit_requested = false;
        let last_utc = if let Some(session) = &snapshot.session {
            self.connection.query_row(
                "SELECT last_checkpoint_at FROM focus_sessions WHERE session_id=?1",
                [&session.id],
                |row| row.get(0),
            )?
        } else {
            chrono::Utc::now().timestamp_millis()
        };
        if snapshot.state == "recovery_required" && snapshot.recovery.is_none() {
            snapshot.recovery = Some(crate::timer::Recovery {
                reason: "legacy_recovery".into(),
                from_utc: last_utc,
                to_utc: chrono::Utc::now().timestamp_millis(),
                original_active_ms: snapshot.session.as_ref().map(|s| s.active_ms).unwrap_or(0),
                max_credit_ms: 0,
                credited_ms: 0,
                resolved: false,
            });
        }
        self.timer = TimerEngine::new(snapshot, 0, last_utc);
        if let Some(event) = self
            .timer
            .recover_at("restart", chrono::Utc::now().timestamp_millis())
        {
            self.persist_timer(
                &self.timer,
                Some(event),
                &Uuid::new_v4().to_string(),
                None,
                None,
            )?;
        }
        Ok(())
    }

    pub fn timer_snapshot(&self) -> Result<TimerSnapshot, AppError> {
        if let Some(error) = &self.timer_error {
            return Err(AppError::new("timer_storage", error));
        }
        Ok(self.timer.snapshot.clone())
    }

    pub fn timer_tick(&mut self) -> Result<(), AppError> {
        if !matches!(self.timer.snapshot.state.as_str(), "focusing" | "resting") {
            return Ok(());
        }
        let mut next = self.timer.clone();
        let event = next.tick(
            self.clock_origin.elapsed().as_millis() as u64,
            chrono::Utc::now().timestamp_millis(),
        );
        let result = self.persist_timer(&next, event, &Uuid::new_v4().to_string(), None, None);
        if let Err(error) = result {
            self.timer_error = Some(format!(
                "计时记录写入失败，显示仅保留已提交时长；请恢复存储后重试：{error}"
            ));
            return Err(error);
        }
        self.timer = next;
        self.timer_error = None;
        Ok(())
    }

    pub fn timer_command(
        &mut self,
        operation_id: &str,
        revision: i64,
        action: TimerAction,
    ) -> Result<TimerSnapshot, AppError> {
        Uuid::parse_str(operation_id).map_err(|_| AppError::new("validation", "操作 ID 无效"))?;
        let request = serde_json::to_string(&action)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        let previous: Option<String> = self
            .connection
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
            return self.timer_snapshot();
        }
        self.timer_tick()?;
        if self.timer.snapshot.revision != revision {
            return Err(AppError::new("conflict", "计时状态已改变，请刷新后操作"));
        }
        let task = if let TimerAction::Start { task_id, .. } = &action {
            Some(Self::find(&self.connection, task_id)?)
        } else {
            None
        };
        let mut next = self.timer.clone();
        let event = next.apply(
            &action,
            task,
            self.clock_origin.elapsed().as_millis() as u64,
            chrono::Utc::now().timestamp_millis(),
        )?;
        self.persist_timer(
            &next,
            Some(event),
            operation_id,
            Some(&request),
            Some(&action),
        )?;
        self.timer = next;
        self.timer_error = None;
        self.timer_snapshot()
    }

    fn persist_timer(
        &self,
        engine: &TimerEngine,
        event: Option<&str>,
        operation_id: &str,
        request: Option<&str>,
        action: Option<&TimerAction>,
    ) -> Result<(), AppError> {
        let snapshot = &engine.snapshot;
        let json = serde_json::to_string(snapshot)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        let transaction = self.connection.unchecked_transaction()?;
        let device = Self::ensure_device_id(&transaction)?;
        if let Some(session) = &snapshot.session {
            let task = &session.task;
            let state = if session.end_reason.as_deref() == Some("cancelled") {
                "cancelled"
            } else if session.end_reason.is_some() {
                "finished"
            } else {
                &snapshot.state
            };
            transaction.execute("INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,planned_start_snapshot,planned_end_snapshot,all_day_start_snapshot,all_day_end_snapshot,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms,revision,focus_target_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19) ON CONFLICT(session_id) DO UPDATE SET state=excluded.state,ended_at=excluded.ended_at,end_reason=excluded.end_reason,last_checkpoint_at=excluded.last_checkpoint_at,confirmed_active_ms=excluded.confirmed_active_ms,revision=excluded.revision",
                params![session.id,task.task_id,device,state,task.title,task.expected_outcome,task.target_ms,task.planned_start_utc,task.planned_end_utc,task.all_day_start_date,task.all_day_end_date,task.time_zone,session.started_at,session.ended_at,session.end_reason,if snapshot.state == "recovery_required" {snapshot.recovery.as_ref().map(|r|r.from_utc).unwrap_or(engine.last_utc)}else{engine.last_utc},session.active_ms,snapshot.revision,session.target_ms])?;
            if matches!(action, Some(TimerAction::Start { .. })) && !task.description.is_empty() {
                transaction.execute(
                    "INSERT INTO settings(key,value) VALUES(?1,?2)",
                    params![
                        format!("session_description:{}", session.id),
                        task.description
                    ],
                )?;
            }
            for (ordinal, segment) in session.segments.iter().enumerate() {
                transaction.execute("INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid,recovery_reason) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(segment_id) DO UPDATE SET ended_at_utc=excluded.ended_at_utc,active_ms=excluded.active_ms,valid=excluded.valid,recovery_reason=excluded.recovery_reason",
                    params![segment.id,session.id,ordinal as i64,segment.started_at,segment.ended_at,segment.active_ms,state != "cancelled",segment.recovery_reason])?;
            }
        }
        transaction.execute("INSERT INTO settings(key,value) VALUES('timer_snapshot',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [&json])?;
        if let Some(request) = request {
            transaction.execute(
                "INSERT INTO timer_operations(operation_id,request) VALUES(?1,?2)",
                params![operation_id, request],
            )?;
        }
        if let Some(event) = event {
            let session = snapshot.session.as_ref();
            let timestamp = chrono::DateTime::from_timestamp_millis(engine.last_utc)
                .ok_or_else(|| AppError::new("time", "系统时间超出范围"))?
                .to_rfc3339();
            let mut event_payload = serde_json::to_value(snapshot)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;
            if let Some(map) = event_payload.as_object_mut() {
                if event == "focus_paused" {
                    let (code, text) = match action {
                        Some(TimerAction::Pause {
                            reason_code,
                            reason_text,
                        }) => (
                            reason_code.as_deref().unwrap_or("unknown"),
                            reason_text
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty()),
                        ),
                        _ => ("unknown", None),
                    };
                    map.insert(
                        "pause_reason".into(),
                        serde_json::json!({
                            "code": code,
                            "text": text,
                            "is_user_statement": true,
                        }),
                    );
                }
                if event == "session_cancelled" {
                    map.insert("excluded_from_focus_totals".into(), serde_json::json!(true));
                }
                if matches!(event, "break_started" | "break_ended" | "break_skipped") {
                    map.insert("break_id".into(), serde_json::json!(snapshot.break_id));
                    map.insert(
                        "source_session_id".into(),
                        serde_json::json!(session.map(|s| &s.id)),
                    );
                }
            }
            let payload_str = serde_json::to_string(&event_payload)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;
            let origin = if matches!(
                event,
                "recovery_required" | "recovery_resolved" | "duration_corrected"
            ) {
                "recovery"
            } else {
                "local"
            };
            Self::append_event(
                &transaction,
                NewEvent {
                    operation_id,
                    event_index: 0,
                    event_type: event,
                    task_id: session.map(|s| s.task.task_id.as_str()),
                    session_id: session.map(|s| s.id.as_str()),
                    segment_id: session
                        .and_then(|s| s.segments.last())
                        .map(|s| s.id.as_str()),
                    occurred_at: &timestamp,
                    display_time_zone: session.map(|s| s.task.time_zone.as_str()).unwrap_or("UTC"),
                    origin,
                    actor: if request.is_some() { "user" } else { "system" },
                    payload: &payload_str,
                },
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
