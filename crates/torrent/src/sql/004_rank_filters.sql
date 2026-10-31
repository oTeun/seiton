-- #194 Rank filters: a fourth action that orders the selected releases of an episode by a
-- number. SQLite cannot change a CHECK constraint, so the filter tables are rebuilt; the children
-- move first so dropping the old parent cascades nothing.
CREATE TABLE torrent_filter_v4 (
  id INTEGER PRIMARY KEY, position INTEGER NOT NULL, name TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1,
  action TEXT NOT NULL CHECK(action IN ('discard','select','prefer','rank')),
  match_mode TEXT NOT NULL CHECK(match_mode IN ('all','any')),
  option TEXT NOT NULL CHECK(option IN ('default','deactivate','hide')),
  rank_element TEXT NOT NULL DEFAULT 'episode_video_resolution',
  rank_order TEXT NOT NULL DEFAULT 'higher' CHECK(rank_order IN ('higher','lower'))
);
INSERT INTO torrent_filter_v4(id, position, name, enabled, action, match_mode, option)
  SELECT id, position, name, enabled, action, match_mode, option FROM torrent_filter;

CREATE TABLE torrent_filter_condition_v4 (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter_v4(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  element TEXT NOT NULL,
  operator TEXT NOT NULL,
  value TEXT NOT NULL,
  PRIMARY KEY (filter_id, position)
);
INSERT INTO torrent_filter_condition_v4 SELECT filter_id, position, element, operator, value
  FROM torrent_filter_condition;

CREATE TABLE torrent_filter_anime_v4 (
  filter_id INTEGER NOT NULL REFERENCES torrent_filter_v4(id) ON DELETE CASCADE,
  media_id INTEGER NOT NULL, PRIMARY KEY (filter_id, media_id)
);
INSERT INTO torrent_filter_anime_v4 SELECT filter_id, media_id FROM torrent_filter_anime;

DROP TABLE torrent_filter_condition;
DROP TABLE torrent_filter_anime;
DROP TABLE torrent_filter;
-- Renaming the parent also renames the children's REFERENCES (SQLite >= 3.26).
ALTER TABLE torrent_filter_v4 RENAME TO torrent_filter;
ALTER TABLE torrent_filter_condition_v4 RENAME TO torrent_filter_condition;
ALTER TABLE torrent_filter_anime_v4 RENAME TO torrent_filter_anime;
CREATE INDEX IF NOT EXISTS torrent_filter_anime_media ON torrent_filter_anime(media_id);

-- The old "Prefer high-resolution files" preset (Prefer: resolution is 1080p) becomes a Rank
-- filter, highest resolution first; only when unchanged, so an edited copy stays as it is.
UPDATE torrent_filter
  SET action = 'rank', match_mode = 'all', option = 'default',
      rank_element = 'episode_video_resolution', rank_order = 'higher'
  WHERE action = 'prefer' AND name = 'Prefer high-resolution files'
    AND NOT EXISTS (SELECT 1 FROM torrent_filter_anime a WHERE a.filter_id = torrent_filter.id)
    AND (SELECT count(*) FROM torrent_filter_condition c
         WHERE c.filter_id = torrent_filter.id) = 1
    AND EXISTS (SELECT 1 FROM torrent_filter_condition c
                WHERE c.filter_id = torrent_filter.id AND c.element = 'episode_video_resolution'
                  AND c.operator = 'equals' AND lower(c.value) = '1080p');
DELETE FROM torrent_filter_condition
  WHERE filter_id IN (SELECT id FROM torrent_filter WHERE action = 'rank');
