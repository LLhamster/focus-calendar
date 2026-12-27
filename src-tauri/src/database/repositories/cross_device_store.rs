use super::*;
use crate::cross_device::{
    complete_session_ids, detect_cross_device_overlaps, segment_event_id, CrossDeviceSummary,
    SegmentRecord, SyncAnomaly, TaskStateRecord,
};
use crate::google_sync::GoogleCalendar;
use std::collections::BTreeMap;

impl TaskRepository {
    pub fn local_device_id(&self) -> Result<String, AppError> {
        Self::ensure_device_id(&self.connection)
    }

    pub fn find_task_including_deleted(&self, task_id: &str) -> Result<Task, AppError> {
        self.connection
            .query_row(
                "SELECT task_id,title,status,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date,local_revision,deleted_at,source_kind,account_id,managed FROM tasks WHERE task_id=?1",
                [task_id],
                Self::read_task,
            )
            .optional()?
            .ok_or_else(|| AppError::new("not_found", "任务不存在"))
    }

    pub fn bind_records_calendar(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        summary: &str,
        time_zone: &str,
    ) -> Result<GoogleCalendar, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE calendars SET records_calendar=0 WHERE account_id=?1",
            [account_id],
        )?;
        tx.execute(
            "INSERT INTO calendars(account_id,calendar_id,summary,role,selected,records_calendar,time_zone) VALUES(?1,?2,?3,'owner',0,1,?4) ON CONFLICT(account_id,calendar_id) DO UPDATE SET summary=excluded.summary,records_calendar=1,time_zone=excluded.time_zone",
            params![account_id, calendar_id, summary, time_zone],
        )?;
        tx.commit()?;
        self.bound_records_calendar(account_id)?
            .ok_or_else(|| AppError::new("not_found", "绑定 Focus Records 日历失败"))
    }

    pub fn bound_records_calendar(
        &self,
        account_id: &str,
    ) -> Result<Option<GoogleCalendar>, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT account_id,calendar_id,summary,role,selected,records_calendar,time_zone FROM calendars WHERE account_id=?1 AND records_calendar=1 LIMIT 1",
                [account_id],
                |r| {
                    Ok(GoogleCalendar {
                        account_id: r.get(0)?,
                        calendar_id: r.get(1)?,
                        summary: r.get(2)?,
                        role: r.get(3)?,
                        selected: r.get::<_, i64>(4)? != 0,
                        records_calendar: r.get::<_, i64>(5)? != 0,
                        time_zone: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn save_records_cursor(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        fingerprint: &str,
        sync_token: Option<&str>,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO sync_cursors(account_id,calendar_id,query_fingerprint,sync_token,generation,last_success_at) VALUES(?1,?2,?3,?4,1,?5) ON CONFLICT(account_id,calendar_id,query_fingerprint) DO UPDATE SET sync_token=COALESCE(excluded.sync_token,sync_cursors.sync_token),last_success_at=excluded.last_success_at",
            params![account_id, calendar_id, fingerprint, sync_token, now],
        )?;
        Ok(())
    }

    pub fn record_anomaly(
        &mut self,
        account_id: &str,
        kind: &str,
        entity_ref: &str,
        detail: &str,
    ) -> Result<String, AppError> {
        let id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO sync_anomalies(anomaly_id,account_id,kind,entity_ref,detail,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, account_id, kind, entity_ref, detail, now],
        )?;
        Ok(id)
    }

    pub fn list_anomalies(&self, account_id: &str) -> Result<Vec<SyncAnomaly>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT anomaly_id,account_id,kind,entity_ref,detail,created_at FROM sync_anomalies WHERE account_id=?1 AND resolved_at IS NULL ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            Ok(SyncAnomaly {
                anomaly_id: r.get(0)?,
                account_id: r.get(1)?,
                kind: r.get(2)?,
                entity_ref: r.get(3)?,
                detail: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn upsert_remote_segment(
        &mut self,
        account_id: &str,
        seg: &SegmentRecord,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO remote_focus_segments(account_id,segment_id,event_id,task_id,session_id,device_id,ordinal,segment_count,active_ms,started_at_utc,ended_at_utc,session_start_utc,session_end_utc,end_reason,target_ms,source_calendar,source_event,payload_hash,deleted,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,0,?19) ON CONFLICT(account_id,segment_id) DO NOTHING",
            params![
                account_id,
                seg.segment_id,
                seg.event_id,
                seg.task_id,
                seg.session_id,
                seg.device_id,
                seg.ordinal,
                seg.segment_count,
                seg.active_ms,
                seg.started_at_utc,
                seg.ended_at_utc,
                seg.session_start_utc,
                seg.session_end_utc,
                seg.end_reason,
                seg.target_ms,
                seg.source_calendar,
                seg.source_event,
                seg.payload_hash,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn mark_remote_segment_deleted_by_event(
        &mut self,
        account_id: &str,
        event_id: &str,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "UPDATE remote_focus_segments SET deleted=1, updated_at=?1 WHERE account_id=?2 AND event_id=?3",
            params![now, account_id, event_id],
        )?;
        self.connection.execute(
            "INSERT INTO tombstones(account_id,entity_key,remote_id,reason,deleted_at,ack_state) VALUES(?1,?2,?3,'remote_segment_deleted',?4,'acked') ON CONFLICT(account_id,entity_key) DO UPDATE SET deleted_at=excluded.deleted_at",
            params![account_id, format!("segment:{event_id}"), event_id, now],
        )?;
        Ok(())
    }

    pub fn list_unsynced_finished_segments(
        &self,
        account_id: &str,
    ) -> Result<Vec<SegmentRecord>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT g.segment_id,s.task_id,s.session_id,s.device_id,g.ordinal,(SELECT count(*) FROM focus_segments g2 WHERE g2.session_id=s.session_id AND g2.valid=1),g.active_ms,g.started_at_utc,COALESCE(g.ended_at_utc,s.ended_at,s.last_checkpoint_at),s.started_at,COALESCE(s.ended_at,s.last_checkpoint_at),COALESCE(s.end_reason,'completed'),s.focus_target_ms,(SELECT calendar_id FROM event_links el WHERE el.account_id=?1 AND el.task_id=s.task_id LIMIT 1),(SELECT event_id FROM event_links el WHERE el.account_id=?1 AND el.task_id=s.task_id LIMIT 1) FROM focus_segments g JOIN focus_sessions s ON s.session_id=g.session_id WHERE s.state='finished' AND g.valid=1 AND g.sync_state='local' ORDER BY s.started_at ASC, g.ordinal ASC",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            let segment_id: String = r.get(0)?;
            Ok(SegmentRecord {
                event_id: segment_event_id(&segment_id),
                segment_id,
                task_id: r.get(1)?,
                session_id: r.get(2)?,
                device_id: r.get(3)?,
                ordinal: r.get(4)?,
                segment_count: r.get(5)?,
                active_ms: r.get(6)?,
                started_at_utc: r.get(7)?,
                ended_at_utc: r.get(8)?,
                session_start_utc: r.get(9)?,
                session_end_utc: r.get(10)?,
                end_reason: r.get(11)?,
                target_ms: r.get(12)?,
                source_calendar: r.get(13)?,
                source_event: r.get(14)?,
                payload_hash: String::new(),
                deleted: false,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn mark_local_segment_synced(
        &mut self,
        account_id: &str,
        seg: &SegmentRecord,
    ) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE focus_segments SET payload_hash=?1, sync_state='synced' WHERE segment_id=?2",
            params![seg.payload_hash, seg.segment_id],
        )?;
        let now = chrono::Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO remote_focus_segments(account_id,segment_id,event_id,task_id,session_id,device_id,ordinal,segment_count,active_ms,started_at_utc,ended_at_utc,session_start_utc,session_end_utc,end_reason,target_ms,source_calendar,source_event,payload_hash,deleted,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,0,?19) ON CONFLICT(account_id,segment_id) DO NOTHING",
            params![
                account_id,
                seg.segment_id,
                seg.event_id,
                seg.task_id,
                seg.session_id,
                seg.device_id,
                seg.ordinal,
                seg.segment_count,
                seg.active_ms,
                seg.started_at_utc,
                seg.ended_at_utc,
                seg.session_start_utc,
                seg.session_end_utc,
                seg.end_reason,
                seg.target_ms,
                seg.source_calendar,
                seg.source_event,
                seg.payload_hash,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_task_state_from_remote(
        &mut self,
        account_id: &str,
        task_id: &str,
        status: &str,
        remote_rev: i64,
        etag: Option<&str>,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT manual_status, state_revision FROM task_states WHERE account_id=?1 AND task_id=?2",
                params![account_id, task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((local_status, local_rev))
                if local_rev == remote_rev && local_status != status =>
            {
                tx.execute(
                    "INSERT INTO conflicts(conflict_id,account_id,entity_key,base_json,local_json,remote_json,field_set,created_at) VALUES(?1,?2,?3,NULL,?4,?5,'task_state',?6)",
                    params![
                        Uuid::new_v4().to_string(),
                        account_id,
                        format!("task:{task_id}"),
                        serde_json::json!({"manual_status": local_status, "revision": local_rev}).to_string(),
                        serde_json::json!({"manual_status": status, "revision": remote_rev}).to_string(),
                        now,
                    ],
                )?;
            }
            Some((_, local_rev)) if local_rev > remote_rev => {
                // Local state is newer; keep local and refresh etag.
                tx.execute(
                    "UPDATE task_states SET etag=?1, updated_at=?2 WHERE account_id=?3 AND task_id=?4",
                    params![etag, now, account_id, task_id],
                )?;
            }
            _ => {
                tx.execute(
                    "INSERT INTO task_states(account_id,task_id,manual_status,state_revision,etag,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(account_id,task_id) DO UPDATE SET manual_status=excluded.manual_status,state_revision=excluded.state_revision,etag=excluded.etag,updated_at=excluded.updated_at",
                    params![account_id, task_id, status, remote_rev, etag, now],
                )?;
                tx.execute(
                    "UPDATE tasks SET status=?1, local_revision=local_revision+1 WHERE task_id=?2 AND status!=?1",
                    params![status, task_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_tasks_for_state_sync(
        &self,
        account_id: &str,
    ) -> Result<Vec<TaskStateRecord>, AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        let mut stmt = self.connection.prepare(
            "SELECT t.task_id,t.status,COALESCE(ts.state_revision,0),ts.etag,t.managed,COALESCE(ts.pending_summary,0),ts.summary_hash,ts.manual_status FROM tasks t LEFT JOIN task_states ts ON ts.account_id=?1 AND ts.task_id=t.task_id WHERE (t.account_id=?1 OR EXISTS(SELECT 1 FROM remote_focus_segments r WHERE r.account_id=?1 AND r.task_id=t.task_id)) AND t.deleted_at IS NULL",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            let task_id: String = r.get(0)?;
            let status: String = r.get(1)?;
            let prev_rev: i64 = r.get(2)?;
            let etag: Option<String> = r.get(3)?;
            let managed: bool = r.get::<_, i64>(4)? != 0;
            let pending_summary: bool = r.get::<_, i64>(5)? != 0;
            let summary_hash: Option<String> = r.get(6)?;
            let prev_status: Option<String> = r.get(7)?;
            let needs_push = prev_status.as_deref() != Some(status.as_str()) || etag.is_none();
            Ok((
                needs_push,
                TaskStateRecord {
                    account_id: account_id.to_owned(),
                    task_id,
                    manual_status: status,
                    state_revision: if needs_push {
                        prev_rev + 1
                    } else {
                        prev_rev.max(1)
                    },
                    etag,
                    managed_writeback: managed,
                    pending_summary,
                    summary_hash,
                    updated_at: now.clone(),
                },
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (needs_push, rec) = row?;
            if needs_push {
                result.push(rec);
            }
        }
        Ok(result)
    }

    pub fn mark_task_state_synced(
        &mut self,
        account_id: &str,
        task_id: &str,
        status: &str,
        revision: i64,
        etag: Option<&str>,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO task_states(account_id,task_id,manual_status,state_revision,etag,updated_at) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(account_id,task_id) DO UPDATE SET manual_status=excluded.manual_status,state_revision=excluded.state_revision,etag=excluded.etag,updated_at=excluded.updated_at",
            params![account_id, task_id, status, revision, etag, now],
        )?;
        Ok(())
    }

    pub fn mark_task_pending_summary(
        &mut self,
        account_id: &str,
        task_id: &str,
        pending: bool,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO task_states(account_id,task_id,manual_status,state_revision,pending_summary,updated_at) VALUES(?1,?2,'open',1,?3,?4) ON CONFLICT(account_id,task_id) DO UPDATE SET pending_summary=excluded.pending_summary,updated_at=excluded.updated_at",
            params![account_id, task_id, if pending { 1 } else { 0 }, now],
        )?;
        Ok(())
    }

    pub fn mark_task_summary_written(
        &mut self,
        account_id: &str,
        task_id: &str,
        summary_hash: &str,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO task_states(account_id,task_id,manual_status,state_revision,pending_summary,summary_hash,updated_at) VALUES(?1,?2,'open',1,0,?3,?4) ON CONFLICT(account_id,task_id) DO UPDATE SET pending_summary=0,summary_hash=excluded.summary_hash,updated_at=excluded.updated_at",
            params![account_id, task_id, summary_hash, now],
        )?;
        Ok(())
    }

    pub fn cross_device_summary(&self, account_id: &str) -> Result<CrossDeviceSummary, AppError> {
        let bound_calendar_id = self
            .bound_records_calendar(account_id)?
            .map(|c| c.calendar_id);
        let mut stmt = self.connection.prepare(
            "SELECT segment_id,event_id,task_id,session_id,device_id,ordinal,segment_count,active_ms,started_at_utc,ended_at_utc,session_start_utc,session_end_utc,end_reason,target_ms,source_calendar,source_event,payload_hash,deleted FROM remote_focus_segments WHERE account_id=?1",
        )?;
        let segments: Vec<SegmentRecord> = stmt
            .query_map([account_id], |r| {
                Ok(SegmentRecord {
                    segment_id: r.get(0)?,
                    event_id: r.get(1)?,
                    task_id: r.get(2)?,
                    session_id: r.get(3)?,
                    device_id: r.get(4)?,
                    ordinal: r.get(5)?,
                    segment_count: r.get(6)?,
                    active_ms: r.get(7)?,
                    started_at_utc: r.get(8)?,
                    ended_at_utc: r.get(9)?,
                    session_start_utc: r.get(10)?,
                    session_end_utc: r.get(11)?,
                    end_reason: r.get(12)?,
                    target_ms: r.get(13)?,
                    source_calendar: r.get(14)?,
                    source_event: r.get(15)?,
                    payload_hash: r.get(16)?,
                    deleted: r.get::<_, i64>(17)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let (complete, incomplete) = complete_session_ids(&segments);
        let complete_segments: Vec<SegmentRecord> = segments
            .into_iter()
            .filter(|s| !s.deleted && complete.contains(&s.session_id))
            .collect();
        let mut task_cloud_totals: BTreeMap<String, i64> = BTreeMap::new();
        let mut total_cloud_active_ms = 0i64;
        for seg in &complete_segments {
            total_cloud_active_ms += seg.active_ms;
            *task_cloud_totals.entry(seg.task_id.clone()).or_default() += seg.active_ms;
        }
        let pending_local_active_ms: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(g.active_ms),0) FROM focus_segments g JOIN focus_sessions s ON s.session_id=g.session_id WHERE s.state='finished' AND g.valid=1 AND g.sync_state='local'",
            [],
            |r| r.get(0),
        )?;
        let overlap_warnings = detect_cross_device_overlaps(&complete_segments);
        let anomalies = self.list_anomalies(account_id)?;

        Ok(CrossDeviceSummary {
            bound_calendar_id,
            complete_sessions_count: complete.len(),
            incomplete_sessions_count: incomplete.len(),
            total_cloud_active_ms,
            pending_local_active_ms,
            task_cloud_totals,
            overlap_warnings,
            anomalies,
        })
    }
}

#[cfg(test)]
mod tests;
