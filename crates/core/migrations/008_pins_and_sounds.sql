-- 008: pins for the quick picker, and sounds as a kind of meme.

-- When the meme was pinned (NULL: not pinned). Pinned memes lead the quick picker, in the
-- order they were pinned.
ALTER TABLE items ADD COLUMN pinned_at INTEGER;
CREATE INDEX items_pinned ON items(pinned_at) WHERE pinned_at IS NOT NULL;

-- 'audio' becomes a kind: the CHECK on items.kind is widened by the Rust step of this
-- migration (db.rs, `allow_audio`), because SQLite cannot alter a CHECK in SQL.
