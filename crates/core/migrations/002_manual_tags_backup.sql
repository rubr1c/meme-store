-- 002: manual-only tags, big-file download lane, change counter for backups.

-- Tags are now only the ones you add yourself. The text read from images (OCR) is searched
-- directly, so the automatic keyword tags were duplicates of it.
DELETE FROM item_tags WHERE source = 'ocr';
DELETE FROM tags WHERE NOT EXISTS (SELECT 1 FROM item_tags it WHERE it.tag_id = tags.id);

-- Files over 25 MB download in their own lane, after the small ones.
UPDATE jobs SET kind = 'download_big'
 WHERE kind = 'download'
   AND json_extract(payload, '$.ref_id') IN (SELECT id FROM discord_refs WHERE size > 26214400);

-- The old size check rejected images that Discord's CDN re-encodes. Start those over.
UPDATE jobs SET status = 'queued', attempts = 0, next_run_at = 0, last_error = NULL
 WHERE kind IN ('download', 'download_big') AND last_error LIKE 'incomplete download%';

-- Bumped on every change that matters for a backup (not on job/queue churn).
CREATE TABLE change_counter (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    n  INTEGER NOT NULL
);
INSERT INTO change_counter (id, n) VALUES (1, 0);
CREATE TRIGGER bump_items_insert AFTER INSERT ON items BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_items_update AFTER UPDATE ON items BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_items_delete AFTER DELETE ON items BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_item_tags_insert AFTER INSERT ON item_tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_item_tags_update AFTER UPDATE ON item_tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_item_tags_delete AFTER DELETE ON item_tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_tags_insert AFTER INSERT ON tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_tags_update AFTER UPDATE ON tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_tags_delete AFTER DELETE ON tags BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_folders_insert AFTER INSERT ON folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_folders_update AFTER UPDATE ON folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_folders_delete AFTER DELETE ON folders BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_ocr_insert AFTER INSERT ON ocr BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_ocr_update AFTER UPDATE ON ocr BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_ocr_delete AFTER DELETE ON ocr BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_saved_searches_insert AFTER INSERT ON saved_searches BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_saved_searches_update AFTER UPDATE ON saved_searches BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_saved_searches_delete AFTER DELETE ON saved_searches BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_discord_refs_insert AFTER INSERT ON discord_refs BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_discord_refs_update AFTER UPDATE OF item_id ON discord_refs BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
CREATE TRIGGER bump_discord_refs_delete AFTER DELETE ON discord_refs BEGIN UPDATE change_counter SET n = n + 1 WHERE id = 1; END;
