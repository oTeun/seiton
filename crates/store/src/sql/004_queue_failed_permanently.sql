-- Stuck queue items (issue #55).
--
-- 1 when AniList rejected the queued change for good (validation error, deleted media...).
-- Such an item is not retried automatically and no longer holds back the list pull: the next
-- pull replaces the local entry with AniList's version and drops the item. "Retry now" clears
-- the flag and sends it once more.
ALTER TABLE update_queue ADD COLUMN failed_permanently INTEGER NOT NULL DEFAULT 0;
