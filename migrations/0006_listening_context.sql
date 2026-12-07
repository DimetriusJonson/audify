-- Локальный контекст прослушивания: нужен для персонального времени суток.
ALTER TABLE play_history ADD COLUMN local_hour     INTEGER;
ALTER TABLE play_history ADD COLUMN local_weekday  INTEGER; -- 0=Mon ... 6=Sun
ALTER TABLE play_history ADD COLUMN time_bucket    TEXT;    -- night|morning|day|evening
ALTER TABLE play_history ADD COLUMN smart_key      TEXT;
ALTER TABLE play_history ADD COLUMN source         TEXT;    -- album|artist|playlist|smart|library|home
ALTER TABLE play_history ADD COLUMN listened_ms    INTEGER;
ALTER TABLE play_history ADD COLUMN completed      INTEGER;

-- Backfill для уже накопленной истории. Часовой пояс — локальный на момент миграции.
UPDATE play_history
SET
    local_hour = CAST(strftime('%H', played_at, 'localtime') AS INTEGER),
    local_weekday = (CAST(strftime('%w', played_at, 'localtime') AS INTEGER) + 6) % 7,
    time_bucket = CASE
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 5  THEN 'night'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 11 THEN 'morning'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 17 THEN 'day'
        WHEN CAST(strftime('%H', played_at, 'localtime') AS INTEGER) < 22 THEN 'evening'
        ELSE 'night'
    END
WHERE local_hour IS NULL;

CREATE INDEX idx_play_history_bucket
    ON play_history (time_bucket, track_id, played_at);
CREATE INDEX idx_play_history_smart
    ON play_history (smart_key, played_at);