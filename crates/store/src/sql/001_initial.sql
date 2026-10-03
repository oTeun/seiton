CREATE TABLE kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE anime (
    id             INTEGER PRIMARY KEY,
    title_romaji   TEXT NOT NULL DEFAULT '',
    title_english  TEXT NOT NULL DEFAULT '',
    title_native   TEXT NOT NULL DEFAULT '',
    format         TEXT,
    status         TEXT,
    episodes       INTEGER,
    season         TEXT,
    season_year    INTEGER,
    start_year     INTEGER,
    mean_score     INTEGER,
    popularity     INTEGER,
    is_adult       INTEGER NOT NULL DEFAULT 0,
    data           TEXT NOT NULL,
    fetched_at     INTEGER NOT NULL
);
CREATE INDEX anime_fetched_idx ON anime(fetched_at);

CREATE TABLE list_entry (
    anime_id         INTEGER PRIMARY KEY,
    remote_id        INTEGER,
    status           TEXT NOT NULL,
    progress         INTEGER NOT NULL DEFAULT 0,
    score            INTEGER NOT NULL DEFAULT 0,
    repeat           INTEGER NOT NULL DEFAULT 0,
    started_year     INTEGER NOT NULL DEFAULT 0,
    started_month    INTEGER NOT NULL DEFAULT 0,
    started_day      INTEGER NOT NULL DEFAULT 0,
    completed_year   INTEGER NOT NULL DEFAULT 0,
    completed_month  INTEGER NOT NULL DEFAULT 0,
    completed_day    INTEGER NOT NULL DEFAULT 0,
    notes            TEXT NOT NULL DEFAULT '',
    private          INTEGER NOT NULL DEFAULT 0,
    updated_at       INTEGER NOT NULL DEFAULT 0,
    pending_delete   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX list_entry_status_idx ON list_entry(status);

CREATE TABLE anime_user (
    anime_id       INTEGER PRIMARY KEY,
    display_title  TEXT NOT NULL DEFAULT '',
    synonyms       TEXT NOT NULL DEFAULT '[]',
    folder         TEXT NOT NULL DEFAULT ''
);

CREATE TABLE update_queue (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    anime_id         INTEGER NOT NULL UNIQUE,
    action           TEXT NOT NULL CHECK (action IN ('add','update','delete')),
    dirty            INTEGER NOT NULL DEFAULT 0,
    patch            TEXT NOT NULL DEFAULT '{}',
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    attempts         INTEGER NOT NULL DEFAULT 0,
    last_error       TEXT,
    next_attempt_at  INTEGER NOT NULL DEFAULT 0,
    in_flight        INTEGER NOT NULL DEFAULT 0,
    in_flight_action TEXT
);

CREATE TABLE history (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    anime_id  INTEGER NOT NULL,
    time      INTEGER NOT NULL,
    kind      TEXT NOT NULL CHECK (kind IN ('add','update','remove')),
    episode   INTEGER,
    details   TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX history_time_idx ON history(time DESC, id DESC);
CREATE INDEX history_anime_idx ON history(anime_id);

CREATE TABLE search_cache (
    key         TEXT PRIMARY KEY,
    ids         TEXT NOT NULL,
    fetched_at  INTEGER NOT NULL
);

CREATE TABLE airing (
    anime_id    INTEGER NOT NULL,
    episode     INTEGER NOT NULL,
    airing_at   INTEGER NOT NULL,
    fetched_at  INTEGER NOT NULL,
    PRIMARY KEY (anime_id, episode)
);
CREATE INDEX airing_at_idx ON airing(airing_at);

CREATE TABLE mapping (
    anime_id    INTEGER PRIMARY KEY,
    data        TEXT NOT NULL,
    fetched_at  INTEGER NOT NULL
);

CREATE TABLE image_meta (
    url            TEXT PRIMARY KEY,
    etag           TEXT,
    last_modified  TEXT,
    path           TEXT NOT NULL DEFAULT '',
    bytes          INTEGER NOT NULL DEFAULT 0,
    fetched_at     INTEGER NOT NULL DEFAULT 0,
    failed_at      INTEGER
);

CREATE TABLE local_file (
    path      TEXT PRIMARY KEY,
    parsed    TEXT NOT NULL DEFAULT '{}',
    media_id  INTEGER,
    episode   INTEGER,
    kind      TEXT NOT NULL DEFAULT '',
    locked    INTEGER NOT NULL DEFAULT 0,
    ignored   INTEGER NOT NULL DEFAULT 0,
    mtime     INTEGER NOT NULL DEFAULT 0,
    size      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX local_file_media_idx ON local_file(media_id);
