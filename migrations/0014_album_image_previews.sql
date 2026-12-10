-- Cover previews for the album gallery (slider on the album page): the small
-- JPEG derivative under covers/albums/previews/<hash>.jpg; the original stays
-- under covers/albums/<hash>.<ext> and is served on demand (lightbox).

ALTER TABLE album_images ADD COLUMN preview_path TEXT;
