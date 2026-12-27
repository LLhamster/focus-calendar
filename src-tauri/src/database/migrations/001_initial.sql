CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);
CREATE TABLE tasks (
    task_id TEXT PRIMARY KEY,
    title TEXT NOT NULL CHECK(length(trim(title)) BETWEEN 1 AND 200),
    status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open','completed')),
    target_ms INTEGER NOT NULL CHECK(target_ms BETWEEN 1 AND 86400000),
    expected_outcome TEXT NOT NULL DEFAULT '' CHECK(length(expected_outcome) <= 4000),
    time_zone TEXT NOT NULL,
    planned_start_utc TEXT,
    planned_end_utc TEXT,
    all_day_start_date TEXT,
    all_day_end_date TEXT,
    local_revision INTEGER NOT NULL DEFAULT 1 CHECK(local_revision > 0),
    deleted_at INTEGER,
    CHECK ((planned_start_utc IS NULL) = (planned_end_utc IS NULL)),
    CHECK ((all_day_start_date IS NULL) = (all_day_end_date IS NULL)),
    CHECK (planned_start_utc IS NULL OR all_day_start_date IS NULL),
    CHECK (planned_end_utc > planned_start_utc),
    CHECK (all_day_end_date > all_day_start_date)
);
CREATE TABLE focus_sessions (
    session_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(task_id),
    device_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('focusing','paused','recovery_required','finished','cancelled')),
    title_snapshot TEXT NOT NULL,
    expected_outcome_snapshot TEXT NOT NULL,
    target_ms_snapshot INTEGER NOT NULL CHECK(target_ms_snapshot > 0),
    planned_start_snapshot TEXT,
    planned_end_snapshot TEXT,
    all_day_start_snapshot TEXT,
    all_day_end_snapshot TEXT,
    time_zone_snapshot TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    end_reason TEXT,
    last_checkpoint_at INTEGER NOT NULL,
    confirmed_active_ms INTEGER NOT NULL DEFAULT 0 CHECK(confirmed_active_ms >= 0),
    revision INTEGER NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX one_active_session_per_device ON focus_sessions(device_id)
WHERE state IN ('focusing','paused','recovery_required');
CREATE TABLE focus_segments (
    segment_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES focus_sessions(session_id),
    ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
    started_at_utc INTEGER NOT NULL,
    ended_at_utc INTEGER,
    active_ms INTEGER NOT NULL DEFAULT 0 CHECK(active_ms >= 0),
    valid INTEGER NOT NULL DEFAULT 1 CHECK(valid IN (0,1)),
    recovery_reason TEXT,
    UNIQUE(session_id, ordinal)
);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
