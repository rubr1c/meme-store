-- 009: templates for the meme maker.

-- When the meme was made a template (NULL: it is not one). Templates are blank meme
-- pictures to start from: Add memes > From a template.
ALTER TABLE items ADD COLUMN template_at INTEGER;
-- Where the texts go on a template and how they look (JSON written by the meme maker),
-- so the next meme made from it starts with the same boxes. NULL: the usual top and bottom.
ALTER TABLE items ADD COLUMN template_layout TEXT;
CREATE INDEX items_template ON items(template_at) WHERE template_at IS NOT NULL;
