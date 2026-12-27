ALTER TABLE focus_segments ADD COLUMN payload_hash TEXT;
ALTER TABLE focus_segments ADD COLUMN sync_state TEXT NOT NULL DEFAULT 'local' CHECK(sync_state IN ('local','synced','remote_deleted','anomaly'));

CREATE TABLE task_states (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    task_id TEXT NOT NULL,
    manual_status TEXT NOT NULL CHECK(manual_status IN ('open','completed')),
    state_revision INTEGER NOT NULL DEFAULT 1 CHECK(state_revision > 0),
    etag TEXT,
    managed_writeback INTEGER NOT NULL DEFAULT 0 CHECK(managed_writeback IN (0,1)),
    pending_summary INTEGER NOT NULL DEFAULT 0 CHECK(pending_summary IN (0,1)),
    summary_hash TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY(account_id, task_id)
);

CREATE TABLE remote_focus_segments (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    segment_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    task_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
    segment_count INTEGER NOT NULL CHECK(segment_count > 0),
    active_ms INTEGER NOT NULL CHECK(active_ms >= 0),
    started_at_utc INTEGER NOT NULL,
    ended_at_utc INTEGER NOT NULL,
    session_start_utc INTEGER NOT NULL,
    session_end_utc INTEGER NOT NULL,
    end_reason TEXT NOT NULL,
    target_ms INTEGER NOT NULL CHECK(target_ms > 0),
    source_calendar TEXT,
    source_event TEXT,
    payload_hash TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK(deleted IN (0,1)),
    updated_at TEXT NOT NULL,
    PRIMARY KEY(account_id, segment_id)
);

CREATE TABLE sync_anomalies (
    anomaly_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    kind TEXT NOT NULL,
    entity_ref TEXT NOT NULL,
    detail TEXT NOT NULL,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX idx_remote_segments_session ON remote_focus_segments(account_id, session_id, ordinal);
CREATE INDEX idx_remote_segments_task ON remote_focus_segments(account_id, task_id, deleted);
CREATE INDEX idx_sync_anomalies_account ON sync_anomalies(account_id, resolved_at);
