-- 006: GIFs from the picker's GIF search: the starred ones and those used lately. They are not
-- memes: no link to `items`, so they never show in the library and are never uploaded.

CREATE TABLE gifs (
    id           TEXT PRIMARY KEY,
    title        TEXT NOT NULL DEFAULT '',
    url          TEXT NOT NULL DEFAULT '',
    mp4          TEXT NOT NULL,
    gif          TEXT NOT NULL DEFAULT '',
    webp         TEXT NOT NULL DEFAULT '',
    width        INTEGER NOT NULL DEFAULT 0,
    height       INTEGER NOT NULL DEFAULT 0,
    favorited_at INTEGER,
    last_used_at INTEGER
);

-- Starring is worth a library backup; using one is not.
CREATE TRIGGER bump_gifs_insert AFTER INSERT ON gifs WHEN NEW.favorited_at IS NOT NULL
BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_gifs_update AFTER UPDATE ON gifs WHEN NEW.favorited_at IS NOT OLD.favorited_at
BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_gifs_delete AFTER DELETE ON gifs WHEN OLD.favorited_at IS NOT NULL
BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
