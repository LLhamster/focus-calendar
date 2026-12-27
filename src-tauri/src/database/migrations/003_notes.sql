CREATE TABLE execution_notes (
    note_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(task_id),
    session_id TEXT REFERENCES focus_sessions(session_id),
    version INTEGER NOT NULL CHECK(version > 0),
    category TEXT NOT NULL CHECK(category IN ('outcome','unfinished_reason','rating','pause_reason','reflection')),
    content TEXT NOT NULL CHECK(length(content) BETWEEN 1 AND 4000),
    rating INTEGER CHECK(rating IS NULL OR (rating BETWEEN 1 AND 5)),
    created_at TEXT NOT NULL,
    supersedes_id TEXT REFERENCES execution_notes(note_id),
    UNIQUE(supersedes_id)
);
CREATE INDEX idx_execution_notes_task ON execution_notes(task_id, created_at);
CREATE INDEX idx_execution_notes_session ON execution_notes(session_id, created_at);
CREATE INDEX idx_execution_events_task ON execution_events(task_id, device_sequence);
CREATE INDEX idx_execution_events_session ON execution_events(session_id, device_sequence);
