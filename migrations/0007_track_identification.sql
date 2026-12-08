-- Состояние и результат распознавания одного трека.
CREATE TABLE track_identification (
    track_id            INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    status              TEXT NOT NULL DEFAULT 'pending'
                        CHECK (status IN (
                            'pending','running','done','review',
                            'no_match','failed','skipped'
                        )),
    version             INTEGER NOT NULL DEFAULT 0,
    attempts            INTEGER NOT NULL DEFAULT 0,
    next_attempt_at     TEXT,
    error               TEXT,
    locked              INTEGER NOT NULL DEFAULT 0,

    -- Какие поля были пустыми на момент постановки в очередь (JSON array).
    missing_fields      TEXT NOT NULL DEFAULT '[]',
    -- Что реально применили (JSON array), чтобы UI мог показать источник.
    applied_fields      TEXT NOT NULL DEFAULT '[]',

    -- Отпечаток храним, чтобы retry не декодировал файл заново и чтобы
    -- переиспользовать результат для того же трека в другом формате.
    fingerprint         TEXT,          -- base64 от FingerprintCompressor
    fingerprint_hash    TEXT,          -- BLAKE3 от сжатых байтов
    fingerprint_algo    INTEGER,
    duration_s          INTEGER,

    source              TEXT,          -- acoustid|musicbrainz|manual
    acoustid_id         TEXT,
    recording_mbid      TEXT,
    release_mbid        TEXT,
    release_group_mbid  TEXT,
    artist_mbid         TEXT,
    match_score         REAL,
    candidate           TEXT,          -- JSON MetadataCandidate для review

    tags_written_at     TEXT,
    tag_error           TEXT,

    identified_at       TEXT,
    applied_at          TEXT,
    created_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_track_identification_queue
    ON track_identification (status, next_attempt_at, version);
CREATE INDEX idx_track_identification_fp
    ON track_identification (fingerprint_hash, duration_s);
CREATE INDEX idx_track_identification_review
    ON track_identification (status, match_score DESC);

-- Backfill: проверяем всю библиотеку. Воркер сам пересчитает missing_fields
-- по текущим данным и завершит трек без сети, если заполнять нечего.
INSERT INTO track_identification (track_id, status, version)
SELECT id, 'pending', 0 FROM tracks;
