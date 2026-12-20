-- Only non-ASCII filenames can acquire a different key. Refresh those
-- postings in place, keeping entry IDs, spelling and sync checkpoints.
CREATE TEMP TABLE changed_keys(id INTEGER PRIMARY KEY, key TEXT NOT NULL);
INSERT INTO changed_keys
SELECT id, phlr_fold(name) FROM entries NOT INDEXED
WHERE length(CAST(name AS BLOB)) <> length(CAST(name AS TEXT))
  AND phlr_fold(name) <> lower(CAST(name AS TEXT));

DELETE FROM filename_search WHERE rowid IN (SELECT id FROM changed_keys);
DELETE FROM short_filename_search WHERE rowid IN (SELECT id FROM changed_keys);
INSERT INTO filename_search(rowid, filename) SELECT id, key FROM changed_keys;
INSERT INTO short_filename_search(rowid, filename) SELECT id, key FROM changed_keys;
DROP TABLE changed_keys;

DROP TRIGGER filename_search_insert;
DROP TRIGGER short_filename_search_insert;
DROP TRIGGER filename_search_rename;
DROP TRIGGER short_filename_search_rename;

CREATE TRIGGER filename_search_insert AFTER INSERT ON entries BEGIN
    INSERT INTO filename_search(rowid, filename) VALUES (new.id, phlr_fold(new.name));
END;

CREATE TRIGGER short_filename_search_insert AFTER INSERT ON entries BEGIN
    INSERT INTO short_filename_search(rowid, filename) VALUES (new.id, phlr_fold(new.name));
END;

CREATE TRIGGER filename_search_rename AFTER UPDATE OF name ON entries WHEN old.name <> new.name BEGIN
    DELETE FROM filename_search WHERE rowid = old.id;
    INSERT INTO filename_search(rowid, filename) VALUES (new.id, phlr_fold(new.name));
END;

CREATE TRIGGER short_filename_search_rename AFTER UPDATE OF name ON entries WHEN old.name <> new.name BEGIN
    DELETE FROM short_filename_search WHERE rowid = old.id;
    INSERT INTO short_filename_search(rowid, filename) VALUES (new.id, phlr_fold(new.name));
END;

-- Prefix probes, dense infix scans and FTS counts must see the same key,
-- including on volumes where a displayed character spans multiple scalars.
DROP INDEX entries_filename_order;
DROP INDEX entries_extension_order;
CREATE INDEX entries_filename_order ON entries(phlr_fold(name));
CREATE INDEX entries_extension_order ON entries(extension, phlr_fold(name))
    WHERE kind = 'file' AND extension IS NOT NULL;
