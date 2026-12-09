-- 004: when each meme was last copied (for "Recent"), and pairs the user said aren't duplicates.

ALTER TABLE items ADD COLUMN last_used_at INTEGER;
CREATE INDEX items_last_used ON items(last_used_at) WHERE last_used_at IS NOT NULL;

CREATE TABLE not_duplicates (
    a INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    b INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    PRIMARY KEY (a, b)
) WITHOUT ROWID;
