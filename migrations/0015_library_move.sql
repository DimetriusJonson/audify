-- Library move jobs (plan: doc/library-folder-plan.md §6). One active move at
-- a time: `active` is 1 while a job runs and NULL once it reaches a terminal
-- phase (done/failed/canceled); SQLite does not consider NULL values in a
-- unique index, so finished jobs never collide.

CREATE TABLE library_move_jobs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    from_path     TEXT NOT NULL,
    to_path       TEXT NOT NULL,
    phase         TEXT NOT NULL DEFAULT 'queued',
    active        INTEGER DEFAULT 1,
    total_files   INTEGER NOT NULL DEFAULT 0,
    copied_files  INTEGER NOT NULL DEFAULT 0,
    total_bytes   INTEGER NOT NULL DEFAULT 0,
    copied_bytes  INTEGER NOT NULL DEFAULT 0,
    current_path  TEXT,
    delete_source INTEGER NOT NULL DEFAULT 1,
    verify_hashes INTEGER NOT NULL DEFAULT 0,
    error         TEXT,
    started_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    finished_at   TEXT
);

-- Не более одного активного переноса.
CREATE UNIQUE INDEX library_move_jobs_active
    ON library_move_jobs (active)
    WHERE active IS NOT NULL;
