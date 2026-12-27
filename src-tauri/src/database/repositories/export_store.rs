use super::*;
use crate::export::{
    build_and_write_export, ExportEventRecord, ExportRequest, ExportResult, ExportSessionRecord,
    ExportSnapshot,
};
use crate::reports::{day_range, slice_duration, ExecutionNote, HistorySegment};
use std::collections::BTreeSet;
use std::path::Path;

impl TaskRepository {
    pub fn export_zip(&mut self, request: ExportRequest) -> Result<ExportResult, AppError> {
        let export_id = Uuid::new_v4().to_string();
        self.export_zip_with_id(request, &export_id)
    }

    pub(crate) fn export_zip_with_id(
        &mut self,
        request: ExportRequest,
        export_id: &str,
    ) -> Result<ExportResult, AppError> {
        let output_dir = request.output_dir.trim();
        if output_dir.is_empty() {
            return Err(AppError::new("validation", "请选择导出目录"));
        }
        let snapshot = self.read_export_snapshot(&request)?;
        build_and_write_export(
            &snapshot,
            Path::new(output_dir),
            request.overwrite,
            export_id,
        )
    }

    pub(crate) fn read_export_snapshot(
        &mut self,
        request: &ExportRequest,
    ) -> Result<ExportSnapshot, AppError> {
        let (start_ms, _) = day_range(&request.start_date, &request.time_zone)?;
        let (_, end_ms) = day_range(&request.end_date, &request.time_zone)?;
        if end_ms <= start_ms {
            return Err(AppError::new("validation", "结束日期不能早于开始日期"));
        }

        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Deferred)?;

        let device_id: String = tx
            .query_row(
                "SELECT value FROM settings WHERE key='device_id'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "local-device".into());

        if let Some(tid) = request.task_id.as_deref() {
            let exists: Option<String> = tx
                .query_row("SELECT task_id FROM tasks WHERE task_id=?1", [tid], |r| {
                    r.get(0)
                })
                .optional()?;
            if exists.is_none() {
                return Err(AppError::new("not_found", "所选任务不存在"));
            }
        }

        let mut sessions = Vec::new();
        let mut session_ids = BTreeSet::new();
        let mut task_ids = BTreeSet::new();
        if let Some(tid) = request.task_id.as_deref() {
            task_ids.insert(tid.to_owned());
        }

        {
            let mut stmt = tx.prepare(
                "SELECT session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,planned_start_snapshot,planned_end_snapshot,all_day_start_snapshot,all_day_end_snapshot,time_zone_snapshot,started_at,ended_at,end_reason,confirmed_active_ms,last_checkpoint_at FROM focus_sessions WHERE (?1 IS NULL OR task_id=?1) ORDER BY started_at ASC",
            )?;
            let rows = stmt.query_map([request.task_id.as_deref()], |r| {
                Ok((
                    ExportSessionRecord {
                        session_id: r.get(0)?,
                        task_id: r.get(1)?,
                        device_id: r.get(2)?,
                        state: r.get(3)?,
                        title_snapshot: r.get(4)?,
                        expected_outcome_snapshot: r.get(5)?,
                        target_ms_snapshot: r.get(6)?,
                        focus_target_ms: r.get(7)?,
                        planned_start_snapshot: r.get(8)?,
                        planned_end_snapshot: r.get(9)?,
                        all_day_start_snapshot: r.get(10)?,
                        all_day_end_snapshot: r.get(11)?,
                        time_zone_snapshot: r.get(12)?,
                        started_at: r.get(13)?,
                        ended_at: r.get(14)?,
                        end_reason: r.get(15)?,
                        confirmed_active_ms: r.get(16)?,
                        range_effective_ms: 0,
                        excluded_from_focus_totals: false,
                        segments: vec![],
                        active_notes: vec![],
                    },
                    r.get::<_, i64>(17)?,
                ))
            })?;
            for row in rows {
                let (mut session, checkpoint) = row?;
                let mut seg_stmt = tx.prepare(
                    "SELECT segment_id,ordinal,started_at_utc,COALESCE(ended_at_utc,?2),active_ms,valid,recovery_reason FROM focus_segments WHERE session_id=?1 ORDER BY ordinal",
                )?;
                session.segments = seg_stmt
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
                    .any(|s| s.started_at < end_ms && s.ended_at > start_ms)
                    || (session.started_at >= start_ms && session.started_at < end_ms);
                if !intersects {
                    continue;
                }
                session.excluded_from_focus_totals = session.state == "cancelled";
                if !session.excluded_from_focus_totals {
                    for segment in &session.segments {
                        if segment.valid {
                            session.range_effective_ms += slice_duration(
                                segment.started_at,
                                segment.ended_at,
                                segment.active_ms,
                                start_ms,
                                end_ms,
                            );
                        }
                    }
                }
                let mut note_stmt = tx.prepare(
                    "SELECT n.note_id,n.task_id,n.session_id,n.version,n.category,n.content,n.rating,n.created_at,n.supersedes_id FROM execution_notes n WHERE n.session_id=?1 AND NOT EXISTS(SELECT 1 FROM execution_notes child WHERE child.supersedes_id=n.note_id) ORDER BY n.created_at ASC, n.version ASC",
                )?;
                session.active_notes = note_stmt
                    .query_map([&session.session_id], |r| {
                        Ok(ExecutionNote {
                            note_id: r.get(0)?,
                            task_id: r.get(1)?,
                            session_id: r.get(2)?,
                            version: r.get(3)?,
                            category: r.get(4)?,
                            content: r.get(5)?,
                            rating: r.get(6)?,
                            created_at: r.get(7)?,
                            supersedes_id: r.get(8)?,
                            is_active: true,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                session_ids.insert(session.session_id.clone());
                task_ids.insert(session.task_id.clone());
                sessions.push(session);
            }
        }

        let mut events = Vec::new();
        {
            let mut ev_stmt = tx.prepare(
                "SELECT schema_version,event_id,operation_id,event_index,event_type,task_id,session_id,segment_id,device_id,device_sequence,occurred_at,recorded_at,display_time_zone,origin,actor,payload FROM execution_events WHERE (?1 IS NULL OR task_id=?1) ORDER BY device_sequence ASC",
            )?;
            let rows = ev_stmt.query_map([request.task_id.as_deref()], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, String>(13)?,
                    r.get::<_, String>(14)?,
                    r.get::<_, String>(15)?,
                ))
            })?;
            for row in rows {
                let (
                    schema_version,
                    event_id,
                    operation_id,
                    event_index,
                    event_type,
                    task_id,
                    session_id,
                    segment_id,
                    ev_device_id,
                    device_sequence,
                    occurred_at,
                    recorded_at,
                    display_time_zone,
                    origin,
                    actor,
                    payload_str,
                ) = row?;
                let occurred_ms = chrono::DateTime::parse_from_rfc3339(&occurred_at)
                    .map(|dt| dt.timestamp_millis())
                    .unwrap_or(i64::MIN);
                let in_range = occurred_ms >= start_ms && occurred_ms < end_ms;
                let belongs_to_session = session_id
                    .as_deref()
                    .is_some_and(|sid| session_ids.contains(sid));
                if !in_range && !belongs_to_session {
                    continue;
                }
                if in_range {
                    if let Some(tid) = &task_id {
                        task_ids.insert(tid.clone());
                    }
                }
                let payload: serde_json::Value = serde_json::from_str(&payload_str)
                    .map_err(|e| AppError::new("event_data", e.to_string()))?;
                events.push(ExportEventRecord {
                    schema_version,
                    event_id,
                    operation_id,
                    event_index,
                    event_type,
                    task_id,
                    session_id,
                    segment_id,
                    device_id: ev_device_id,
                    device_sequence,
                    occurred_at,
                    recorded_at,
                    display_time_zone,
                    origin,
                    actor,
                    context_only: !in_range,
                    payload,
                });
            }
        }

        let mut tasks = Vec::new();
        for tid in &task_ids {
            let task = tx
                .query_row(
                    "SELECT task_id,title,status,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date,local_revision,deleted_at,source_kind,account_id,managed FROM tasks WHERE task_id=?1",
                    [tid],
                    Self::read_task,
                )
                .optional()?;
            if let Some(task) = task {
                tasks.push(task);
            }
        }

        tx.commit()?;
        Ok(ExportSnapshot {
            device_id,
            start_date: request.start_date.clone(),
            end_date: request.end_date.clone(),
            time_zone: request.time_zone.clone(),
            start_ms,
            end_ms,
            task_id: request.task_id.clone(),
            tasks,
            sessions,
            events,
        })
    }
}

#[cfg(test)]
mod tests;
