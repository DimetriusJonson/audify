-- Остатки MusicBrainz удалены из модели: колонки MBID больше не заполняются.
-- release_group_mbid остаётся — это ключ поиска обложек в Cover Art Archive.
ALTER TABLE track_identification DROP COLUMN recording_mbid;
ALTER TABLE track_identification DROP COLUMN release_mbid;
ALTER TABLE track_identification DROP COLUMN artist_mbid;
