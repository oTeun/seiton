-- 8.11.2 Automatic downloads (#165): releases held back while waiting for a better one. One row
-- per anime episode range; `item_json` is the examined item to download when `due_at` passes.
CREATE TABLE IF NOT EXISTS auto_waiting (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  media_id INTEGER NOT NULL, episode_low INTEGER NOT NULL, episode_high INTEGER NOT NULL,
  item_json TEXT NOT NULL, rank_prefer INTEGER NOT NULL DEFAULT 0, rank_seeders INTEGER,
  created_at INTEGER NOT NULL, due_at INTEGER NOT NULL,
  UNIQUE(media_id, episode_low, episode_high)
);
