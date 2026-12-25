-- Which version of the file reader filled in a model's details. A scan skips
-- files that haven't changed, so without this a fix to the reader would never
-- reach models indexed before it.
ALTER TABLE models ADD COLUMN details_version INTEGER NOT NULL DEFAULT 0;
