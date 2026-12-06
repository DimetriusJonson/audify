-- Audify initial schema.
-- Timestamps are RFC3339-like TEXT written by the application (UTC), so the schema
-- stays driver-agnostic and easy to read in sqlite tooling.

CREATE TABLE artists (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    genre      TEXT,
    bio        TEXT,
    image_path TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE albums (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    artist_id  INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    title      TEXT NOT NULL,
    year       INTEGER,
    genre      TEXT,
    cover_path TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (artist_id, title)
);

CREATE TABLE tracks (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    album_id      INTEGER REFERENCES albums(id) ON DELETE SET NULL,
    artist_id     INTEGER NOT NULL REFERENCES artists(id) ON DELETE CASCADE,
    title         TEXT NOT NULL,
    track_no      INTEGER,
    disc_no       INTEGER,
    duration_ms   INTEGER NOT NULL,
    path          TEXT NOT NULL UNIQUE,
    file_hash     TEXT NOT NULL UNIQUE,
    size_bytes    INTEGER,
    codec         TEXT,
    bitrate       INTEGER,
    sample_rate   INTEGER,
    channels      INTEGER,
    play_count    INTEGER NOT NULL DEFAULT 0,
    last_played_at TEXT,
    added_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE playlists (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT NOT NULL,
    genre       TEXT,
    description TEXT,
    cover_path  TEXT,
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id    INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);

CREATE TABLE play_history (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id  INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    played_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE import_jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    source_path TEXT,
    status      TEXT NOT NULL DEFAULT 'queued',
    total       INTEGER NOT NULL DEFAULT 0,
    processed   INTEGER NOT NULL DEFAULT 0,
    imported    INTEGER NOT NULL DEFAULT 0,
    skipped     INTEGER NOT NULL DEFAULT 0,
    failed      INTEGER NOT NULL DEFAULT 0,
    current_file TEXT,
    error       TEXT,
    started_at  TEXT,
    finished_at TEXT
);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Search index. A regular (content-holding) FTS5 table: the denormalized names live
-- here, so a MATCH query never has to join back to read a highlighted fragment, and
-- the triggers below keep it in sync with `tracks`.
CREATE VIRTUAL TABLE tracks_fts USING fts5(
    title,
    artist,
    album,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER tracks_ai AFTER INSERT ON tracks BEGIN
    INSERT INTO tracks_fts (rowid, title, artist, album)
    VALUES (
        new.id,
        new.title,
        (SELECT name FROM artists WHERE id = new.artist_id),
        (SELECT COALESCE(albums.title, '') FROM albums WHERE albums.id = new.album_id)
    );
END;

CREATE TRIGGER tracks_ad AFTER DELETE ON tracks BEGIN
    DELETE FROM tracks_fts WHERE rowid = old.id;
END;

CREATE TRIGGER tracks_au AFTER UPDATE OF title ON tracks BEGIN
    DELETE FROM tracks_fts WHERE rowid = old.id;
    INSERT INTO tracks_fts (rowid, title, artist, album)
    VALUES (
        new.id,
        new.title,
        (SELECT name FROM artists WHERE id = new.artist_id),
        (SELECT COALESCE(albums.title, '') FROM albums WHERE albums.id = new.album_id)
    );
END;

-- Renaming an artist or an album must reach the index too, otherwise a search keeps
-- answering with the stale name long after the library shows the new one.
CREATE TRIGGER artists_au AFTER UPDATE OF name ON artists BEGIN
    DELETE FROM tracks_fts WHERE artist IN (SELECT name FROM artists WHERE id = old.id);
    UPDATE tracks_fts
    SET artist = new.name
    WHERE rowid IN (SELECT id FROM tracks WHERE artist_id = new.id);
END;

CREATE TRIGGER albums_au AFTER UPDATE OF title ON albums BEGIN
    DELETE FROM tracks_fts WHERE album = old.title AND rowid IN (
        SELECT id FROM tracks WHERE album_id = old.id
    );
    UPDATE tracks_fts
    SET album = new.title
    WHERE rowid IN (SELECT id FROM tracks WHERE album_id = new.id);
END;

CREATE INDEX idx_tracks_artist ON tracks (artist_id);
CREATE INDEX idx_tracks_album ON tracks (album_id);
CREATE INDEX idx_tracks_last_played ON tracks (last_played_at);
CREATE INDEX idx_albums_artist ON albums (artist_id);
CREATE INDEX idx_play_history_track ON play_history (track_id, played_at);
CREATE INDEX idx_playlist_tracks_track ON playlist_tracks (track_id);