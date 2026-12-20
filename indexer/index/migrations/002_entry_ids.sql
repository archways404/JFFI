CREATE TABLE entry_id_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    next_id INTEGER NOT NULL
);

INSERT INTO entry_id_state(id, next_id)
SELECT 1, coalesce(max(id), 0) + 1 FROM entries;
