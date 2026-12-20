-- SQLite already uses the rowid (id) as the tie-breaker for this index.
DROP INDEX entries_filename_order;
CREATE INDEX entries_filename_order ON entries(lower(CAST(name AS TEXT)));
