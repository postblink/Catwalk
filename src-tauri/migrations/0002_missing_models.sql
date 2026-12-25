-- When a scan last failed to find this model's file. NULL means it is where we
-- expect it. A missing file keeps its row, so tags and notes survive an
-- unplugged drive; only the user removes it.
ALTER TABLE models ADD COLUMN missing_since TEXT;
