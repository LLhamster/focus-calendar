CREATE TABLE accounts (
    account_id TEXT PRIMARY KEY,
    google_sub TEXT NOT NULL UNIQUE,
    email TEXT,
    display_name TEXT,
    credential_ref TEXT NOT NULL UNIQUE,
    granted_scopes TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK(status IN ('connected','reauth_required','signed_out')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE calendars (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    calendar_id TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    role TEXT NOT NULL,
    selected INTEGER NOT NULL DEFAULT 0 CHECK(selected IN (0,1)),
    records_calendar INTEGER NOT NULL DEFAULT 0 CHECK(records_calendar IN (0,1)),
    time_zone TEXT NOT NULL DEFAULT 'UTC',
    PRIMARY KEY(account_id, calendar_id)
);

ALTER TABLE tasks ADD COLUMN source_kind TEXT NOT NULL DEFAULT 'local' CHECK(source_kind IN ('local','google_calendar'));
ALTER TABLE tasks ADD COLUMN account_id TEXT REFERENCES accounts(account_id);
ALTER TABLE tasks ADD COLUMN managed INTEGER NOT NULL DEFAULT 0 CHECK(managed IN (0,1));

CREATE TABLE event_links (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    calendar_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    task_id TEXT NOT NULL REFERENCES tasks(task_id),
    recurring_event_id TEXT,
    original_start_key TEXT,
    etag TEXT,
    remote_snapshot TEXT,
    base_snapshot TEXT,
    PRIMARY KEY(account_id, calendar_id, event_id)
);

CREATE TABLE outbox (
    operation_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    entity_key TEXT NOT NULL,
    operation_kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    base_etag TEXT,
    depends_on TEXT,
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK(attempt_count >= 0),
    retry_at INTEGER,
    state TEXT NOT NULL CHECK(state IN ('pending','in_flight','failed','completed','conflicted')),
    last_error TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE sync_cursors (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    calendar_id TEXT NOT NULL,
    query_fingerprint TEXT NOT NULL,
    sync_token TEXT,
    generation INTEGER NOT NULL DEFAULT 1 CHECK(generation > 0),
    last_success_at TEXT,
    PRIMARY KEY(account_id, calendar_id, query_fingerprint)
);

CREATE TABLE conflicts (
    conflict_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    entity_key TEXT NOT NULL,
    base_json TEXT,
    local_json TEXT,
    remote_json TEXT,
    field_set TEXT NOT NULL,
    resolution TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE tombstones (
    account_id TEXT NOT NULL REFERENCES accounts(account_id),
    entity_key TEXT NOT NULL,
    remote_id TEXT,
    reason TEXT NOT NULL,
    deleted_at TEXT NOT NULL,
    ack_state TEXT NOT NULL DEFAULT 'pending',
    PRIMARY KEY(account_id, entity_key)
);

CREATE INDEX idx_tasks_account ON tasks(account_id, deleted_at);
CREATE INDEX idx_outbox_account_state ON outbox(account_id, state, retry_at);
CREATE INDEX idx_conflicts_account ON conflicts(account_id, created_at);
