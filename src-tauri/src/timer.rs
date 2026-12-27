use crate::tasks::{AppError, Task};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Segment {
    pub id: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub active_ms: i64,
    #[serde(default)]
    pub recovery_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovery {
    pub reason: String,
    pub from_utc: i64,
    pub to_utc: i64,
    pub original_active_ms: i64,
    pub max_credit_ms: i64,
    pub credited_ms: i64,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub task: Task,
    pub target_ms: i64,
    pub active_ms: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimerSnapshot {
    pub state: String,
    pub revision: i64,
    pub session: Option<Session>,
    pub rest_remaining_ms: i64,
    pub completed_cycles: i64,
    pub short_break_ms: i64,
    pub long_break_ms: i64,
    #[serde(default)]
    pub recovery: Option<Recovery>,
    #[serde(default)]
    pub exit_requested: bool,
    #[serde(default)]
    pub break_id: Option<String>,
}

impl Default for TimerSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            revision: 0,
            session: None,
            rest_remaining_ms: 0,
            completed_cycles: 0,
            short_break_ms: 300_000,
            long_break_ms: 900_000,
            recovery: None,
            exit_requested: false,
            break_id: None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TimerAction {
    ResolveRecovery {
        add_ms: i64,
        continue_focus: bool,
    },
    Exit {
        finish: bool,
    },
    CancelExit,
    Start {
        task_id: String,
        focus_ms: i64,
        short_break_ms: i64,
        long_break_ms: i64,
    },
    Pause {
        #[serde(default)]
        reason_code: Option<String>,
        #[serde(default)]
        reason_text: Option<String>,
    },
    Resume,
    Finish,
    Cancel,
    StartBreak,
    SkipBreak,
    Dismiss,
}

#[derive(Clone)]
pub struct TimerEngine {
    pub snapshot: TimerSnapshot,
    pub last_mono: u64,
    pub last_utc: i64,
}

impl TimerEngine {
    pub fn new(snapshot: TimerSnapshot, mono: u64, utc: i64) -> Self {
        Self {
            snapshot,
            last_mono: mono,
            last_utc: utc,
        }
    }

    pub fn recover_at(&mut self, reason: &str, detected_at: i64) -> Option<&'static str> {
        if self.snapshot.state == "focusing" {
            self.close_segment(self.last_utc);
            let session = self
                .snapshot
                .session
                .as_ref()
                .expect("focusing has session");
            self.snapshot.recovery = Some(Recovery {
                reason: reason.into(),
                from_utc: self.last_utc,
                to_utc: detected_at,
                original_active_ms: session.active_ms,
                max_credit_ms: if reason == "suspend" {
                    0
                } else {
                    detected_at
                        .saturating_sub(self.last_utc)
                        .clamp(0, 5000)
                        .min(session.target_ms - session.active_ms)
                },
                credited_ms: 0,
                resolved: false,
            });
            self.last_utc = detected_at;
            self.snapshot.state = "recovery_required".into();
            self.snapshot.revision += 1;
            Some("recovery_required")
        } else if self.snapshot.state == "resting" {
            self.snapshot.state = "idle".into();
            self.snapshot.rest_remaining_ms = 0;
            self.snapshot.revision += 1;
            Some("break_skipped")
        } else {
            None
        }
    }

    fn close_segment(&mut self, utc: i64) {
        if let Some(segment) = self
            .snapshot
            .session
            .as_mut()
            .and_then(|s| s.segments.last_mut())
        {
            if segment.ended_at.is_none() {
                segment.ended_at = Some(utc.max(segment.started_at));
            }
        }
    }

    pub fn tick(&mut self, mono: u64, utc: i64) -> Option<&'static str> {
        let elapsed = mono.saturating_sub(self.last_mono).min(i64::MAX as u64) as i64;
        let event = if self.snapshot.state == "focusing"
            && (elapsed > 15_000
                || (utc.saturating_sub(self.last_utc).saturating_sub(elapsed)).unsigned_abs()
                    > 15_000)
        {
            self.recover_at("time_discontinuity", utc)
        } else if self.snapshot.state == "focusing" {
            let session = self
                .snapshot
                .session
                .as_mut()
                .expect("focusing has a session");
            let effective = elapsed.min(session.target_ms - session.active_ms);
            session.active_ms += effective;
            if let Some(segment) = session.segments.last_mut() {
                segment.active_ms += effective;
            }
            if session.active_ms == session.target_ms {
                let boundary = utc.saturating_sub(elapsed - effective);
                session.ended_at = Some(boundary);
                session.end_reason = Some("completed".into());
                self.close_segment(boundary);
                self.snapshot.state = "finished".into();
                self.snapshot.completed_cycles += 1;
                self.snapshot.revision += 1;
                Some("session_ended")
            } else {
                None
            }
        } else if self.snapshot.state == "resting" {
            self.snapshot.rest_remaining_ms = (self.snapshot.rest_remaining_ms - elapsed).max(0);
            if self.snapshot.rest_remaining_ms == 0 {
                self.snapshot.state = "idle".into();
                self.snapshot.revision += 1;
                Some("break_ended")
            } else {
                None
            }
        } else {
            None
        };
        self.last_mono = mono;
        self.last_utc = utc;
        event
    }

    pub fn apply(
        &mut self,
        action: &TimerAction,
        task: Option<Task>,
        mono: u64,
        utc: i64,
    ) -> Result<&'static str, AppError> {
        let state = self.snapshot.state.as_str();
        let event = match action {
            TimerAction::ResolveRecovery {
                add_ms,
                continue_focus,
            } if state == "recovery_required" => {
                let recovery =
                    self.snapshot.recovery.as_mut().ok_or_else(|| {
                        AppError::new("recovery", "恢复信息缺失，请保留数据并重启")
                    })?;
                if recovery.resolved || *add_ms < 0 || *add_ms > recovery.max_credit_ms {
                    return Err(AppError::new(
                        "validation",
                        "补计不得超过已展示的待确认上限",
                    ));
                }
                let session = self
                    .snapshot
                    .session
                    .as_mut()
                    .expect("recovery has session");
                if *add_ms > 0 {
                    session.segments.push(Segment {
                        id: Uuid::new_v4().to_string(),
                        started_at: recovery.from_utc,
                        ended_at: Some(recovery.from_utc.saturating_add(*add_ms)),
                        active_ms: *add_ms,
                        recovery_reason: Some("user_confirmed".into()),
                    });
                    session.active_ms += *add_ms;
                }
                recovery.credited_ms = *add_ms;
                recovery.resolved = true;
                self.snapshot.state = "paused".into();
                if session.active_ms == session.target_ms {
                    session.ended_at = Some(recovery.from_utc.saturating_add(*add_ms));
                    session.end_reason = Some("completed".into());
                    self.snapshot.completed_cycles += 1;
                    self.snapshot.state = "finished".into();
                } else if *continue_focus {
                    session.segments.push(Segment {
                        id: Uuid::new_v4().to_string(),
                        started_at: utc,
                        ended_at: None,
                        active_ms: 0,
                        recovery_reason: None,
                    });
                    self.snapshot.state = "focusing".into();
                }
                if *add_ms > 0 {
                    "duration_corrected"
                } else {
                    "recovery_resolved"
                }
            }
            TimerAction::CancelExit if self.snapshot.exit_requested => {
                self.snapshot.exit_requested = false;
                "exit_cancelled"
            }
            TimerAction::Exit { finish } if self.snapshot.exit_requested => {
                if *finish && matches!(state, "paused" | "recovery_required") {
                    if let Some(recovery) = self.snapshot.recovery.as_mut() {
                        recovery.resolved = true;
                    }
                    let session = self.snapshot.session.as_mut().expect("active has session");
                    session.ended_at = Some(utc);
                    session.end_reason = Some("early_end".into());
                    self.snapshot.state = "finished".into();
                }
                self.snapshot.exit_requested = false;
                "exit_confirmed"
            }
            TimerAction::Start {
                focus_ms,
                short_break_ms,
                long_break_ms,
                ..
            } if state == "idle" => {
                for duration in [focus_ms, short_break_ms, long_break_ms] {
                    if !(1..=86_400_000).contains(duration) {
                        return Err(AppError::new(
                            "validation",
                            "周期时长须大于 0 且不超过 24 小时",
                        ));
                    }
                }
                let task = task.ok_or_else(|| AppError::new("not_found", "任务不存在"))?;
                if task.status != "open" {
                    return Err(AppError::new("validation", "请先重新打开任务再开始专注"));
                }
                self.snapshot.session = Some(Session {
                    id: Uuid::new_v4().to_string(),
                    task,
                    target_ms: *focus_ms,
                    active_ms: 0,
                    started_at: utc,
                    ended_at: None,
                    end_reason: None,
                    segments: vec![Segment {
                        id: Uuid::new_v4().to_string(),
                        started_at: utc,
                        ended_at: None,
                        active_ms: 0,
                        recovery_reason: None,
                    }],
                });
                self.snapshot.short_break_ms = *short_break_ms;
                self.snapshot.long_break_ms = *long_break_ms;
                self.snapshot.state = "focusing".into();
                self.snapshot.recovery = None;
                self.snapshot.break_id = None;
                "session_started"
            }
            TimerAction::Pause {
                reason_code,
                reason_text,
            } if state == "focusing" => {
                if let Some(code) = reason_code {
                    if !matches!(
                        code.as_str(),
                        "unknown"
                            | "planned_break"
                            | "external_interruption"
                            | "task_difficulty"
                            | "voluntary_switch"
                            | "other"
                    ) {
                        return Err(AppError::new("validation", "暂停原因选项无效"));
                    }
                }
                if let Some(text) = reason_text {
                    if text.trim().chars().count() > 500 {
                        return Err(AppError::new("validation", "暂停说明不能超过 500 个字符"));
                    }
                }
                self.close_segment(utc);
                self.snapshot.state = "paused".into();
                "focus_paused"
            }
            TimerAction::Resume if state == "paused" => {
                self.snapshot
                    .session
                    .as_mut()
                    .expect("paused has session")
                    .segments
                    .push(Segment {
                        id: Uuid::new_v4().to_string(),
                        started_at: utc,
                        ended_at: None,
                        active_ms: 0,
                        recovery_reason: None,
                    });
                self.snapshot.state = "focusing".into();
                "focus_resumed"
            }
            TimerAction::Finish | TimerAction::Cancel
                if matches!(state, "focusing" | "paused" | "recovery_required") =>
            {
                self.close_segment(utc);
                if let Some(recovery) = self.snapshot.recovery.as_mut() {
                    recovery.resolved = true;
                }
                let cancelled = matches!(action, TimerAction::Cancel);
                let session = self.snapshot.session.as_mut().expect("active has session");
                session.ended_at = Some(utc);
                session.end_reason = Some(if cancelled { "cancelled" } else { "early_end" }.into());
                self.snapshot.state = if cancelled { "cancelled" } else { "finished" }.into();
                if cancelled {
                    "session_cancelled"
                } else {
                    "session_ended"
                }
            }
            TimerAction::StartBreak if state == "finished" => {
                self.snapshot.state = "resting".into();
                self.snapshot.break_id = Some(Uuid::new_v4().to_string());
                self.snapshot.rest_remaining_ms = if self
                    .snapshot
                    .session
                    .as_ref()
                    .and_then(|s| s.end_reason.as_deref())
                    == Some("completed")
                    && self.snapshot.completed_cycles > 0
                    && self.snapshot.completed_cycles % 4 == 0
                {
                    self.snapshot.long_break_ms
                } else {
                    self.snapshot.short_break_ms
                };
                "break_started"
            }
            TimerAction::SkipBreak if state == "resting" => {
                self.snapshot.state = "idle".into();
                self.snapshot.rest_remaining_ms = 0;
                "break_skipped"
            }
            TimerAction::Dismiss if state == "finished" || state == "cancelled" => {
                self.snapshot.state = "idle".into();
                "session_dismissed"
            }
            _ => {
                return Err(AppError::new(
                    "invalid_transition",
                    "当前状态不允许此操作，请刷新计时状态",
                ))
            }
        };
        self.snapshot.revision += 1;
        self.last_mono = mono;
        self.last_utc = utc;
        Ok(event)
    }
}

#[cfg(test)]
mod tests;
