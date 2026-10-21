-- Where playback of an episode stopped (issue #146), to resume there.
--
-- Local playback state, not a list edit: AniList has no per-episode position, so rows never
-- enter the update queue and never leave this computer. Keyed by anime and episode (not by file)
-- so moving or renaming the file keeps the position. `file_size` is the size of the file the
-- position came from: a different size at launch means another release, which starts at 0.
CREATE TABLE episode_position (
    anime_id INTEGER NOT NULL,
    episode INTEGER NOT NULL,
    position_secs REAL NOT NULL,
    duration_secs REAL NOT NULL,
    file_size INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (anime_id, episode)
);
