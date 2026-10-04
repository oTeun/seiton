-- 14.6 "Add to my list (Planning)": kept on the job so it survives a restart (#8).
ALTER TABLE torrent_download ADD COLUMN add_to_list INTEGER NOT NULL DEFAULT 0;
