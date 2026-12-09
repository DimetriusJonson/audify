-- MusicBrainz больше не используется как источник метаданных:
-- провайдер удалён из приложения. Кэш его ответов удаляется.
DELETE FROM metadata_cache WHERE provider = 'musicbrainz';
