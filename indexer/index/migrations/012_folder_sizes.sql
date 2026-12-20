-- Directory sizes live on entries. Group the changes to siblings before
-- updating their ancestors once per transaction (see Store.commitEntries).
-- The table is empty outside a write transaction, including between
-- checkpoints that publish partially indexed roots to readers.
CREATE TABLE folder_deltas (
    id INTEGER PRIMARY KEY,
    bytes INTEGER NOT NULL
);

CREATE TRIGGER folder_size_insert AFTER INSERT ON entries
WHEN new.parent_id IS NOT NULL AND new.kind = 'file' AND new.size > 0
    AND (SELECT initializing = 0 FROM roots WHERE id = new.root_id)
BEGIN
    INSERT INTO folder_deltas VALUES (new.parent_id, new.size)
    ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
END;

-- A cascading delete has already removed the parent. Subtract the subtree
-- once, at its first surviving directory, even when replacing it with a file.
CREATE TRIGGER folder_size_delete AFTER DELETE ON entries
WHEN old.parent_id IS NOT NULL AND old.kind IN ('file', 'directory') AND old.size > 0
    AND (SELECT kind = 'directory' FROM entries WHERE id = old.parent_id)
    AND EXISTS (SELECT 1 FROM roots WHERE id = old.root_id
        AND (initializing = 0 OR old.id < (SELECT next_id FROM entry_id_state WHERE id = 1)))
BEGIN
    INSERT INTO folder_deltas VALUES (old.parent_id, -old.size)
    ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
END;

-- Ignore writes of the totals themselves. A kind change replaces the entire
-- previous contribution, including any children removed by the cascade.
-- A repeated name in the current first-scan batch is summed at checkpoint.
CREATE TRIGGER folder_size_change AFTER UPDATE OF size, kind ON entries
WHEN (old.kind <> new.kind OR (new.kind = 'file' AND old.size IS NOT new.size))
    AND old.parent_id IS new.parent_id
    AND (old.id < (SELECT next_id FROM entry_id_state WHERE id = 1)
        OR (SELECT initializing = 0 FROM roots WHERE id = new.root_id))
BEGIN
    DELETE FROM folder_deltas WHERE old.kind = 'directory' AND id = old.id;
    INSERT INTO folder_deltas
    SELECT new.parent_id,
        CASE WHEN new.kind = 'file' AND new.size > 0 THEN new.size ELSE 0 END
        - CASE WHEN old.kind IN ('file', 'directory') AND old.size > 0 THEN old.size ELSE 0 END
    WHERE new.parent_id IS NOT NULL
    ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
END;

-- Moving a tree transfers its saved total. Descendant root IDs may change
-- afterwards, but their immediate parent relationships stay the same.
CREATE TRIGGER folder_size_move AFTER UPDATE OF parent_id ON entries
WHEN old.parent_id IS NOT new.parent_id AND old.kind IN ('file', 'directory') AND old.size > 0
BEGIN
    INSERT INTO folder_deltas SELECT old.parent_id, -old.size WHERE old.parent_id IS NOT NULL
    ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
    INSERT INTO folder_deltas SELECT new.parent_id, new.size WHERE new.parent_id IS NOT NULL
    ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
END;
