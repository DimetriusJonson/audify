-- Every image imported from an album folder. The main cover is additionally kept in
-- `albums.cover_path`; the remaining ones feed the album page gallery slider.

CREATE TABLE album_images (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    album_id INTEGER NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    UNIQUE (album_id, path)
);

CREATE INDEX idx_album_images_album ON album_images (album_id, position);
