-- Exact extension filters can read matching files in the same folded-name,
-- rowid order as ordinary filename search, including names with equal case.
CREATE INDEX entries_extension_order ON entries(extension, lower(CAST(name AS TEXT)))
    WHERE kind = 'file' AND extension IS NOT NULL;
