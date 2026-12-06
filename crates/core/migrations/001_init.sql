CREATE TABLE folders (
    id          INTEGER PRIMARY KEY,
    parent_id   INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
CREATE INDEX folders_parent ON folders(parent_id);

CREATE TABLE items (
    id           INTEGER PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('image','gif','video','text')),
    hash         TEXT UNIQUE,
    ext          TEXT NOT NULL DEFAULT '',
    size         INTEGER NOT NULL DEFAULT 0,
    width        INTEGER,
    height       INTEGER,
    duration_ms  INTEGER,
    title        TEXT NOT NULL DEFAULT '',
    note         TEXT NOT NULL DEFAULT '',
    text_body    TEXT NOT NULL DEFAULT '',
    source_name  TEXT NOT NULL DEFAULT '',
    folder_id    INTEGER REFERENCES folders(id) ON DELETE SET NULL,
    phash        INTEGER,
    favorite     INTEGER NOT NULL DEFAULT 0,
    has_thumb    INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    added_at     INTEGER NOT NULL
);
CREATE INDEX items_folder ON items(folder_id);
CREATE INDEX items_added ON items(added_at);
CREATE INDEX items_created ON items(created_at);

CREATE TABLE tags (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL UNIQUE COLLATE NOCASE
);

CREATE TABLE item_tags (
    item_id  INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    source   TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual','ocr','discord')),
    PRIMARY KEY (item_id, tag_id)
);
CREATE INDEX item_tags_tag ON item_tags(tag_id);

CREATE TABLE ocr (
    item_id     INTEGER PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
    text        TEXT NOT NULL,
    engine      TEXT NOT NULL,
    confidence  REAL,
    done_at     INTEGER NOT NULL
);

CREATE TABLE discord_refs (
    id              INTEGER PRIMARY KEY,
    item_id         INTEGER REFERENCES items(id) ON DELETE CASCADE,
    guild_id        TEXT NOT NULL,
    channel_id      TEXT NOT NULL,
    message_id      TEXT NOT NULL,
    attachment_id   TEXT NOT NULL UNIQUE,
    filename        TEXT NOT NULL DEFAULT '',
    size            INTEGER NOT NULL DEFAULT 0,
    cdn_url         TEXT NOT NULL,
    url_expires_at  INTEGER,
    origin          TEXT NOT NULL CHECK (origin IN ('imported','uploaded')),
    posted_at       INTEGER NOT NULL
);
CREATE INDEX discord_refs_item ON discord_refs(item_id);

CREATE TABLE jobs (
    id           INTEGER PRIMARY KEY,
    kind         TEXT NOT NULL,
    item_id      INTEGER REFERENCES items(id) ON DELETE CASCADE,
    payload      TEXT NOT NULL DEFAULT '{}',
    status       TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','done','failed')),
    attempts     INTEGER NOT NULL DEFAULT 0,
    next_run_at  INTEGER NOT NULL,
    last_error   TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);
CREATE INDEX jobs_pick ON jobs(status, kind, next_run_at);

CREATE TABLE import_cursors (
    channel_id      TEXT PRIMARY KEY,
    guild_id        TEXT NOT NULL,
    name            TEXT NOT NULL DEFAULT '',
    oldest_seen_id  TEXT,
    newest_seen_id  TEXT,
    backfill_done   INTEGER NOT NULL DEFAULT 0,
    watch           INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE saved_searches (
    id     INTEGER PRIMARY KEY,
    name   TEXT NOT NULL,
    query  TEXT NOT NULL
);

CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);

-- Standalone full-text index; rowid = items.id. Rebuilt per item by meme_core::fts.
CREATE VIRTUAL TABLE items_fts USING fts5(
    title, note, body, tags, ocr,
    tokenize = 'trigram'
);
