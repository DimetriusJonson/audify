-- Кэш ответов провайдеров: одинаковый отпечаток в MP3/FLAC/M4A не должен
-- ходить в сеть повторно. Ключ — провайдер + хеш отпечатка + длительность.
CREATE TABLE metadata_cache (
    provider    TEXT NOT NULL,
    cache_key   TEXT NOT NULL,
    response    TEXT NOT NULL,
    fetched_at  TEXT NOT NULL,
    expires_at  TEXT,
    PRIMARY KEY (provider, cache_key)
);
