CREATE TABLE IF NOT EXISTS backlog_items (
    item_id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'promoted', 'archived')),
    promoted_task_id TEXT,
    origin_device_id TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at_utc INTEGER NOT NULL,
    updated_at_utc INTEGER NOT NULL,
    deleted_at_utc INTEGER
);

CREATE INDEX IF NOT EXISTS idx_backlog_status_updated
    ON backlog_items(status, updated_at_utc DESC);
