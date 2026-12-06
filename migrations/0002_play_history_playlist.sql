-- Records which playlist a listen came from, so the home page can show recently
-- played playlists next to albums and artists.

ALTER TABLE play_history ADD COLUMN playlist_id INTEGER REFERENCES playlists(id) ON DELETE SET NULL;

CREATE INDEX idx_play_history_playlist ON play_history (playlist_id, played_at);