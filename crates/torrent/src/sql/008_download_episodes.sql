-- Exact episode numbers of a download with holes (e.g. chosen files 1, 5, 6), as JSON [1,5,6].
-- NULL when `episode_low..=episode_high` already tells the whole set (or episodes are unknown).
ALTER TABLE torrent_download ADD COLUMN episodes TEXT;

-- Whether Seiton itself added the torrent to its client (0 = unknown or already in client).
ALTER TABLE torrent_download ADD COLUMN added_by_seiton INTEGER NOT NULL DEFAULT 0;

-- Replaced unfinished torrents waiting to be removed from their client once it answers.
CREATE TABLE torrent_pending_removal (
    client TEXT NOT NULL,
    info_hash TEXT NOT NULL,
    PRIMARY KEY (client, info_hash)
);
