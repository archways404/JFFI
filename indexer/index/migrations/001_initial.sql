CREATE TABLE roots (
    id INTEGER PRIMARY KEY,
    path BLOB NOT NULL UNIQUE,
    generation INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE entries (
    id INTEGER PRIMARY KEY,
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    parent_id INTEGER REFERENCES entries(id) ON DELETE CASCADE,
    name BLOB NOT NULL,
    kind TEXT NOT NULL,
    size INTEGER,
    modified_ms INTEGER,
    extension TEXT,
    file_type TEXT,
    category TEXT NOT NULL,
    generation INTEGER NOT NULL
);

CREATE UNIQUE INDEX entries_identity ON entries(root_id, coalesce(parent_id, 0), name);
CREATE INDEX entries_parent ON entries(parent_id, root_id, generation);
CREATE INDEX entries_category ON entries(category, file_type);

CREATE TRIGGER entries_remove_former_children
AFTER UPDATE OF kind ON entries
WHEN old.kind = 'directory' AND new.kind <> 'directory'
BEGIN
    DELETE FROM entries WHERE parent_id = new.id;
END;
