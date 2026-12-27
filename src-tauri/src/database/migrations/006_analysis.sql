CREATE TABLE analysis_runs (
    analysis_id TEXT PRIMARY KEY,
    input_snapshot_hash TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date TEXT NOT NULL,
    time_zone TEXT NOT NULL,
    task_id TEXT,
    model_id TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    metric_version TEXT NOT NULL,
    coverage_summary TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('completed','failed','rejected')),
    result_json TEXT,
    error_message TEXT,
    created_at TEXT NOT NULL
);

CREATE INDEX idx_analysis_runs_created ON analysis_runs(created_at DESC);
