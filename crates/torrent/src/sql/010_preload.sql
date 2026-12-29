-- The next episode, fetched up to its half while the one before it plays (#415): its episode and
-- release as JSON. Such a torrent is no download yet: nothing shows it, and it goes after a day.
ALTER TABLE builtin_torrent ADD COLUMN preload TEXT;
