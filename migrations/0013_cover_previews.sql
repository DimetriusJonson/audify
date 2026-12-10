-- Cover previews: small JPEG derivatives (covers/<kind>/previews/<hash>.jpg)
-- served to the UI by default; the original stays in <kind>/<hash>.<ext>.

ALTER TABLE albums ADD COLUMN cover_preview_path TEXT;
ALTER TABLE artists ADD COLUMN image_preview_path TEXT;