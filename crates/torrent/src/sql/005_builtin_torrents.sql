-- The built-in client (15.6, #361): every torrent it has. The engine keeps only resume data, so
-- this table decides what is loaded at the next start.
CREATE TABLE IF NOT EXISTS builtin_torrent (
  hash TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  -- One of the two is always there; a magnet gets its .torrent once peers sent the metadata.
  magnet TEXT, torrent BLOB,
  -- The destination, and where the files go: a folder below it for a batch ('' = not known yet).
  folder TEXT NOT NULL, output TEXT NOT NULL DEFAULT '',
  -- File indices as JSON: not wanted, and on disk before Seiton added the torrent.
  unwanted TEXT NOT NULL DEFAULT '[]', existing TEXT NOT NULL DEFAULT '[]',
  -- Paths (JSON) that are not complete: the library scan leaves them out.
  unfinished TEXT NOT NULL DEFAULT '[]',
  paused INTEGER NOT NULL DEFAULT 0,
  error TEXT,
  size INTEGER NOT NULL DEFAULT 0, have INTEGER NOT NULL DEFAULT 0,
  uploaded INTEGER NOT NULL DEFAULT 0,
  added_at INTEGER NOT NULL, done_at INTEGER
);
