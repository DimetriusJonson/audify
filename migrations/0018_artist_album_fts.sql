-- LIKE и COLLATE NOCASE сворачивают регистр только для ASCII, поэтому
-- кириллические имена артистов и названия альбомов не находились при
-- отличии регистра от запроса. Токенизатор unicode61 у FTS5 сворачивает
-- регистр всех символов, поэтому индексируем artists и albums отдельными
-- FTS-таблицами по образцу tracks_fts (0001).

CREATE VIRTUAL TABLE artists_fts USING fts5(
    name,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER artists_fts_ai AFTER INSERT ON artists BEGIN
    INSERT INTO artists_fts (rowid, name) VALUES (new.id, new.name);
END;

CREATE TRIGGER artists_fts_ad AFTER DELETE ON artists BEGIN
    DELETE FROM artists_fts WHERE rowid = old.id;
END;

CREATE TRIGGER artists_fts_au AFTER UPDATE OF name ON artists BEGIN
    DELETE FROM artists_fts WHERE rowid = old.id;
    INSERT INTO artists_fts (rowid, name) VALUES (new.id, new.name);
END;

INSERT INTO artists_fts (rowid, name) SELECT id, name FROM artists;

CREATE VIRTUAL TABLE albums_fts USING fts5(
    title,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER albums_fts_ai AFTER INSERT ON albums BEGIN
    INSERT INTO albums_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER albums_fts_ad AFTER DELETE ON albums BEGIN
    DELETE FROM albums_fts WHERE rowid = old.id;
END;

CREATE TRIGGER albums_fts_au AFTER UPDATE OF title ON albums BEGIN
    DELETE FROM albums_fts WHERE rowid = old.id;
    INSERT INTO albums_fts (rowid, title) VALUES (new.id, new.title);
END;

INSERT INTO albums_fts (rowid, title) SELECT id, title FROM albums;
