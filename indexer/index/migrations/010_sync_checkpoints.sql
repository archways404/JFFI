CREATE TABLE sync_checkpoints (
    root_id INTEGER PRIMARY KEY REFERENCES roots(id) ON DELETE CASCADE,
    path BLOB NOT NULL,
    journal BLOB NOT NULL,
    event_id INTEGER NOT NULL
);
