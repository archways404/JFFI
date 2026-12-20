CREATE VIRTUAL TABLE short_filename_search USING fts5(
    filename, tokenize = 'phlr_short_filename', content = '', contentless_delete = 1,
    detail = none
);

INSERT INTO short_filename_search(short_filename_search, rank) VALUES ('automerge', 8);
INSERT INTO short_filename_search(short_filename_search, rank) VALUES ('crisismerge', 32);

INSERT INTO short_filename_search(rowid, filename)
SELECT id, lower(CAST(name AS TEXT)) FROM entries;

CREATE TRIGGER short_filename_search_insert AFTER INSERT ON entries BEGIN
    INSERT INTO short_filename_search(rowid, filename) VALUES (new.id, lower(CAST(new.name AS TEXT)));
END;

CREATE TRIGGER short_filename_search_delete AFTER DELETE ON entries BEGIN
    DELETE FROM short_filename_search WHERE rowid = old.id;
END;

CREATE TRIGGER short_filename_search_rename AFTER UPDATE OF name ON entries WHEN old.name <> new.name BEGIN
    DELETE FROM short_filename_search WHERE rowid = old.id;
    INSERT INTO short_filename_search(rowid, filename) VALUES (new.id, lower(CAST(new.name AS TEXT)));
END;
