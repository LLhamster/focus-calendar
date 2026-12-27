ALTER TABLE focus_sessions ADD COLUMN focus_target_ms INTEGER NOT NULL DEFAULT 1500000 CHECK(focus_target_ms > 0);
CREATE TABLE timer_operations (
    operation_id TEXT PRIMARY KEY,
    request TEXT NOT NULL
);
CREATE TABLE execution_events (
    device_sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    operation_id TEXT NOT NULL,
    event_index INTEGER NOT NULL DEFAULT 0,
    schema_version INTEGER NOT NULL DEFAULT 1,
    event_type TEXT NOT NULL,
    task_id TEXT,
    session_id TEXT,
    segment_id TEXT,
    device_id TEXT NOT NULL,
    occurred_at TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    display_time_zone TEXT NOT NULL,
    origin TEXT NOT NULL DEFAULT 'local',
    actor TEXT NOT NULL,
    payload TEXT NOT NULL,
    UNIQUE(operation_id,event_index)
);
