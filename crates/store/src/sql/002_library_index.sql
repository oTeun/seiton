-- Persistent library index (LIBR-05, LIBR-10, MATCH-16).
--
-- local_file already holds one row per video file (path, size, mtime, media, episode, kind,
-- locked, ignored). Add the library folder the file was found under and whether it is
-- shelved: kept while that folder is unavailable (unmounted drive) instead of being dropped.
ALTER TABLE local_file ADD COLUMN root TEXT NOT NULL DEFAULT '';
ALTER TABLE local_file ADD COLUMN shelved INTEGER NOT NULL DEFAULT 0;
CREATE INDEX local_file_root_idx ON local_file(root);

-- Folders identified as an anime by their name (LIBR-10, Taiga's OnDirectory).
CREATE TABLE local_dir (
    path      TEXT PRIMARY KEY,
    media_id  INTEGER NOT NULL,
    root      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX local_dir_media_idx ON local_dir(media_id);
