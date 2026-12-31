use super::*;
use crate::auth::{GoogleAccount, SCOPE_EVENTS_OWNED_RW};
use crate::google_sync::{
    custom_google_event_id, deterministic_task_id, GoogleCalendar, GoogleEvent, OutboxEntry,
    OutboxPlanPayload, PlanFields, SyncConflict, SyncStatusSummary,
};

pub(crate) struct EventLinkRecord {
    pub calendar_id: String,
    pub event_id: String,
    pub etag: Option<String>,
    pub remote_snapshot: Option<String>,
    pub base_snapshot: Option<String>,
}

impl TaskRepository {
    pub fn upsert_calendars(
        &mut self,
        account_id: &str,
        calendars: &[GoogleCalendar],
    ) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for cal in calendars {
            tx.execute(
                "INSERT INTO calendars(account_id,calendar_id,summary,role,selected,records_calendar,time_zone) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(account_id,calendar_id) DO UPDATE SET summary=excluded.summary,role=excluded.role,time_zone=excluded.time_zone",
                params![
                    account_id,
                    cal.calendar_id,
                    cal.summary,
                    cal.role,
                    if cal.selected { 1 } else { 0 },
                    if cal.records_calendar { 1 } else { 0 },
                    cal.time_zone,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_calendars(&self, account_id: &str) -> Result<Vec<GoogleCalendar>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT account_id,calendar_id,summary,role,selected,records_calendar,time_zone FROM calendars WHERE account_id=?1 ORDER BY summary ASC, calendar_id ASC",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            Ok(GoogleCalendar {
                account_id: r.get(0)?,
                calendar_id: r.get(1)?,
                summary: r.get(2)?,
                role: r.get(3)?,
                selected: r.get::<_, i64>(4)? != 0,
                records_calendar: r.get::<_, i64>(5)? != 0,
                time_zone: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn set_calendar_selected(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        selected: bool,
    ) -> Result<GoogleCalendar, AppError> {
        let changed = self.connection.execute(
            "UPDATE calendars SET selected=?1 WHERE account_id=?2 AND calendar_id=?3 AND role='owner'",
            params![if selected { 1 } else { 0 }, account_id, calendar_id],
        )?;
        if changed == 0 {
            return Err(AppError::new("not_found", "未找到可选择的自有日历"));
        }
        self.list_calendars(account_id)?
            .into_iter()
            .find(|c| c.calendar_id == calendar_id)
            .ok_or_else(|| AppError::new("not_found", "日历不存在"))
    }

    pub fn get_sync_cursor(
        &self,
        account_id: &str,
        calendar_id: &str,
        fingerprint: &str,
    ) -> Result<Option<String>, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT sync_token FROM sync_cursors WHERE account_id=?1 AND calendar_id=?2 AND query_fingerprint=?3",
                params![account_id, calendar_id, fingerprint],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn reset_sync_cursor_for_410(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        fingerprint: &str,
    ) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE sync_cursors SET sync_token=NULL, generation=generation+1 WHERE account_id=?1 AND calendar_id=?2 AND query_fingerprint=?3",
            params![account_id, calendar_id, fingerprint],
        )?;
        Ok(())
    }

    pub fn apply_remote_pull_batch(
        &mut self,
        account: &GoogleAccount,
        calendar: &GoogleCalendar,
        events: &[GoogleEvent],
        next_sync_token: Option<&str>,
        fingerprint: &str,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        for event in events {
            if event.id.trim().is_empty() {
                continue;
            }
            // Skip recurring master templates from direct task creation; instances come from 30d window.
            if event.is_recurring_master() && event.status.as_deref() != Some("cancelled") {
                continue;
            }
            let existing_link: Option<(String, Option<String>)> = tx
                .query_row(
                    "SELECT task_id, base_snapshot FROM event_links WHERE account_id=?1 AND calendar_id=?2 AND event_id=?3",
                    params![account.account_id, calendar.calendar_id, event.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;

            if event.status.as_deref() == Some("cancelled") {
                if let Some((task_id, base_snap)) = existing_link {
                    let entity_key = format!("task:{task_id}");
                    let has_pending_local: i64 = tx.query_row(
                        "SELECT count(*) FROM outbox WHERE account_id=?1 AND entity_key=?2 AND state IN ('pending','in_flight')",
                        params![account.account_id, entity_key],
                        |r| r.get(0),
                    )?;
                    if has_pending_local > 0 {
                        let local_task = Self::find(&tx, &task_id).ok();
                        let local_json = local_task.as_ref().map(|t| {
                            serde_json::to_string(&PlanFields::from_task(t)).unwrap_or_default()
                        });
                        tx.execute(
                            "INSERT INTO conflicts(conflict_id,account_id,entity_key,base_json,local_json,remote_json,field_set,created_at) VALUES(?1,?2,?3,?4,?5,NULL,'remote_deleted',?6)",
                            params![
                                Uuid::new_v4().to_string(),
                                account.account_id,
                                entity_key,
                                base_snap,
                                local_json,
                                now
                            ],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE tasks SET deleted_at=?1,local_revision=local_revision+1 WHERE task_id=?2 AND deleted_at IS NULL",
                            params![now_ms, task_id],
                        )?;
                        tx.execute(
                            "INSERT INTO tombstones(account_id,entity_key,remote_id,reason,deleted_at,ack_state) VALUES(?1,?2,?3,'remote_cancelled',?4,'acked') ON CONFLICT(account_id,entity_key) DO UPDATE SET deleted_at=excluded.deleted_at,ack_state='acked'",
                            params![account.account_id, entity_key, event.id, now],
                        )?;
                    }
                }
                continue;
            }

            let fields = PlanFields::from_google_event(event, &calendar.time_zone);
            let managed = if event.is_readonly_plan() { 0 } else { 1 };
            let remote_json = serde_json::to_string(event)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;
            let base_json = serde_json::to_string(&fields)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;

            if let Some((task_id, _)) = existing_link {
                let entity_key = format!("task:{task_id}");
                let has_pending_local: i64 = tx.query_row(
                    "SELECT count(*) FROM outbox WHERE account_id=?1 AND entity_key=?2 AND state IN ('pending','in_flight')",
                    params![account.account_id, entity_key],
                    |r| r.get(0),
                )?;
                if has_pending_local == 0 {
                    tx.execute(
                        "UPDATE tasks SET title=?1,expected_outcome=?2,time_zone=?3,planned_start_utc=?4,planned_end_utc=?5,all_day_start_date=?6,all_day_end_date=?7,managed=?8,deleted_at=NULL,local_revision=local_revision+1 WHERE task_id=?9",
                        params![
                            fields.title,
                            fields.expected_outcome,
                            fields.time_zone,
                            fields.planned_start_utc,
                            fields.planned_end_utc,
                            fields.all_day_start_date,
                            fields.all_day_end_date,
                            managed,
                            task_id,
                        ],
                    )?;
                    tx.execute(
                        "UPDATE event_links SET etag=?1,remote_snapshot=?2,base_snapshot=?3 WHERE account_id=?4 AND calendar_id=?5 AND event_id=?6",
                        params![
                            event.etag,
                            remote_json,
                            base_json,
                            account.account_id,
                            calendar.calendar_id,
                            event.id,
                        ],
                    )?;
                    let payload = serde_json::json!({ "calendar_id": &calendar.calendar_id, "event_id": &event.id, "after": &fields }).to_string();
                    Self::append_event(
                        &tx,
                        NewEvent {
                            operation_id: &Uuid::new_v4().to_string(),
                            event_index: 0,
                            event_type: "plan_changed",
                            task_id: Some(&task_id),
                            session_id: None,
                            segment_id: None,
                            occurred_at: &now,
                            display_time_zone: &fields.time_zone,
                            origin: "remote_sync",
                            actor: "sync",
                            payload: &payload,
                        },
                    )?;
                } else {
                    // Do not overwrite uncommitted local overlay; only refresh remote snapshot & etag.
                    tx.execute(
                        "UPDATE event_links SET etag=?1,remote_snapshot=?2 WHERE account_id=?3 AND calendar_id=?4 AND event_id=?5",
                        params![
                            event.etag,
                            remote_json,
                            account.account_id,
                            calendar.calendar_id,
                            event.id,
                        ],
                    )?;
                }
            } else {
                // Determine stable task_id: respect valid app fc_task_id unless already bound to another event (duplicated event forks).
                let candidate_id = event
                    .fc_task_id()
                    .filter(|id| Uuid::parse_str(id).is_ok())
                    .map(str::to_owned);
                let task_id = if let Some(cid) = candidate_id {
                    let already_used: i64 = tx.query_row(
                        "SELECT count(*) FROM event_links WHERE task_id=?1",
                        [&cid],
                        |r| r.get(0),
                    )?;
                    if already_used == 0 {
                        cid
                    } else {
                        deterministic_task_id(&account.google_sub, &calendar.calendar_id, &event.id)
                    }
                } else {
                    deterministic_task_id(&account.google_sub, &calendar.calendar_id, &event.id)
                };
                tx.execute(
                    "INSERT OR IGNORE INTO tasks(task_id,title,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date,source_kind,account_id,managed) VALUES(?1,?2,1500000,?3,?4,?5,?6,?7,?8,'google_calendar',?9,?10)",
                    params![
                        task_id,
                        fields.title,
                        fields.expected_outcome,
                        fields.time_zone,
                        fields.planned_start_utc,
                        fields.planned_end_utc,
                        fields.all_day_start_date,
                        fields.all_day_end_date,
                        account.account_id,
                        managed,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO event_links(account_id,calendar_id,event_id,task_id,recurring_event_id,original_start_key,etag,remote_snapshot,base_snapshot) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        account.account_id,
                        calendar.calendar_id,
                        event.id,
                        task_id,
                        event.recurring_event_id,
                        event.original_start_key(),
                        event.etag,
                        remote_json,
                        base_json,
                    ],
                )?;
                let payload = serde_json::json!({ "calendar_id": &calendar.calendar_id, "event_id": &event.id, "after": &fields }).to_string();
                Self::append_event(
                    &tx,
                    NewEvent {
                        operation_id: &Uuid::new_v4().to_string(),
                        event_index: 0,
                        event_type: "task_created",
                        task_id: Some(&task_id),
                        session_id: None,
                        segment_id: None,
                        occurred_at: &now,
                        display_time_zone: &fields.time_zone,
                        origin: "remote_sync",
                        actor: "sync",
                        payload: &payload,
                    },
                )?;
            }
        }

        tx.execute(
            "INSERT INTO sync_cursors(account_id,calendar_id,query_fingerprint,sync_token,generation,last_success_at) VALUES(?1,?2,?3,?4,1,?5) ON CONFLICT(account_id,calendar_id,query_fingerprint) DO UPDATE SET sync_token=COALESCE(excluded.sync_token,sync_cursors.sync_token),last_success_at=excluded.last_success_at",
            params![
                account.account_id,
                calendar.calendar_id,
                fingerprint,
                next_sync_token,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn apply_recurring_instances(
        &mut self,
        account: &GoogleAccount,
        calendar: &GoogleCalendar,
        instances: &[GoogleEvent],
    ) -> Result<(), AppError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for instance in instances {
            let Some(rec_id) = instance.recurring_event_id.as_deref() else {
                continue;
            };
            let orig_key = instance
                .original_start_key()
                .unwrap_or_else(|| instance.id.clone());
            let identity_key = format!("rec:{rec_id}:{orig_key}");
            let task_id =
                deterministic_task_id(&account.google_sub, &calendar.calendar_id, &identity_key);
            if instance.status.as_deref() == Some("cancelled") {
                tx.execute(
                    "UPDATE tasks SET deleted_at=?1,local_revision=local_revision+1 WHERE task_id=?2 AND deleted_at IS NULL",
                    params![now_ms, task_id],
                )?;
                continue;
            }
            let fields = PlanFields::from_google_event(instance, &calendar.time_zone);
            let remote_json = serde_json::to_string(instance)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;
            let base_json = serde_json::to_string(&fields)
                .map_err(|e| AppError::new("serialization", e.to_string()))?;
            tx.execute(
                "INSERT INTO tasks(task_id,title,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date,source_kind,account_id,managed) VALUES(?1,?2,1500000,?3,?4,?5,?6,?7,?8,'google_calendar',?9,0) ON CONFLICT(task_id) DO UPDATE SET title=excluded.title,expected_outcome=excluded.expected_outcome,time_zone=excluded.time_zone,planned_start_utc=excluded.planned_start_utc,planned_end_utc=excluded.planned_end_utc,all_day_start_date=excluded.all_day_start_date,all_day_end_date=excluded.all_day_end_date,managed=0,deleted_at=NULL",
                params![
                    task_id,
                    fields.title,
                    fields.expected_outcome,
                    fields.time_zone,
                    fields.planned_start_utc,
                    fields.planned_end_utc,
                    fields.all_day_start_date,
                    fields.all_day_end_date,
                    account.account_id,
                ],
            )?;
            tx.execute(
                "INSERT INTO event_links(account_id,calendar_id,event_id,task_id,recurring_event_id,original_start_key,etag,remote_snapshot,base_snapshot) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(account_id,calendar_id,event_id) DO UPDATE SET etag=excluded.etag,remote_snapshot=excluded.remote_snapshot,base_snapshot=excluded.base_snapshot",
                params![
                    account.account_id,
                    calendar.calendar_id,
                    instance.id,
                    task_id,
                    rec_id,
                    orig_key,
                    instance.etag,
                    remote_json,
                    base_json,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn verify_write_allowed(
        &self,
        account_id: &str,
        calendar_id: &str,
    ) -> Result<GoogleAccount, AppError> {
        let account = self.account_by_id(account_id)?;
        if account.status != "connected" {
            return Err(AppError::new(
                "reauth_required",
                "Google 账号未处于已连接状态，无法写入日历",
            ));
        }
        if !account
            .granted_scopes
            .iter()
            .any(|s| s == SCOPE_EVENTS_OWNED_RW)
        {
            return Err(AppError::new(
                "insufficient_scope",
                "当前仅授权只读权限，请先在设置中升级为双向读写权限",
            ));
        }
        let cal = self
            .list_calendars(account_id)?
            .into_iter()
            .find(|c| c.calendar_id == calendar_id && c.selected && c.role == "owner");
        if cal.is_none() {
            return Err(AppError::new(
                "forbidden_calendar",
                "目标日历未勾选或非当前用户拥有的日历，已拒绝写入",
            ));
        }
        Ok(account)
    }

    pub fn enqueue_google_task_create(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        input: TaskInput,
    ) -> Result<Task, AppError> {
        self.verify_write_allowed(account_id, calendar_id)?;
        let input = input.validate()?;
        if input.planned_start_utc.is_none() && input.all_day_start_date.is_none() {
            return Err(AppError::new(
                "validation",
                "发布到 Google Calendar 的计划必须包含定时或全天日期区间",
            ));
        }
        let task_id = Uuid::new_v4().to_string();
        let event_id = custom_google_event_id(&task_id);
        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO tasks(task_id,title,target_ms,expected_outcome,time_zone,planned_start_utc,planned_end_utc,all_day_start_date,all_day_end_date,source_kind,account_id,managed) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'google_calendar',?10,1)",
            params![
                task_id,
                input.title,
                input.target_ms,
                input.expected_outcome,
                input.time_zone,
                input.planned_start_utc,
                input.planned_end_utc,
                input.all_day_start_date,
                input.all_day_end_date,
                account_id,
            ],
        )?;
        Self::save_description(&tx, &task_id, &input.description)?;
        let task = Self::find(&tx, &task_id)?;
        let fields = PlanFields::from_task(&task);
        let base_json = serde_json::to_string(&fields)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        tx.execute(
            "INSERT INTO event_links(account_id,calendar_id,event_id,task_id,base_snapshot) VALUES(?1,?2,?3,?4,?5)",
            params![account_id, calendar_id, event_id, task_id, base_json],
        )?;
        let outbox_payload = serde_json::to_string(&OutboxPlanPayload {
            task_id: task_id.clone(),
            calendar_id: calendar_id.to_owned(),
            event_id,
            fields,
        })
        .map_err(|e| AppError::new("serialization", e.to_string()))?;
        tx.execute(
            "INSERT INTO outbox(operation_id,account_id,entity_key,operation_kind,payload,state,created_at) VALUES(?1,?2,?3,'insert',?4,'pending',?5)",
            params![
                operation_id,
                account_id,
                format!("task:{task_id}"),
                outbox_payload,
                now,
            ],
        )?;
        let ev_payload = serde_json::json!({ "after": &task }).to_string();
        Self::append_event(
            &tx,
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
                payload: &ev_payload,
            },
        )?;
        tx.commit()?;
        Ok(task)
    }

    pub fn enqueue_google_task_update(
        &mut self,
        task_id: &str,
        revision: i64,
        input: TaskInput,
    ) -> Result<Task, AppError> {
        let input = input.validate()?;
        let existing = Self::find(&self.connection, task_id)?;
        let account_id = existing
            .account_id
            .clone()
            .ok_or_else(|| AppError::new("validation", "该任务为纯本地任务"))?;
        if !existing.managed {
            return Err(AppError::new(
                "forbidden_event_type",
                "会议类或重复事件实例首轮只读，禁止修改其日历计划",
            ));
        }
        let link = self
            .event_link_by_task(&account_id, task_id)?
            .ok_or_else(|| AppError::new("not_found", "未找到对应的 Google 日历事件关联"))?;
        self.verify_write_allowed(&account_id, &link.calendar_id)?;
        if let Some(ref snap) = link.remote_snapshot {
            if let Ok(ev) = serde_json::from_str::<GoogleEvent>(snap) {
                if ev.is_readonly_plan() {
                    return Err(AppError::new(
                        "forbidden_event_type",
                        "会议类或重复事件不允许通过应用修改",
                    ));
                }
            }
        }

        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = Self::check_revision(&tx, task_id, revision)?;
        tx.execute(
            "UPDATE tasks SET title=?1,target_ms=?2,expected_outcome=?3,time_zone=?4,planned_start_utc=?5,planned_end_utc=?6,all_day_start_date=?7,all_day_end_date=?8,local_revision=local_revision+1 WHERE task_id=?9",
            params![
                input.title,
                input.target_ms,
                input.expected_outcome,
                input.time_zone,
                input.planned_start_utc,
                input.planned_end_utc,
                input.all_day_start_date,
                input.all_day_end_date,
                task_id,
            ],
        )?;
        Self::save_description(&tx, task_id, &input.description)?;
        let after = Self::find(&tx, task_id)?;
        let entity_key = format!("task:{task_id}");
        let outbox_payload = serde_json::to_string(&OutboxPlanPayload {
            task_id: task_id.to_owned(),
            calendar_id: link.calendar_id.clone(),
            event_id: link.event_id.clone(),
            fields: PlanFields::from_task(&after),
        })
        .map_err(|e| AppError::new("serialization", e.to_string()))?;

        // Coalesce pending insert or patch for the same entity.
        let pending_existing: Option<(String, String)> = tx
            .query_row(
                "SELECT operation_id, operation_kind FROM outbox WHERE account_id=?1 AND entity_key=?2 AND state='pending' ORDER BY rowid DESC LIMIT 1",
                params![account_id, entity_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match pending_existing {
            Some((op_id, kind)) if kind == "insert" || kind == "patch" => {
                tx.execute(
                    "UPDATE outbox SET payload=?1, retry_at=NULL WHERE operation_id=?2",
                    params![outbox_payload, op_id],
                )?;
            }
            _ => {
                tx.execute(
                    "INSERT INTO outbox(operation_id,account_id,entity_key,operation_kind,payload,base_etag,state,created_at) VALUES(?1,?2,?3,'patch',?4,?5,'pending',?6)",
                    params![
                        operation_id,
                        account_id,
                        entity_key,
                        outbox_payload,
                        link.etag,
                        now,
                    ],
                )?;
            }
        }
        let ev_payload = serde_json::json!({ "before": &before, "after": &after }).to_string();
        Self::append_event(
            &tx,
            NewEvent {
                operation_id: &operation_id,
                event_index: 0,
                event_type: "plan_changed",
                task_id: Some(&after.task_id),
                session_id: None,
                segment_id: None,
                occurred_at: &now,
                display_time_zone: &after.time_zone,
                origin: "local",
                actor: "user",
                payload: &ev_payload,
            },
        )?;
        tx.commit()?;
        Ok(after)
    }

    pub fn enqueue_google_task_delete(
        &mut self,
        task_id: &str,
        revision: i64,
    ) -> Result<(), AppError> {
        let existing = Self::find(&self.connection, task_id)?;
        let account_id = existing
            .account_id
            .clone()
            .ok_or_else(|| AppError::new("validation", "该任务为纯本地任务"))?;
        if !existing.managed {
            return Err(AppError::new(
                "forbidden_event_type",
                "会议类或重复事件实例只读，禁止通过应用删除远端日历事件",
            ));
        }
        let link = self
            .event_link_by_task(&account_id, task_id)?
            .ok_or_else(|| AppError::new("not_found", "未找到对应的 Google 日历事件关联"))?;
        self.verify_write_allowed(&account_id, &link.calendar_id)?;

        let operation_id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = Self::check_revision(&tx, task_id, revision)?;
        tx.execute(
            "UPDATE tasks SET deleted_at=?1,local_revision=local_revision+1 WHERE task_id=?2",
            params![now_ms, task_id],
        )?;
        let entity_key = format!("task:{task_id}");
        tx.execute(
            "INSERT INTO tombstones(account_id,entity_key,remote_id,reason,deleted_at,ack_state) VALUES(?1,?2,?3,'user_deleted',?4,'pending') ON CONFLICT(account_id,entity_key) DO UPDATE SET deleted_at=excluded.deleted_at,ack_state='pending'",
            params![account_id, entity_key, link.event_id, now],
        )?;
        // Delete must depend on any unconfirmed insert so delete never bypasses create.
        let pending_insert: Option<String> = tx
            .query_row(
                "SELECT operation_id FROM outbox WHERE account_id=?1 AND entity_key=?2 AND operation_kind='insert' AND state IN ('pending','in_flight') LIMIT 1",
                params![account_id, entity_key],
                |r| r.get(0),
            )
            .optional()?;
        let outbox_payload = serde_json::to_string(&OutboxPlanPayload {
            task_id: task_id.to_owned(),
            calendar_id: link.calendar_id,
            event_id: link.event_id,
            fields: PlanFields::from_task(&before),
        })
        .map_err(|e| AppError::new("serialization", e.to_string()))?;
        tx.execute(
            "INSERT INTO outbox(operation_id,account_id,entity_key,operation_kind,payload,base_etag,depends_on,state,created_at) VALUES(?1,?2,?3,'delete',?4,?5,?6,'pending',?7)",
            params![
                operation_id,
                account_id,
                entity_key,
                outbox_payload,
                link.etag,
                pending_insert,
                now,
            ],
        )?;
        let ev_payload =
            serde_json::json!({ "title": &before.title, "status": &before.status }).to_string();
        Self::append_event(
            &tx,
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
                payload: &ev_payload,
            },
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn event_link_by_task(
        &self,
        account_id: &str,
        task_id: &str,
    ) -> Result<Option<EventLinkRecord>, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT calendar_id,event_id,etag,remote_snapshot,base_snapshot FROM event_links WHERE account_id=?1 AND task_id=?2 LIMIT 1",
                params![account_id, task_id],
                |r| {
                    Ok(EventLinkRecord {
                        calendar_id: r.get(0)?,
                        event_id: r.get(1)?,
                        etag: r.get(2)?,
                        remote_snapshot: r.get(3)?,
                        base_snapshot: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn list_due_outbox(
        &self,
        account_id: &str,
        now_ms: i64,
    ) -> Result<Vec<OutboxEntry>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT o.operation_id,o.account_id,o.entity_key,o.operation_kind,o.payload,o.base_etag,o.depends_on,o.attempt_count,o.retry_at,o.state,o.last_error,o.created_at FROM outbox o WHERE o.account_id=?1 AND o.state='pending' AND (o.retry_at IS NULL OR o.retry_at <= ?2) AND (o.depends_on IS NULL OR EXISTS(SELECT 1 FROM outbox dep WHERE dep.operation_id=o.depends_on AND dep.state='completed')) ORDER BY o.rowid ASC",
        )?;
        let rows = stmt.query_map(params![account_id, now_ms], |r| {
            Ok(OutboxEntry {
                operation_id: r.get(0)?,
                account_id: r.get(1)?,
                entity_key: r.get(2)?,
                operation_kind: r.get(3)?,
                payload: r.get(4)?,
                base_etag: r.get(5)?,
                depends_on: r.get(6)?,
                attempt_count: r.get(7)?,
                retry_at: r.get(8)?,
                state: r.get(9)?,
                last_error: r.get(10)?,
                created_at: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn mark_outbox_completed(&mut self, operation_id: &str) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE outbox SET state='completed', last_error=NULL WHERE operation_id=?1",
            [operation_id],
        )?;
        Ok(())
    }

    pub fn mark_outbox_retry(
        &mut self,
        operation_id: &str,
        retry_at: i64,
        error: &str,
    ) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE outbox SET attempt_count=attempt_count+1, retry_at=?1, last_error=?2 WHERE operation_id=?3",
            params![retry_at, error, operation_id],
        )?;
        Ok(())
    }

    pub fn mark_outbox_failed(&mut self, operation_id: &str, error: &str) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE outbox SET state='failed', attempt_count=attempt_count+1, last_error=?1 WHERE operation_id=?2",
            params![error, operation_id],
        )?;
        Ok(())
    }

    pub fn mark_outbox_conflicted(
        &mut self,
        operation_id: &str,
        error: &str,
    ) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE outbox SET state='conflicted', last_error=?1 WHERE operation_id=?2",
            params![error, operation_id],
        )?;
        Ok(())
    }

    pub fn update_event_link_after_push(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        event_id: &str,
        task_id: &str,
        event: &GoogleEvent,
        fields: &PlanFields,
    ) -> Result<(), AppError> {
        let remote_json = serde_json::to_string(event)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        let base_json = serde_json::to_string(fields)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute(
            "INSERT INTO event_links(account_id,calendar_id,event_id,task_id,etag,remote_snapshot,base_snapshot) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(account_id,calendar_id,event_id) DO UPDATE SET etag=excluded.etag,remote_snapshot=excluded.remote_snapshot,base_snapshot=excluded.base_snapshot",
            params![
                account_id,
                calendar_id,
                event_id,
                task_id,
                event.etag,
                remote_json,
                base_json,
            ],
        )?;
        Ok(())
    }

    pub fn update_event_link_remote_only(
        &mut self,
        account_id: &str,
        calendar_id: &str,
        event_id: &str,
        event: &GoogleEvent,
    ) -> Result<(), AppError> {
        let remote_json = serde_json::to_string(event)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute(
            "UPDATE event_links SET etag=?1, remote_snapshot=?2 WHERE account_id=?3 AND calendar_id=?4 AND event_id=?5",
            params![event.etag, remote_json, account_id, calendar_id, event_id],
        )?;
        Ok(())
    }

    pub fn apply_merged_fields_to_task(
        &mut self,
        task_id: &str,
        fields: &PlanFields,
    ) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE tasks SET title=?1,expected_outcome=?2,time_zone=?3,planned_start_utc=?4,planned_end_utc=?5,all_day_start_date=?6,all_day_end_date=?7,local_revision=local_revision+1 WHERE task_id=?8",
            params![
                fields.title,
                fields.expected_outcome,
                fields.time_zone,
                fields.planned_start_utc,
                fields.planned_end_utc,
                fields.all_day_start_date,
                fields.all_day_end_date,
                task_id,
            ],
        )?;
        Ok(())
    }

    pub fn ack_tombstone(&mut self, account_id: &str, entity_key: &str) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE tombstones SET ack_state='acked' WHERE account_id=?1 AND entity_key=?2",
            params![account_id, entity_key],
        )?;
        Ok(())
    }

    pub fn record_conflict(
        &mut self,
        account_id: &str,
        entity_key: &str,
        base_json: Option<&str>,
        local_json: Option<&str>,
        remote_json: Option<&str>,
        field_set: &str,
    ) -> Result<String, AppError> {
        let id = Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        self.connection.execute(
            "INSERT INTO conflicts(conflict_id,account_id,entity_key,base_json,local_json,remote_json,field_set,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                id,
                account_id,
                entity_key,
                base_json,
                local_json,
                remote_json,
                field_set,
                now,
            ],
        )?;
        Ok(id)
    }

    pub fn list_open_conflicts(&self, account_id: &str) -> Result<Vec<SyncConflict>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT conflict_id,account_id,entity_key,base_json,local_json,remote_json,field_set,resolution,created_at FROM conflicts WHERE account_id=?1 AND resolution IS NULL ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([account_id], |r| {
            Ok(SyncConflict {
                conflict_id: r.get(0)?,
                account_id: r.get(1)?,
                entity_key: r.get(2)?,
                base_json: r.get(3)?,
                local_json: r.get(4)?,
                remote_json: r.get(5)?,
                field_set: r.get(6)?,
                resolution: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn resolve_conflict_in_db(
        &mut self,
        conflict_id: &str,
        choice: &str,
    ) -> Result<SyncConflict, AppError> {
        if !matches!(choice, "keep_local" | "keep_remote" | "save_as_new") {
            return Err(AppError::new("validation", "冲突解决选项无效"));
        }
        let now = chrono::Utc::now().to_rfc3339();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let conflict = tx
            .query_row(
                "SELECT conflict_id,account_id,entity_key,base_json,local_json,remote_json,field_set,resolution,created_at FROM conflicts WHERE conflict_id=?1",
                [conflict_id],
                |r| {
                    Ok(SyncConflict {
                        conflict_id: r.get(0)?,
                        account_id: r.get(1)?,
                        entity_key: r.get(2)?,
                        base_json: r.get(3)?,
                        local_json: r.get(4)?,
                        remote_json: r.get(5)?,
                        field_set: r.get(6)?,
                        resolution: r.get(7)?,
                        created_at: r.get(8)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::new("not_found", "冲突记录不存在"))?;
        if conflict.resolution.is_some() {
            return Err(AppError::new("conflict", "该冲突已被解决"));
        }
        let task_id = conflict
            .entity_key
            .strip_prefix("task:")
            .unwrap_or(&conflict.entity_key)
            .to_owned();

        match choice {
            "keep_remote" => {
                if let Some(ref rjson) = conflict.remote_json {
                    if let Ok(fields) = serde_json::from_str::<PlanFields>(rjson) {
                        tx.execute(
                            "UPDATE tasks SET title=?1,expected_outcome=?2,time_zone=?3,planned_start_utc=?4,planned_end_utc=?5,all_day_start_date=?6,all_day_end_date=?7,local_revision=local_revision+1 WHERE task_id=?8",
                            params![
                                fields.title,
                                fields.expected_outcome,
                                fields.time_zone,
                                fields.planned_start_utc,
                                fields.planned_end_utc,
                                fields.all_day_start_date,
                                fields.all_day_end_date,
                                task_id,
                            ],
                        )?;
                        tx.execute(
                            "UPDATE event_links SET base_snapshot=?1 WHERE account_id=?2 AND task_id=?3",
                            params![rjson, conflict.account_id, task_id],
                        )?;
                    }
                } else {
                    tx.execute(
                        "UPDATE tasks SET deleted_at=?1,local_revision=local_revision+1 WHERE task_id=?2",
                        params![chrono::Utc::now().timestamp_millis(), task_id],
                    )?;
                }
                tx.execute(
                    "UPDATE outbox SET state='completed' WHERE account_id=?1 AND entity_key=?2 AND state='conflicted'",
                    params![conflict.account_id, conflict.entity_key],
                )?;
            }
            "keep_local" => {
                let latest_etag: Option<String> = tx
                    .query_row(
                        "SELECT etag FROM event_links WHERE account_id=?1 AND task_id=?2 LIMIT 1",
                        params![conflict.account_id, task_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                tx.execute(
                    "UPDATE outbox SET state='pending', base_etag=?1, retry_at=NULL, last_error=NULL WHERE account_id=?2 AND entity_key=?3 AND state='conflicted'",
                    params![latest_etag, conflict.account_id, conflict.entity_key],
                )?;
            }
            "save_as_new" => {
                tx.execute(
                    "UPDATE tasks SET source_kind='local', account_id=NULL, managed=0, deleted_at=NULL, local_revision=local_revision+1 WHERE task_id=?1",
                    [&task_id],
                )?;
                tx.execute(
                    "DELETE FROM event_links WHERE account_id=?1 AND task_id=?2",
                    params![conflict.account_id, task_id],
                )?;
                tx.execute(
                    "UPDATE outbox SET state='completed' WHERE account_id=?1 AND entity_key=?2 AND state IN ('pending','conflicted')",
                    params![conflict.account_id, conflict.entity_key],
                )?;
            }
            _ => {}
        }

        tx.execute(
            "UPDATE conflicts SET resolution=?1 WHERE conflict_id=?2",
            params![choice, conflict_id],
        )?;
        let audit = serde_json::json!({
            "conflict_id": conflict_id,
            "entity_key": &conflict.entity_key,
            "resolution": choice,
            "field_set": &conflict.field_set,
        })
        .to_string();
        Self::append_event(
            &tx,
            NewEvent {
                operation_id: &Uuid::new_v4().to_string(),
                event_index: 0,
                event_type: "conflict_resolved",
                task_id: Some(&task_id),
                session_id: None,
                segment_id: None,
                occurred_at: &now,
                display_time_zone: "UTC",
                origin: "local",
                actor: "user",
                payload: &audit,
            },
        )?;
        tx.commit()?;
        let mut resolved = conflict;
        resolved.resolution = Some(choice.to_owned());
        Ok(resolved)
    }

    pub fn sync_status_summary(&self, account_id: &str) -> Result<SyncStatusSummary, AppError> {
        let account = self.account_by_id(account_id)?;
        let has_write_scope = account
            .granted_scopes
            .iter()
            .any(|s| s == SCOPE_EVENTS_OWNED_RW);
        let selected_calendars_count: usize = self.connection.query_row(
            "SELECT count(*) FROM calendars WHERE account_id=?1 AND selected=1",
            [account_id],
            |r| r.get::<_, i64>(0),
        )? as usize;
        let last_success_at: Option<String> = self
            .connection
            .query_row(
                "SELECT max(last_success_at) FROM sync_cursors WHERE account_id=?1",
                [account_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let pending_outbox_count: usize = self.connection.query_row(
            "SELECT count(*) FROM outbox WHERE account_id=?1 AND state IN ('pending','in_flight')",
            [account_id],
            |r| r.get::<_, i64>(0),
        )? as usize;
        let failed_outbox_count: usize = self.connection.query_row(
            "SELECT count(*) FROM outbox WHERE account_id=?1 AND state='failed'",
            [account_id],
            |r| r.get::<_, i64>(0),
        )? as usize;
        let open_conflicts_count: usize = self.connection.query_row(
            "SELECT count(*) FROM conflicts WHERE account_id=?1 AND resolution IS NULL",
            [account_id],
            |r| r.get::<_, i64>(0),
        )? as usize;

        let state = if account.status == "signed_out" {
            "disconnected"
        } else if account.status == "reauth_required" {
            "reauth_required"
        } else if open_conflicts_count > 0 {
            "conflicted"
        } else if pending_outbox_count > 0 || failed_outbox_count > 0 {
            "pending"
        } else if selected_calendars_count > 0 && last_success_at.is_some() {
            "synced"
        } else {
            "idle"
        };

        Ok(SyncStatusSummary {
            account_id: account.account_id,
            account_status: account.status,
            has_write_scope,
            selected_calendars_count,
            last_success_at,
            pending_outbox_count,
            failed_outbox_count,
            open_conflicts_count,
            state: state.into(),
        })
    }
}

#[cfg(test)]
mod tests;
