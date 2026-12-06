-- 003: a meme can be in several folders at once (one stored file, many folders).

CREATE TABLE item_folders (
    item_id   INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    added_at  INTEGER NOT NULL,
    PRIMARY KEY (item_id, folder_id)
) WITHOUT ROWID;
CREATE INDEX item_folders_by_folder ON item_folders(folder_id, item_id);

INSERT INTO item_folders (item_id, folder_id, added_at)
SELECT id, folder_id, added_at FROM items WHERE folder_id IS NOT NULL;

-- items.folder_id is no longer used (kept only because SQLite can't drop a foreign-key column).
UPDATE items SET folder_id = NULL WHERE folder_id IS NOT NULL;

CREATE TRIGGER bump_item_folders_insert AFTER INSERT ON item_folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_item_folders_update AFTER UPDATE ON item_folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_item_folders_delete AFTER DELETE ON item_folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
