-- The first episode of a file that holds several ("Show - 01-02"); `episode` is the last (#430).
-- NULL = the file holds one episode.
ALTER TABLE local_file ADD COLUMN first_episode INTEGER;
