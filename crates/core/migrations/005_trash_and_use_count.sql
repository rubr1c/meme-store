-- 005: a trash (deleted memes stay restorable for 30 days) and how often each meme is used
-- (the quick picker ranks by it).

ALTER TABLE items ADD COLUMN deleted_at INTEGER;
CREATE INDEX items_deleted ON items(deleted_at) WHERE deleted_at IS NOT NULL;

ALTER TABLE items ADD COLUMN use_count INTEGER NOT NULL DEFAULT 0;
-- Memes used before this version count as used once.
UPDATE items SET use_count = 1 WHERE last_used_at IS NOT NULL;
