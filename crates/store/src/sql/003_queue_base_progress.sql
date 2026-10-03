-- Anime page episode sync state (issue #2).
--
-- The progress AniList last confirmed for a queued anime, so the episodes between it and the
-- local progress can be shown as "not synced yet". NULL for rows queued before this column
-- existed: then only the local progress episode is marked.
ALTER TABLE update_queue ADD COLUMN base_progress INTEGER;
