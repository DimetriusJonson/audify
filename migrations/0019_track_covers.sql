-- Обложки треков: встроенная картинка каждого аудиофайла сохраняется в
-- covers/tracks/ (имя — хэш байтов картинки, поэтому треки с одной обложкой
-- занимают один файл) + JPEG-превью по конвенции covers/<kind>/previews/.

ALTER TABLE tracks ADD COLUMN cover_path TEXT;
ALTER TABLE tracks ADD COLUMN cover_preview_path TEXT;