-- 007: threads and forum posts are imported with their channel, and memes over the upload
-- limit get a smaller copy in the vault.

-- A thread (or forum post) has its own row, pointing at the channel it belongs to. `kind` is
-- Discord's channel type (15 forum and 16 media hold only threads, no messages of their own).
-- `threads_done` says a channel's old (archived) threads have all been listed.
ALTER TABLE import_cursors ADD COLUMN parent_id TEXT;
ALTER TABLE import_cursors ADD COLUMN kind INTEGER NOT NULL DEFAULT 0;
ALTER TABLE import_cursors ADD COLUMN threads_done INTEGER NOT NULL DEFAULT 0;
CREATE INDEX import_cursors_parent ON import_cursors(parent_id);

-- The copy on Discord is smaller than the file in the library (it was over the upload limit).
ALTER TABLE discord_refs ADD COLUMN shrunk INTEGER NOT NULL DEFAULT 0;
