-- Признаки трека и состояние фонового анализа.
CREATE TABLE track_analysis (
    track_id             INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    status               TEXT NOT NULL DEFAULT 'pending'
                         CHECK (status IN ('pending','running','done','failed','skipped')),
    version              INTEGER NOT NULL DEFAULT 0,
    attempts             INTEGER NOT NULL DEFAULT 0,
    next_attempt_at      TEXT,
    error                TEXT,
    -- Ручная правка: повторный анализ не должен затирать значения пользователя.
    locked               INTEGER NOT NULL DEFAULT 0,

    bpm                  REAL,
    bpm_confidence       REAL,
    musical_key          INTEGER CHECK (musical_key BETWEEN 0 AND 11),
    musical_mode         INTEGER CHECK (musical_mode IN (0, 1)), -- 0 major, 1 minor
    key_confidence       REAL,

    energy               REAL CHECK (energy BETWEEN 0 AND 1),
    valence              REAL CHECK (valence BETWEEN 0 AND 1),
    danceability         REAL CHECK (danceability BETWEEN 0 AND 1),
    acousticness         REAL CHECK (acousticness BETWEEN 0 AND 1),
    instrumentalness     REAL CHECK (instrumentalness BETWEEN 0 AND 1),

    loudness_lufs        REAL,
    dynamic_range_db     REAL,
    spectral_centroid_hz REAL,
    spectral_flatness    REAL,
    onset_rate           REAL,
    duration_analyzed_ms INTEGER,

    genre_family         TEXT,
    mood_tags            TEXT NOT NULL DEFAULT '[]', -- JSON array
    activity_tags        TEXT NOT NULL DEFAULT '[]', -- JSON array

    analyzed_at          TEXT,
    created_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at           TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX idx_track_analysis_queue
    ON track_analysis (status, next_attempt_at, version);
CREATE INDEX idx_track_analysis_preset
    ON track_analysis (energy, bpm, danceability, acousticness);
CREATE INDEX idx_track_analysis_genre
    ON track_analysis (genre_family);

-- Все уже импортированные треки должны попасть в backfill.
INSERT INTO track_analysis (track_id, status, version)
SELECT id, 'pending', 0 FROM tracks;