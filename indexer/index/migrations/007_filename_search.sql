CREATE INDEX entries_filename_order ON entries(lower(CAST(name AS TEXT)), id, root_id);

CREATE VIRTUAL TABLE filename_search USING fts5(
    filename, tokenize = 'trigram case_sensitive 1', content = '', contentless_delete = 1
);

INSERT INTO filename_search(filename_search, rank) VALUES ('automerge', 8);
INSERT INTO filename_search(filename_search, rank) VALUES ('crisismerge', 32);

INSERT INTO filename_search(rowid, filename)
SELECT id, lower(CAST(name AS TEXT)) FROM entries;

CREATE TRIGGER filename_search_insert AFTER INSERT ON entries BEGIN
    INSERT INTO filename_search(rowid, filename) VALUES (new.id, lower(CAST(new.name AS TEXT)));
END;

CREATE TRIGGER filename_search_delete AFTER DELETE ON entries BEGIN
    DELETE FROM filename_search WHERE rowid = old.id;
END;

CREATE TRIGGER filename_search_rename AFTER UPDATE OF name ON entries WHEN old.name <> new.name BEGIN
    DELETE FROM filename_search WHERE rowid = old.id;
    INSERT INTO filename_search(rowid, filename) VALUES (new.id, lower(CAST(new.name AS TEXT)));
END;
