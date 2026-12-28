-- Cached file lists of inspected .torrent files, keyed by lowercase info hash.
-- A torrent never changes; bounded LRU, cleared with the torrent cache.
CREATE TABLE IF NOT EXISTS torrent_files_cache (
  info_hash  TEXT PRIMARY KEY,
  files_json TEXT NOT NULL,
  fetched_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_torrent_files_cache_fetched
  ON torrent_files_cache(fetched_at);
