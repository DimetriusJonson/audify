CREATE TABLE identification_jobs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    trigger       TEXT NOT NULL, -- import|backfill|manual|version
    status        TEXT NOT NULL DEFAULT 'queued',
    total         INTEGER NOT NULL DEFAULT 0,
    processed     INTEGER NOT NULL DEFAULT 0,
    identified    INTEGER NOT NULL DEFAULT 0,
    review        INTEGER NOT NULL DEFAULT 0,
    no_match      INTEGER NOT NULL DEFAULT 0,
    skipped       INTEGER NOT NULL DEFAULT 0,
    failed        INTEGER NOT NULL DEFAULT 0,
    current_track TEXT,
    error         TEXT,
    started_at    TEXT,
    finished_at   TEXT
);

CREATE INDEX idx_identification_jobs_status ON identification_jobs (status);
