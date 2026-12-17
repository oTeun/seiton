-- Shared migration bookkeeping for named migration sets (#295).
--
-- Existing rows belong to `seiton-store` (`scope = 'store'`). Other crates (such as
-- `seiton-torrent` under `scope = 'torrent'`) register their own `MigrationSet` and record
-- applied versions in this same table without colliding.
ALTER TABLE schema_version ADD COLUMN scope TEXT NOT NULL DEFAULT 'store';
CREATE UNIQUE INDEX schema_version_scope_version_idx ON schema_version(scope, version);
