-- Relative paths follow a volume if its mount point changes. An empty path
-- requests a whole-root check when a precise list isn't available.
CREATE TABLE access_retries (
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    path BLOB NOT NULL,
    PRIMARY KEY (root_id, path)
) WITHOUT ROWID;
