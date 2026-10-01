CREATE TABLE IF NOT EXISTS torrent_source (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
  latest_url TEXT NOT NULL, search_url TEXT,
  enabled INTEGER NOT NULL DEFAULT 1, builtin INTEGER NOT NULL DEFAULT 0, position INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS torrent_feed_snapshot (
  source_id TEXT NOT NULL, query_key TEXT NOT NULL,
  fetched_at INTEGER NOT NULL, http_status INTEGER, etag TEXT, last_modified TEXT,
  channel_title TEXT, channel_link TEXT, item_count INTEGER NOT NULL,
  items_json TEXT NOT NULL,
  PRIMARY KEY (source_id, query_key)
);

CREATE TABLE IF NOT EXISTS torrent_filter (
  id INTEGER PRIMARY KEY, position INTEGER NOT NULL, name TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  action TEXT NOT NULL CHECK(action IN ('discard','select','prefer')),
  match_mode TEXT NOT NULL CHECK(match_mode IN ('all','any')),
  option TEXT NOT NULL CHECK(option IN ('default','deactivate','hide'))
);
CREATE TABLE IF NOT EXISTS torrent_filter_condition (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  element TEXT NOT NULL,
  operator TEXT NOT NULL,
  value TEXT NOT NULL,
  PRIMARY KEY (filter_id, position)
);
CREATE TABLE IF NOT EXISTS torrent_filter_anime (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter(id) ON DELETE CASCADE,
  media_id INTEGER NOT NULL, PRIMARY KEY (filter_id, media_id)
);
CREATE INDEX IF NOT EXISTS torrent_filter_anime_media ON torrent_filter_anime(media_id);

CREATE TABLE IF NOT EXISTS torrent_archive (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  title TEXT NOT NULL UNIQUE, info_hash TEXT, media_id INTEGER, episode INTEGER,
  source_id TEXT, reason TEXT NOT NULL CHECK(reason IN ('downloaded','discarded','discard_all','rule')),
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS torrent_archive_hash ON torrent_archive(info_hash) WHERE info_hash IS NOT NULL;

CREATE TABLE IF NOT EXISTS torrent_download (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  origin TEXT NOT NULL, rule_id INTEGER, autodl_item_id INTEGER,
  title TEXT NOT NULL, link TEXT NOT NULL, magnet TEXT, info_hash TEXT, info_link TEXT, source_id TEXT,
  media_id INTEGER, episode_low INTEGER, episode_high INTEGER,
  destination TEXT, file_selection TEXT,
  client TEXT NOT NULL,
  state TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT, next_attempt_at INTEGER,
  torrent_file TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, handed_off_at INTEGER,
  assign_folder INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS torrent_download_state ON torrent_download(state, next_attempt_at);

CREATE TABLE IF NOT EXISTS autodl_profile (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, global INTEGER NOT NULL DEFAULT 0,
  release_groups TEXT NOT NULL DEFAULT '[]', resolutions TEXT NOT NULL DEFAULT '[]', conditions TEXT NOT NULL DEFAULT '[]',
  minimum_score INTEGER NOT NULL DEFAULT 0, min_seeders INTEGER NOT NULL DEFAULT 0,
  min_size TEXT NOT NULL DEFAULT '', max_size TEXT NOT NULL DEFAULT '',
  delay_minutes INTEGER NOT NULL DEFAULT 0, skip_delay_score INTEGER NOT NULL DEFAULT 0,
  providers TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS autodl_rule (
  id INTEGER PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 1, media_id INTEGER NOT NULL,
  destination TEXT NOT NULL, profile_id INTEGER REFERENCES autodl_profile(id) ON DELETE SET NULL,
  release_groups TEXT NOT NULL DEFAULT '[]', resolutions TEXT NOT NULL DEFAULT '[]',
  episode_numbers TEXT NOT NULL DEFAULT '[]', episode_type TEXT NOT NULL DEFAULT 'recent',
  comparison_title TEXT NOT NULL, title_comparison TEXT NOT NULL DEFAULT 'likely',
  additional_terms TEXT NOT NULL DEFAULT '[]', exclude_terms TEXT NOT NULL DEFAULT '[]',
  min_seeders INTEGER NOT NULL DEFAULT 0, min_size TEXT NOT NULL DEFAULT '', max_size TEXT NOT NULL DEFAULT '',
  custom_episode_offset INTEGER NOT NULL DEFAULT 0, providers TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS autodl_rule_media ON autodl_rule(media_id);

CREATE TABLE IF NOT EXISTS autodl_item (
  id INTEGER PRIMARY KEY AUTOINCREMENT, rule_id INTEGER NOT NULL, media_id INTEGER NOT NULL, episode INTEGER NOT NULL,
  link TEXT NOT NULL, hash TEXT NOT NULL DEFAULT '', magnet TEXT NOT NULL DEFAULT '', torrent_name TEXT NOT NULL,
  downloaded INTEGER NOT NULL DEFAULT 0, is_delayed INTEGER NOT NULL DEFAULT 0, delay_until INTEGER,
  score INTEGER NOT NULL DEFAULT 0, torrent_json TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS autodl_item_media ON autodl_item(media_id, episode);

-- Per-anime torrent preferences (MEDIA-13); a torrent-owned table instead of new anime_user columns.
CREATE TABLE IF NOT EXISTS torrent_anime_pref (
  media_id INTEGER PRIMARY KEY,
  search_title TEXT NOT NULL DEFAULT '',
  use_first_synonym INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS torrent_notified (key TEXT PRIMARY KEY, at INTEGER NOT NULL);
