-- #438 Downloads follow the Schedule: what one show has of its own.
CREATE TABLE torrent_show (
  media_id INTEGER PRIMARY KEY,
  -- On the Schedule with automatic downloads on since then (unix); NULL = not now. Episodes that
  -- aired before do not download by themselves.
  since INTEGER,
  -- The releases it takes, as JSON (`pick::Wishes`); '{}' = like every other show.
  wishes TEXT NOT NULL DEFAULT '{}',
  downloads INTEGER NOT NULL DEFAULT 1,
  -- Hours after the air time the search starts; negative = before.
  offset_hours INTEGER NOT NULL DEFAULT 0
);
-- How far an episode is: 'searching', 'choose' (out, but nothing fits) or 'taken'.
CREATE TABLE torrent_episode (
  media_id INTEGER NOT NULL, episode INTEGER NOT NULL,
  state TEXT NOT NULL, next_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  PRIMARY KEY (media_id, episode)
);
-- Releases no longer wait for a better one. The episodes that did are searched for again.
INSERT INTO torrent_show(media_id, since)
  SELECT media_id, MIN(created_at) - 86400 FROM auto_waiting GROUP BY media_id;
DROP TABLE auto_waiting;
