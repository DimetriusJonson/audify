-- Существующий триггер `tracks_au` обновляет FTS только при изменении `title`.
-- При идентификации меняются `artist_id` и `album_id`, поэтому поиск останется
-- со старыми именем артиста и названием альбома. Исправляем:

DROP TRIGGER IF EXISTS tracks_au;

CREATE TRIGGER tracks_au
AFTER UPDATE OF title, artist_id, album_id ON tracks
BEGIN
    DELETE FROM tracks_fts WHERE rowid = old.id;
    INSERT INTO tracks_fts (rowid, title, artist, album)
    VALUES (
        new.id,
        new.title,
        (SELECT name FROM artists WHERE id = new.artist_id),
        (SELECT COALESCE(albums.title, '') FROM albums WHERE albums.id = new.album_id)
    );
END;
