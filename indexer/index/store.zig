const trace = @import("../trace.zig");
const std = @import("std");
const builtin = @import("builtin");
const sqlite = @import("sqlite");
const types = @import("file_types.zig");
const name_order = @import("name_order.zig");
const PageView = @import("page_view.zig");
const Checkpoint = @import("checkpoint.zig").Checkpoint;
const access = @import("access.zig");

const Store = @This();
const Error = error{ Sqlite, IndexBusy, UnsupportedSchema, OutOfMemory };
const latest_schema = 14;

db: *sqlite.sqlite3,

pub fn open(path: [:0]const u8, writable: bool) Error!Store {
    return openWithBusyTimeout(path, writable, 5000);
}

pub fn openWithBusyTimeout(path: [:0]const u8, writable: bool, milliseconds: c_int) Error!Store {
    const flags = if (writable) sqlite.SQLITE_OPEN_READWRITE | sqlite.SQLITE_OPEN_CREATE else sqlite.SQLITE_OPEN_READONLY;
    const store = try connect(path, flags, milliseconds);
    errdefer store.close();
    if (writable) {
        try store.exec("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;");
        if (try store.schemaVersion() != latest_schema) try store.migrate();
    } else {
        const version = try store.schemaVersion();
        if (version < 0 or version > latest_schema) return error.UnsupportedSchema;
    }
    return store;
}

fn connect(path: [:0]const u8, flags: c_int, milliseconds: c_int) Error!Store {
    trace.log("sqlite", "open writable={}", .{flags & sqlite.SQLITE_OPEN_READWRITE != 0});
    var handle: ?*sqlite.sqlite3 = null;
    // Each Store is confined to its owner. The directory reader only
    // exchanges metadata with the writer and never uses its connection.
    const result = sqlite.sqlite3_open_v2(path.ptr, &handle, flags | sqlite.SQLITE_OPEN_NOMUTEX, null);
    const db = handle orelse return error.Sqlite;
    const store: Store = .{ .db = db };
    errdefer store.close();
    try store.check(result);
    try store.check(sqlite.sqlite3_busy_timeout(db, milliseconds));
    try store.check(sqlite.jffi_register_short_filename_tokenizer(db));
    try store.check(sqlite.jffi_register_matcher(db));
    try store.check(sqlite.sqlite3_create_function(db, "jffi_priority", 3, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, Relevance.priority, null, null));
    try store.check(sqlite.sqlite3_create_function(db, "jffi_visible", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, Relevance.filter, null, null));
    if (builtin.os.tag == .windows) try store.check(sqlite.sqlite3_create_collation(db, "jffi_tie", sqlite.SQLITE_UTF8, null, name_order.tie));
    try store.check(sqlite.sqlite3_create_collation(db, "jffi_name", sqlite.SQLITE_UTF8, null, name_order.collate));
    try store.check(sqlite.sqlite3_create_function(db, "jffi_prefix", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DETERMINISTIC, null, prefixMatch, null, null));
    try store.check(sqlite.sqlite3_create_function(db, "jffi_contains", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DETERMINISTIC, null, containsMatch, null, null));
    try store.check(sqlite.sqlite3_create_function(db, "jffi_folder_bytes", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, FolderTotals.scalar, null, null));
    if (builtin.os.tag == .windows) try store.check(sqlite.sqlite3_create_function(db, "jffi_infix_probe", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, InfixPlan.Window.probe, null, null));
    if (builtin.os.tag == .windows) try store.check(sqlite.sqlite3_create_function(db, "jffi_seen", 2, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, Scan.wasSeen, null, null));
    if (builtin.os.tag == .windows) try store.check(sqlite.sqlite3_create_function(db, "jffi_top", 4, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, null, PageOrder.Top.step, PageOrder.Top.finish));
    if (builtin.os.tag == .windows) try store.check(sqlite.sqlite3_create_function(db, "jffi_best", 5, sqlite.SQLITE_UTF8 | sqlite.SQLITE_DIRECTONLY, null, null, PageOrder.Top.step, PageOrder.Top.finish));
    return store;
}

/// Replace the contents through SQLite. Unlinking the database or its WAL
/// under a search server would leave readers attached to the old index.
pub fn resetIndex(path: [:0]const u8) Error!void {
    const current = try connect(path, sqlite.SQLITE_OPEN_READWRITE | sqlite.SQLITE_OPEN_NOFOLLOW, 1500);
    defer current.close();
    if (try current.schemaVersion() != latest_schema) return error.UnsupportedSchema;
    const fresh = try Store.open(":memory:", true);
    defer fresh.close();
    {
        // Never initialize or overwrite an unrelated file, even if its
        // user_version happens to match. Reject additional user tables too.
        const schema = "SELECT type, name FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY type, name;";
        const actual = try current.prepare(schema);
        defer actual.close();
        const expected = try fresh.prepare(schema);
        defer expected.close();
        while (try expected.next()) {
            if (!try actual.next()) return error.UnsupportedSchema;
            inline for (0..2) |column| {
                if (!std.mem.eql(u8, actual.columnBytes(column).?, expected.columnBytes(column).?))
                    return error.UnsupportedSchema;
            }
        }
        if (try actual.next()) return error.UnsupportedSchema;
    }
    // Do not recycle IDs held by pins, tabs, open menus or queued watcher events.
    inline for (.{ "root_id_state", "entry_id_state" }) |table| {
        const old = try current.prepare("SELECT next_id FROM " ++ table ++ " WHERE id=1;");
        defer old.close();
        if (!try old.next()) return error.UnsupportedSchema;
        const next = old.columnInt(0) orelse return error.UnsupportedSchema;
        const write = try fresh.prepare("UPDATE " ++ table ++ " SET next_id=?1 WHERE id=1;");
        defer write.close();
        try write.bindInt(1, next);
        try write.finish();
    }
    const copy = sqlite.sqlite3_backup_init(current.db, "main", fresh.db, "main") orelse
        return current.failure(sqlite.sqlite3_errcode(current.db));
    const result = sqlite.sqlite3_backup_step(copy, -1);
    const finished = sqlite.sqlite3_backup_finish(copy);
    if (result != sqlite.SQLITE_DONE) return current.failure(result);
    try current.check(finished);
    // The change is committed. A long-lived reader may defer space reclamation.
    _ = sqlite.sqlite3_wal_checkpoint_v2(current.db, "main", sqlite.SQLITE_CHECKPOINT_TRUNCATE, null, null);
}

pub fn close(self: Store) void {
    _ = sqlite.sqlite3_close(self.db);
}

fn schemaVersion(self: Store) Error!i64 {
    const query = try self.prepare("PRAGMA user_version;");
    defer query.close();
    if (!try query.next()) return error.Sqlite;
    return sqlite.sqlite3_column_int64(query.handle, 0);
}

fn migrate(self: Store) Error!void {
    try self.exec("BEGIN IMMEDIATE;");
    errdefer self.rollback();
    const version = try self.schemaVersion();
    if (version < 0 or version > latest_schema) return error.UnsupportedSchema;
    if (version == 0) try self.exec(@embedFile("migrations/001_initial.sql"));
    if (version < 2) try self.exec(@embedFile("migrations/002_entry_ids.sql"));
    if (version < 3) try self.exec(@embedFile("migrations/003_drive_prompts.sql"));
    if (version < 4) try self.exec(@embedFile("migrations/004_root_ids.sql"));
    if (version < 5) try self.exec(@embedFile("migrations/005_drive_identity.sql"));
    if (version < 6) try self.exec(@embedFile("migrations/006_first_scan.sql"));
    if (version < 7) try self.exec(@embedFile("migrations/007_filename_search.sql"));
    if (version < 8) try self.exec(@embedFile("migrations/008_filename_order.sql"));
    if (version < 9) try self.exec(@embedFile("migrations/009_short_filename_search.sql"));
    if (version < 10) try self.exec(@embedFile("migrations/010_sync_checkpoints.sql"));
    if (version < 11) try self.exec(@embedFile("migrations/011_extension_order.sql"));
    if (version < 12) {
        try self.populateFolderSizes();
        try self.exec(@embedFile("migrations/012_folder_sizes.sql"));
    }
    if (version < 13) try self.exec(@embedFile("migrations/013_filename_keys.sql"));
    if (version < 14) {
        try self.exec(@embedFile("migrations/014_access_retries.sql"));
        // Older indexes don't know the paths they skipped. A restricted
        // upgrade gets one check after access returns, never on every launch.
        if (builtin.os.tag == .macos and version > 0 and access.check() == .limited)
            try self.exec("INSERT INTO access_retries SELECT id, X'' FROM roots WHERE initializing = 0;");
    }
    try self.exec(std.fmt.comptimePrint("PRAGMA user_version = {d};", .{latest_schema}));
    try self.exec("COMMIT;");
}

// Do one sequential read and one write per folder, not one write per file
// per ancestor. Moving a tree can leave children with IDs below their parent,
// so roll up leaves first and only use ID order for the final writes.
fn populateFolderSizes(self: Store) Error!void {
    const Subtotal = struct {
        parent: ?i64 = null,
        bytes: i64 = 0,
        pending: usize = 0,
    };
    const allocator = std.heap.smp_allocator;
    var folders: std.AutoHashMapUnmanaged(i64, Subtotal) = .empty;
    defer folders.deinit(allocator);
    var order: std.ArrayList(i64) = .empty;
    defer order.deinit(allocator);
    {
        const rows = try self.prepare("SELECT id, parent_id, kind = 'directory', CASE WHEN kind = 'file' THEN size END FROM entries NOT INDEXED;");
        defer rows.close();
        while (try rows.next()) {
            const parent = rows.columnInt(1);
            const directory = rows.columnInt(2).? != 0;
            if (directory) {
                const id = rows.columnInt(0).?;
                try order.append(allocator, id);
                const folder = try folders.getOrPutValue(allocator, id, .{});
                folder.value_ptr.parent = parent;
            }
            const id = parent orelse continue;
            const entry = try folders.getOrPutValue(allocator, id, .{});
            const folder = entry.value_ptr;
            if (directory) {
                folder.pending += 1;
            } else if (rows.columnInt(3)) |size| {
                if (size > 0) folder.bytes = std.math.add(i64, folder.bytes, size) catch return error.Sqlite;
            }
        }
    }
    if (folders.count() != order.items.len) return error.Sqlite;
    var remaining = order.items.len;
    for (order.items) |id| {
        var folder = folders.getPtr(id).?;
        while (folder.pending == 0) {
            folder.pending = std.math.maxInt(usize); // Already propagated.
            remaining -= 1;
            const parent = folders.getPtr(folder.parent orelse break).?;
            parent.bytes = std.math.add(i64, parent.bytes, folder.bytes) catch return error.Sqlite;
            parent.pending -= 1;
            folder = parent;
        }
    }
    if (remaining != 0) return error.Sqlite;
    const save = try self.prepare("UPDATE entries SET size = ?2 WHERE id = ?1 AND size IS NOT ?2;");
    defer save.close();
    for (order.items) |id| {
        const size = folders.get(id).?.bytes;
        try save.bindInt(1, id);
        try save.bindInt(2, size);
        try save.finish();
    }
}

// A changed folder may itself have moved or disappeared in this batch.
// Follow the final parent chain of each surviving folder. A removed tree
// already subtracted its previously committed total from its old parent.
// CROSS JOIN keeps the small delta table on the outside of the lookup,
// even on a fresh database where SQLite has no row count statistics.
pub fn commitEntries(self: Store) Error!void {
    try self.exec(
        \\WITH RECURSIVE changes(id, bytes) AS (
        \\    SELECT d.id, d.bytes FROM folder_deltas d CROSS JOIN entries e ON e.id = d.id
        \\    WHERE d.bytes <> 0 AND e.kind = 'directory'
        \\    UNION ALL
        \\    SELECT e.parent_id, c.bytes FROM changes c JOIN entries e ON e.id = c.id
        \\    WHERE e.parent_id IS NOT NULL
        \\)
        \\UPDATE entries SET size = size + totals.delta
        \\FROM (SELECT id, sum(bytes) AS delta FROM changes GROUP BY id) AS totals
        \\WHERE entries.id = totals.id AND totals.delta <> 0;
        \\DELETE FROM folder_deltas;
        \\COMMIT;
    );
}

pub const Entry = struct {
    name: []const u8,
    kind: std.Io.File.Kind,
    size: ?i64 = null,
    modified_ms: ?i64 = null,
    classification: types.Classification = .{},
};

pub const ScanMode = union(enum) { upsert, new_only, existing: i64 };

pub fn beginScan(self: Store, path: []const u8, identity: ?[]const u8, mode: ScanMode, walk_once: bool, alias: ?[]const u8) Error!?Scan {
    try self.exec("BEGIN IMMEDIATE;");
    errdefer self.rollback();

    var key: [96]u8 = undefined;
    const stored_path = if (identity) |id| try volumeKey(&key, id) else path;
    if (alias) |old| {
        std.debug.assert(identity == null and mode == .upsert);
        // Keep existing root and entry IDs. A pre-existing long-path row
        // wins, and an interrupted rescan rolls this update back as well.
        const adopt = try self.prepare("UPDATE OR IGNORE roots SET path = ?1 WHERE path = ?2 AND volume_id IS NULL;");
        defer adopt.close();
        try adopt.bindBlob(1, path);
        try adopt.bindBlob(2, old);
        try adopt.finish();
    }
    if (identity != null and mode == .upsert) {
        const adopt = try self.prepare("UPDATE OR IGNORE roots SET path = ?1, volume_id = ?2, mount_path = ?3 WHERE path = ?3 AND volume_id IS NULL;");
        defer adopt.close();
        try adopt.bindBlob(1, stored_path);
        try adopt.bindOptionalBlob(2, identity);
        try adopt.bindBlob(3, path);
        try adopt.finish();
    }

    const root = try self.prepare(switch (mode) {
        .upsert, .new_only =>
        \\INSERT INTO roots(id, path, volume_id, mount_path, initializing)
        \\VALUES ((SELECT next_id FROM root_id_state WHERE id = 1), ?1, ?3, CASE WHEN ?3 IS NOT NULL THEN ?4 END, 1)
        \\ON CONFLICT(path) DO UPDATE SET generation = generation + 1, online = 1, mount_path = excluded.mount_path WHERE ?2
        \\RETURNING id, generation;
        ,
        .existing =>
        \\UPDATE roots SET generation = generation + 1, online = 1, mount_path = CASE WHEN ?3 IS NOT NULL THEN ?4 END
        \\WHERE path = ?1 AND id = ?2 AND volume_id IS ?3 AND initializing = 0
        \\RETURNING id, generation;
        ,
    });
    defer root.close();
    try root.bindBlob(1, stored_path);
    try root.bindInt(2, switch (mode) {
        .upsert => 1,
        .new_only => 0,
        .existing => |id| id,
    });
    try root.bindOptionalBlob(3, identity);
    try root.bindBlob(4, path);
    if (!try root.next()) {
        self.rollback();
        return null;
    }
    const root_id = sqlite.sqlite3_column_int64(root.handle, 0);
    const generation = sqlite.sqlite3_column_int64(root.handle, 1);
    try root.finish();
    if (generation == 1) try self.exec("UPDATE root_id_state SET next_id = next_id + 1 WHERE id = 1;");

    const next_id = try self.nextEntryId();
    const insert =
        \\INSERT INTO entries(root_id, parent_id, name, kind, size, modified_ms, extension, file_type, category, generation, id)
        \\VALUES (?1, ?2, ?3, ?4, ?5, ?6, lower(?7), ?8, ?9, ?10, ?11)
    ;
    const upsert = insert ++ " " ++
        \\ON CONFLICT DO UPDATE SET kind = excluded.kind,
        \\    size = CASE WHEN entries.kind = 'directory' AND excluded.kind = 'directory' THEN entries.size ELSE excluded.size END,
        \\    modified_ms = excluded.modified_ms, extension = excluded.extension, file_type = excluded.file_type,
        \\    category = excluded.category, generation = excluded.generation
        \\RETURNING id;
    ;
    // First scans assign IDs themselves. Avoid building a RETURNING result
    // for every new row. Reconciliation still needs the actual existing ID.
    const write = try self.prepare(if (generation == 1) insert ++ " ON CONFLICT DO NOTHING;" else upsert);
    errdefer write.close();
    // On a repeat walk, writing a fresh generation to every unchanged row
    // dirties the entire table and its parent index. Incremental events can
    // visit a directory repeatedly, so they keep the regular generation check.
    const reuse = walk_once and generation != 1;
    // IDs are never recycled. Use at most 4 MiB to mark existing rows on
    // Windows, retaining the temporary table for larger or sparse ID spaces.
    var seen: std.bit_set.Dynamic = .{};
    if (builtin.os.tag == .windows and reuse and next_id > 0 and next_id <= 32 * 1024 * 1024) {
        seen = std.bit_set.Dynamic.initEmpty(std.heap.smp_allocator, @intCast(next_id)) catch .{};
    }
    errdefer seen.deinit(std.heap.smp_allocator);
    const unchanged = if (reuse) query: {
        if (seen.capacity() != 0) break :query try self.prepare(Scan.existing_rows ++
            "WHERE root_id = ?1 AND coalesce(parent_id, 0) = coalesce(?2, 0) AND name = ?3;");
        const match =
            \\SELECT id FROM entries
            \\WHERE root_id = ?1 AND coalesce(parent_id, 0) = coalesce(?2, 0) AND name = ?3
            \\AND kind = ?4 AND (kind = 'directory' OR size IS ?5) AND modified_ms IS ?6
            \\AND extension IS lower(?7) AND file_type IS ?8 AND category = ?9;
        ;
        try self.exec("CREATE TEMP TABLE scan_seen(id INTEGER PRIMARY KEY);");
        break :query try self.prepare("INSERT OR IGNORE INTO temp.scan_seen(id) " ++ match);
    } else null;
    errdefer if (unchanged) |query| query.close();
    if (unchanged) |query| try query.bindInt(1, root_id);
    const stale = "DELETE FROM entries WHERE root_id = ?1 AND parent_id IS ?2 AND generation <> ?3";
    const prune = try self.prepare(if (seen.capacity() != 0)
        stale ++ " AND NOT jffi_seen(?4, id);"
    else if (reuse)
        stale ++ " AND id NOT IN temp.scan_seen;"
    else
        stale ++ ";");
    errdefer prune.close();
    try write.bindInt(1, root_id);
    try write.bindInt(10, generation);
    try prune.bindInt(1, root_id);
    try prune.bindInt(3, generation);
    if (generation == 1) {
        if (builtin.os.tag == .macos or builtin.os.tag == .windows) {
            // Avoid flushing many small FTS segments within each scan batch.
            try self.exec("INSERT INTO filename_search(filename_search, rank) VALUES('hashsize', 8388608);");
            try self.exec("INSERT INTO short_filename_search(short_filename_search, rank) VALUES('hashsize', 8388608);");
        }
        try self.check(sqlite.jffi_batch_filename_inserts(self.db, 1));
    }
    return .{
        .store = self,
        .root_id = root_id,
        .write = write,
        .prune = prune,
        .unchanged = unchanged,
        .seen = seen,
        .next_id = next_id,
        .batch_start = next_id,
        .initializing = generation == 1,
    };
}

fn nextEntryId(self: Store) Error!i64 {
    const query = try self.prepare("SELECT next_id FROM entry_id_state WHERE id = 1;");
    defer query.close();
    if (!try query.next()) return error.Sqlite;
    return query.columnInt(0) orelse error.Sqlite;
}

/// Read the previous snapshot once, before a manual reindex visits the first file.
/// The root prefix of the entries index avoids a second walk of the filesystem.
pub fn previousEntries(self: Store, root_id: i64) Error!?u64 {
    const query = try self.prepare("SELECT count(*) FROM entries WHERE root_id = ?1;");
    defer query.close();
    try query.bindInt(1, root_id);
    if (!try query.next()) return error.Sqlite;
    const count = query.columnInt(0) orelse return error.Sqlite;
    return if (count > 0) @intCast(count) else null;
}

pub fn discardInterrupted(self: Store) Error!bool {
    try self.exec("DELETE FROM roots WHERE initializing = 1;");
    return sqlite.sqlite3_changes(self.db) != 0;
}

pub fn needsStartupWrite(self: Store) Error!bool {
    // A paused profile has no sync writer to upgrade it. Avoid taking the
    // write lock for healthy, up-to-date indexes (or uninitialized files).
    const version = try self.schemaVersion();
    if (version != latest_schema) return version > 0;
    const query = try self.prepare("SELECT 1 FROM roots WHERE initializing = 1 LIMIT 1;");
    defer query.close();
    return query.next();
}

/// Opt-in, per-scan measurements. Only read the clock at batch boundaries.
pub const ScanStats = struct {
    io: std.Io,
    batches: usize = 0,
    search_ns: i96 = 0,
    commit_ns: i96 = 0,
    initial_writes: i64,

    fn writes(store: Store) i64 {
        var current: i64 = 0;
        var high: i64 = 0;
        _ = sqlite.sqlite3_db_status64(store.db, sqlite.SQLITE_DBSTATUS_CACHE_WRITE, &current, &high, 0);
        return current;
    }

    pub fn init(io: std.Io, store: Store) ScanStats {
        return .{ .io = io, .initial_writes = writes(store) };
    }

    fn now(self: ScanStats) i96 {
        return std.Io.Clock.awake.now(self.io).toNanoseconds();
    }

    pub fn report(self: ScanStats, store: Store) void {
        std.debug.print("batches={d} search_insert_ms={d} commit_ms={d} cache_pages_written={d}\n", .{
            self.batches, @divTrunc(self.search_ns, std.time.ns_per_ms), @divTrunc(self.commit_ns, std.time.ns_per_ms), writes(store) - self.initial_writes,
        });
    }
};

pub const Scan = struct {
    stats: ?*ScanStats = null,
    store: Store,
    root_id: i64,
    write: Statement,
    prune: Statement,
    unchanged: ?Statement,
    seen: std.bit_set.Dynamic,
    cursor: ?Statement = null,
    refresh: ?Statement = null,
    retime: ?Statement = null,
    last_lookup: ?i64 = null,
    adjacent: u8 = 0,
    reading: bool = false,
    find_dir: ?Statement = null,
    remove: ?Statement = null,
    next_id: i64,
    batch_start: i64,
    initializing: bool,
    committed: bool = false,

    pub fn close(self: *Scan) void {
        self.write.close();
        self.prune.close();
        self.seen.deinit(std.heap.smp_allocator);
        if (self.cursor) |query| query.close();
        if (self.refresh) |query| query.close();
        if (self.retime) |query| query.close();
        if (self.unchanged) |query| query.close();
        if (self.find_dir) |query| query.close();
        if (self.remove) |query| query.close();
        if (!self.committed) self.store.rollback();
        if (self.initializing) self.store.check(sqlite.jffi_batch_filename_inserts(self.store.db, 0)) catch {};
    }

    pub fn commit(self: *Scan) Error!void {
        try self.resetCursor();
        if (self.unchanged != null and self.seen.capacity() == 0) try self.store.exec("DROP TABLE temp.scan_seen;");
        if (self.initializing) {
            const finish = try self.store.prepare("UPDATE roots SET initializing = 0 WHERE id = ?1;");
            defer finish.close();
            try finish.bindInt(1, self.root_id);
            try finish.finish();
        }
        try self.commitBatch();
    }

    pub fn checkpoint(self: *Scan) Error!void {
        try self.commitBatch();
        try self.store.exec("BEGIN IMMEDIATE;");
        self.committed = false;
        self.next_id = try self.store.nextEntryId();
        self.batch_start = self.next_id;
    }

    fn commitBatch(self: *Scan) Error!void {
        // Keep search indexes and sizes atomic with the rows they cover. Another
        // writer may allocate IDs between checkpoints, so start a fresh range.
        // Use the rowid B-tree directly. Without NOT INDEXED, SQLite can scan
        // the entire root's identity index and sort it at every checkpoint.
        if (self.initializing and self.next_id > self.batch_start) {
            // Group newly indexed files once, including any refreshed duplicate
            // names. Changes to previously published IDs use the normal triggers.
            const sizes = try self.store.prepare(
                \\INSERT INTO folder_deltas (id, bytes)
                \\SELECT parent_id, sum(size) FROM entries NOT INDEXED
                \\WHERE id >= ?1 AND id < ?2 AND root_id = ?3 AND kind = 'file'
                \\AND size > 0 AND parent_id IS NOT NULL GROUP BY parent_id
                \\ON CONFLICT(id) DO UPDATE SET bytes = bytes + excluded.bytes;
            );
            defer sizes.close();
            try sizes.bindInt(1, self.batch_start);
            try sizes.bindInt(2, self.next_id);
            try sizes.bindInt(3, self.root_id);
            try sizes.finish();

            const start = if (self.stats) |stats| stats.now() else 0;
            defer if (self.stats) |stats| {
                stats.search_ns += stats.now() - start;
            };
            inline for (.{ "filename_search", "short_filename_search" }) |table| {
                const index = try self.store.prepare("INSERT INTO " ++ table ++ "(rowid, filename) " ++
                    "SELECT id, phlr_fold(name) FROM entries NOT INDEXED WHERE id >= ?1 AND id < ?2 AND root_id = ?3 ORDER BY id;");
                defer index.close();
                try index.bindInt(1, self.batch_start);
                try index.bindInt(2, self.next_id);
                try index.bindInt(3, self.root_id);
                try index.finish();
            }
        }
        const update = try self.store.prepare("UPDATE entry_id_state SET next_id = ?1 WHERE id = 1;");
        defer update.close();
        try update.bindInt(1, self.next_id);
        try update.finish();
        const start = if (self.stats) |stats| stats.now() else 0;
        try self.store.commitEntries();
        if (self.stats) |stats| {
            stats.commit_ns += stats.now() - start;
            stats.batches += 1;
        }
        self.committed = true;
    }

    fn bindEntry(query: Statement, parent: ?i64, entry: Entry) Error!void {
        try query.bindInt(2, parent);
        try query.bindBlob(3, entry.name);
        try query.bindTag(4, entry.kind);
        try query.bindInt(5, if (entry.kind == .directory) 0 else entry.size);
        try query.bindInt(6, entry.modified_ms);
        try query.bindText(7, entry.classification.extension);
        try query.bindText(8, entry.classification.file_type);
        try query.bindTag(9, entry.classification.category);
    }

    fn sameNumber(query: Statement, col: c_int, expected: ?i64) bool {
        return switch (sqlite.sqlite3_column_type(query.handle, col)) {
            sqlite.SQLITE_NULL => expected == null,
            sqlite.SQLITE_INTEGER => sqlite.sqlite3_column_int64(query.handle, col) == expected,
            else => false,
        };
    }

    fn sameText(query: Statement, col: c_int, expected: ?[]const u8) bool {
        const value = expected orelse return sqlite.sqlite3_column_type(query.handle, col) == sqlite.SQLITE_NULL;
        return sqlite.sqlite3_column_type(query.handle, col) == sqlite.SQLITE_TEXT and
            std.mem.eql(u8, query.requiredBytes(col), value);
    }

    // Same predicates as the unchanged lookup, including SQLite's ASCII
    // lower() for extensions. IDs predict the next row but never identify it.
    fn sameIdentityAndType(self: *Scan, q: Statement, parent: ?i64, entry: Entry) bool {
        if (!sameNumber(q, 1, self.root_id) or !sameNumber(q, 2, parent) or
            sqlite.sqlite3_column_type(q.handle, 3) != sqlite.SQLITE_BLOB or
            !std.mem.eql(u8, q.requiredBytes(3), entry.name) or
            !sameText(q, 4, @tagName(entry.kind)) or
            !sameText(q, 8, entry.classification.file_type) or
            !sameText(q, 9, @tagName(entry.classification.category))) return false;
        const ext = entry.classification.extension orelse return q.columnBytes(7) == null;
        if (sqlite.sqlite3_column_type(q.handle, 7) != sqlite.SQLITE_TEXT) return false;
        const stored = q.requiredBytes(7);
        if (ext.len != stored.len) return false;
        for (stored, ext) |a, b| if (a != std.ascii.toLower(b)) return false;
        return true;
    }

    // The bitmap protects a verified ID from pruning for this entire
    // walk. Keep its generation so a metadata edit leaves entries_parent
    // untouched. The usual size trigger propagates file length changes.
    fn refreshMetadata(self: *Scan, id: i64, entry: Entry, resize: bool) Error!void {
        // Timestamp-only edits can skip the UPDATE OF size trigger entirely.
        const slot = if (resize) &self.refresh else &self.retime;
        if (slot.* == null) slot.* = try self.store.prepare(if (resize)
            "UPDATE entries SET modified_ms = ?2, size = ?3 WHERE id = ?1;"
        else
            "UPDATE entries SET modified_ms = ?2 WHERE id = ?1;");
        const update = slot.*.?;
        try update.bindInt(1, id);
        try update.bindInt(2, entry.modified_ms);
        if (resize) try update.bindInt(3, entry.size);
        try update.finish();
        if (sqlite.sqlite3_changes(self.store.db) != 1) return error.Sqlite;
    }

    fn resetCursor(self: *Scan) Error!void {
        if (self.reading) try self.store.check(sqlite.sqlite3_reset(self.cursor.?.handle));
        self.reading = false;
        self.last_lookup = null;
        self.adjacent = 0;
    }

    fn markSeen(self: *Scan, id: i64) bool {
        // A duplicate or newly allocated ID takes the normal update path.
        // Its current generation already protects it from pruning.
        if (id < 0 or id >= self.seen.capacity() or self.seen.isSet(@intCast(id))) return false;
        self.seen.set(@intCast(id));
        return true;
    }

    const existing_rows = "SELECT id, root_id, parent_id, name, kind, size, modified_ms, extension, file_type, category FROM entries ";

    fn reuseKnown(self: *Scan, q: Statement, parent: ?i64, entry: Entry) Error!?i64 {
        if (!try q.next() or !self.sameIdentityAndType(q, parent, entry)) return null;
        const id = sqlite.sqlite3_column_int64(q.handle, 0);
        if (!self.markSeen(id)) return null;
        const resize = entry.kind != .directory and !sameNumber(q, 5, entry.size);
        if (resize or !sameNumber(q, 6, entry.modified_ms)) {
            try self.store.check(sqlite.sqlite3_reset(q.handle));
            try self.refreshMetadata(id, entry, resize);
            if (self.reading) try q.bindInt(1, id);
        }
        return id;
    }

    fn reuseEntry(self: *Scan, lookup: Statement, parent: ?i64, entry: Entry) Error!?i64 {
        if (self.seen.capacity() == 0) {
            try bindEntry(lookup, parent, entry);
            try lookup.finish();
            return if (sqlite.sqlite3_changes(self.store.db) == 1)
                sqlite.sqlite3_last_insert_rowid(self.store.db)
            else
                null;
        }
        if (self.reading) {
            if (try self.reuseKnown(self.cursor.?, parent, entry)) |id| {
                self.last_lookup = id;
                return id;
            }
            try self.resetCursor();
        }
        try lookup.bindInt(2, parent);
        try lookup.bindBlob(3, entry.name);
        const found = try self.reuseKnown(lookup, parent, entry);
        try self.store.check(sqlite.sqlite3_reset(lookup.handle));
        const id = found orelse return null;
        try self.followId(id);
        return id;
    }

    // Both an exact lookup and an update can establish the order, even
    // when an entire directory has new timestamps. The next row still
    // needs a full identity check before it can be used.
    fn followId(self: *Scan, id: i64) Error!void {
        self.adjacent = if (self.last_lookup == id - 1) self.adjacent + 1 else 1;
        if (self.adjacent == 4) {
            if (self.cursor == null) self.cursor = try self.store.prepare(existing_rows ++ "NOT INDEXED WHERE id > ?1 ORDER BY id;");
            try self.cursor.?.bindInt(1, id);
            self.reading = true;
        }
        self.last_lookup = id;
    }

    pub fn record(self: *Scan, parent: ?i64, entry: Entry) Error!i64 {
        if (self.unchanged) |lookup| {
            if (try self.reuseEntry(lookup, parent, entry)) |id| return id;
            std.debug.assert(!self.reading);
        }
        const query = self.write;
        try bindEntry(query, parent, entry);
        try query.bindInt(11, self.next_id);
        if (self.initializing) {
            try query.finish();
            if (sqlite.sqlite3_changes(self.store.db) == 0) {
                // A live directory may yield the same name twice. Preserve
                // the existing ID and refresh metadata as in reconciliation.
                const existing = try self.store.prepare(
                    \\UPDATE entries SET kind=?4, size=CASE WHEN kind='directory' AND ?4='directory' THEN size ELSE ?5 END,
                    \\    modified_ms=?6, extension=lower(?7), file_type=?8, category=?9
                    \\WHERE root_id=?1 AND coalesce(parent_id, 0)=coalesce(?2, 0) AND name=?3 RETURNING id;
                );
                defer existing.close();
                try existing.bindInt(1, self.root_id);
                try bindEntry(existing, parent, entry);
                if (!try existing.next()) return error.Sqlite;
                const id = existing.columnInt(0) orelse return error.Sqlite;
                try existing.finish();
                return id;
            }
            const id = self.next_id;
            self.next_id = std.math.add(i64, id, 1) catch return error.Sqlite;
            return id;
        }
        if (!try query.next()) return error.Sqlite;
        const id = sqlite.sqlite3_column_int64(query.handle, 0);
        try query.finish();
        if (id == self.next_id) {
            self.next_id = std.math.add(i64, self.next_id, 1) catch return error.Sqlite;
            self.last_lookup = null;
        } else if (self.markSeen(id)) {
            try self.followId(id);
        }
        return id;
    }

    const seen_tag = "jffi.scan_seen";

    fn wasSeen(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
        const ptr = sqlite.sqlite3_value_pointer(args[0], seen_tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing scan state", -1);
        const seen: *const std.bit_set.Dynamic = @ptrCast(@alignCast(ptr));
        const id = sqlite.sqlite3_value_int64(args[1]);
        sqlite.sqlite3_result_int(ctx, @intFromBool(id >= 0 and id < seen.capacity() and seen.isSet(@intCast(id))));
    }

    pub fn pruneChildren(self: *Scan, parent: ?i64) Error!void {
        // The next sibling often follows the completed subtree in ID
        // order. Release the read before deleting stale rows, then seek
        // from the last verified ID and check the next entry as usual.
        if (self.reading) try self.store.check(sqlite.sqlite3_reset(self.cursor.?.handle));
        try self.prune.bindInt(2, parent);
        // Bind after beginScan has returned its value to the owner. The
        // statement is finalized before releasing the bits, even on failure.
        if (self.seen.capacity() != 0) {
            try self.store.check(sqlite.sqlite3_bind_pointer(self.prune.handle, 4, &self.seen, seen_tag, null));
        }
        try self.prune.finish();
        if (self.reading) try self.cursor.?.bindInt(1, self.last_lookup.?);
    }

    // Sample the previous root listing to size the reader pool. Every
    // name still comes from disk. Small trees need few concurrent opens.
    pub fn subtreeReaders(self: Scan, maximum: usize) Error!usize {
        const query = try self.store.prepare(
            \\SELECT count(*) FROM (
            \\    SELECT kind FROM entries WHERE parent_id IS NULL AND root_id = ?1 LIMIT 64
            \\) WHERE kind = 'directory';
        );
        defer query.close();
        try query.bindInt(1, self.root_id);
        if (!try query.next()) return error.Sqlite;
        const folders = query.columnInt(0).?;
        if (folders < 4) return 1;
        if (folders < 16) return 4;
        const readers = @min(maximum, (std.Thread.getCpuCount() catch 4) / 2);
        if (readers <= 4) return 4;
        // The root prefix of the identity index bounds this probe.
        const large = try self.store.prepare("SELECT 1 FROM entries WHERE root_id = ?1 LIMIT 1 OFFSET 4095;");
        defer large.close();
        try large.bindInt(1, self.root_id);
        return if (try large.next()) readers else 4;
    }

    // Keep these statements lazy. A full drive scan never needs them, while
    // a burst of file events can reuse the same bindings thousands of times.
    pub fn findDirectory(self: *Scan, parent: ?i64, name: []const u8) Error!?i64 {
        if (self.find_dir == null) {
            self.find_dir = try self.store.prepare("SELECT id FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 AND name = ?3 AND kind = 'directory';");
            try self.find_dir.?.bindInt(1, self.root_id);
        }
        const query = self.find_dir.?;
        try query.bindInt(2, parent orelse 0);
        try query.bindBlob(3, name);
        const id = if (try query.next()) query.columnInt(0) else null;
        try self.store.check(sqlite.sqlite3_reset(query.handle));
        return id;
    }

    pub fn removeEntry(self: *Scan, parent: ?i64, name: []const u8) Error!bool {
        if (self.remove == null) {
            self.remove = try self.store.prepare("DELETE FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 AND name = ?3;");
            try self.remove.?.bindInt(1, self.root_id);
        }
        const query = self.remove.?;
        try query.bindInt(2, parent orelse 0);
        try query.bindBlob(3, name);
        try query.finish();
        return sqlite.sqlite3_changes(self.store.db) != 0;
    }
};

/// Called only inside the scan transaction. A full walk supersedes old
/// misses. Normal event batches may add paths but cannot acknowledge them.
pub fn saveAccessRetries(self: Store, id: i64, misses: *access.Misses, replace: bool) Error!void {
    if (replace) try self.clearAccessRetries(id);
    if (misses.paths.count() == 0) return;
    const insert = try self.prepare("INSERT OR IGNORE INTO access_retries(root_id, path) VALUES (?1, ?2);");
    defer insert.close();
    try insert.bindInt(1, id);
    var paths = misses.paths.keyIterator();
    while (paths.next()) |path| {
        try insert.bindBlob(2, path.*);
        try insert.finish();
    }
    if (replace) return;
    // Bound the combined queue across many small batches, too.
    const count = try self.prepare("SELECT count(*), min(path) FROM access_retries WHERE root_id = ?1;");
    defer count.close();
    try count.bindInt(1, id);
    if (!try count.next()) return error.Sqlite;
    const whole = count.columnInt(0).? > access.max_paths or count.columnBytes(1).?.len == 0;
    try count.finish();
    if (whole) {
        try self.clearAccessRetries(id);
        try insert.bindBlob(2, "");
        try insert.finish();
    }
}

fn clearAccessRetries(self: Store, id: i64) Error!void {
    const query = try self.prepare("DELETE FROM access_retries WHERE root_id = ?1;");
    defer query.close();
    try query.bindInt(1, id);
    try query.finish();
}

/// A restricted process may get no journal events for protected locations.
/// Keep any more precise list from a previous scan in preference to a full walk.
pub fn rememberAccessGap(self: Store, id: i64) Error!void {
    const query = try self.prepare(
        \\INSERT INTO access_retries(root_id, path)
        \\SELECT id, X'' FROM roots WHERE id = ?1 AND online AND NOT initializing
        \\AND NOT EXISTS (SELECT 1 FROM access_retries WHERE root_id = ?1);
    );
    defer query.close();
    try query.bindInt(1, id);
    try query.finish();
}

pub fn pendingAccessRoots(self: Store, allocator: std.mem.Allocator) ![]const i64 {
    const query = try self.prepare(
        \\SELECT id FROM roots WHERE online AND NOT initializing
        \\AND EXISTS (SELECT 1 FROM access_retries WHERE root_id = roots.id);
    );
    defer query.close();
    var roots: std.ArrayList(i64) = .empty;
    while (try query.next()) try roots.append(allocator, query.columnInt(0).?);
    return roots.items;
}

pub fn accessPaths(self: Store, allocator: std.mem.Allocator, id: i64) ![]const []const u8 {
    const query = try self.prepare("SELECT path FROM access_retries WHERE root_id = ?1 ORDER BY path;");
    defer query.close();
    try query.bindInt(1, id);
    var paths: std.StringArrayHashMapUnmanaged(void) = .empty;
    rows: while (try query.next()) {
        const path = query.columnBytes(0).?;
        if (std.fs.path.isAbsolute(path) or std.mem.indexOfScalar(u8, path, 0) != null) return error.Sqlite;
        // A subtree check will already visit its queued descendants.
        var parent = std.fs.path.dirname(path);
        while (parent) |ancestor| : (parent = std.fs.path.dirname(ancestor)) {
            if (paths.contains(ancestor)) continue :rows;
        }
        try paths.put(allocator, try allocator.dupe(u8, path), {});
        if (path.len == 0) break;
    }
    return paths.keys();
}

pub fn loadCheckpoint(self: Store, root: Root) Error!?Checkpoint {
    const query = try self.prepare("SELECT journal, event_id FROM sync_checkpoints WHERE root_id = ?1 AND path = ?2;");
    defer query.close();
    try query.bindInt(1, root.id);
    try query.bindBlob(2, root.path);
    if (!try query.next()) return null;
    const journal = query.columnBytes(0) orelse return null;
    if (journal.len != 16) return null;
    return .{ .journal = journal[0..16].*, .event_id = query.columnInt(1).? };
}

pub fn saveCheckpoint(self: Store, root_id: i64, path: []const u8, value: ?Checkpoint) Error!void {
    if (value) |checkpoint| {
        const query = try self.prepare(
            \\INSERT INTO sync_checkpoints (root_id, path, journal, event_id) VALUES (?1, ?2, ?3, ?4)
            \\ON CONFLICT(root_id) DO UPDATE SET path = excluded.path, journal = excluded.journal, event_id = excluded.event_id
            \\WHERE path <> excluded.path OR journal <> excluded.journal OR event_id < excluded.event_id;
        );
        defer query.close();
        try query.bindInt(1, root_id);
        try query.bindBlob(2, path);
        try query.bindBlob(3, &checkpoint.journal);
        try query.bindInt(4, checkpoint.event_id);
        try query.finish();
    } else {
        const query = try self.prepare("DELETE FROM sync_checkpoints WHERE root_id = ?1;");
        defer query.close();
        try query.bindInt(1, root_id);
        try query.finish();
    }
}

pub const Root = struct {
    id: i64,
    path: [:0]const u8,
    identity: ?[]const u8 = null,
    online: bool = true,
    initializing: bool = false,
};

// The leading NUL distinguishes an internal volume key from every native path.
fn volumeKey(buffer: []u8, identity: []const u8) Error![]const u8 {
    return std.fmt.bufPrint(buffer, "\x00volume:{s}", .{identity}) catch error.Sqlite;
}

const root_columns = "id, coalesce(mount_path, path), volume_id, online, initializing";
const v5_root_columns = "id, coalesce(mount_path, path), volume_id, online, 0";
const legacy_root_columns = "id, path, NULL, 1, 0";

pub fn findRoot(self: Store, allocator: std.mem.Allocator, id: i64) !?Root {
    const version = try self.schemaVersion();
    if (version == 0) return null;
    const query = try self.prepare(if (version >= 6)
        "SELECT " ++ root_columns ++ " FROM roots WHERE id = ?1;"
    else if (version == 5)
        "SELECT " ++ v5_root_columns ++ " FROM roots WHERE id = ?1;"
    else
        "SELECT " ++ legacy_root_columns ++ " FROM roots WHERE id = ?1;");
    defer query.close();
    try query.bindInt(1, id);
    if (!try query.next()) return null;
    return try readRoot(query, allocator);
}

pub fn updateDrive(self: Store, root: Root, identity: ?[]const u8, mounted_path: ?[]const u8) Error!bool {
    const query = try self.prepare(
        \\UPDATE OR IGNORE roots SET path = ?1, volume_id = ?2, mount_path = ?3, online = ?4
        \\WHERE id = ?5 AND volume_id IS ?6 AND coalesce(mount_path, path) = ?7 AND online = ?8;
    );
    defer query.close();
    const path = mounted_path orelse root.path;
    var key: [96]u8 = undefined;
    try query.bindBlob(1, if (identity) |id| try volumeKey(&key, id) else path);
    try query.bindOptionalBlob(2, identity);
    try query.bindOptionalBlob(3, if (identity != null) path else null);
    try query.bindInt(4, @intFromBool(mounted_path != null));
    try query.bindInt(5, root.id);
    try query.bindOptionalBlob(6, root.identity);
    try query.bindBlob(7, root.path);
    try query.bindInt(8, @intFromBool(root.online));
    try query.finish();
    return sqlite.sqlite3_changes(self.db) != 0;
}

fn readRoot(query: Statement, allocator: std.mem.Allocator) !Root {
    return .{
        .id = query.columnInt(0).?,
        .path = try allocator.dupeSentinel(u8, query.columnBytes(1).?, 0),
        .identity = if (query.columnBytes(2)) |id| try allocator.dupe(u8, id) else null,
        .online = query.columnInt(3).? != 0,
        .initializing = query.columnInt(4).? != 0,
    };
}

pub fn removeRoot(self: Store, id: i64) Error!bool {
    try self.exec("BEGIN IMMEDIATE;");
    errdefer self.rollback();
    const prompt = try self.prepare("DELETE FROM drive_prompts WHERE path = (SELECT coalesce(mount_path, path) FROM roots WHERE id = ?1 AND initializing = 0);");
    defer prompt.close();
    try prompt.bindInt(1, id);
    try prompt.finish();
    const root = try self.prepare("DELETE FROM roots WHERE id = ?1 AND initializing = 0;");
    defer root.close();
    try root.bindInt(1, id);
    try root.finish();
    const removed = sqlite.sqlite3_changes(self.db) != 0;
    try self.exec("COMMIT;");
    return removed;
}

pub fn loadRoots(self: Store, allocator: std.mem.Allocator) ![]Root {
    const query = try self.prepare("SELECT " ++ root_columns ++ " FROM roots ORDER BY id;");
    defer query.close();
    var roots: std.ArrayList(Root) = .empty;
    while (try query.next()) {
        try roots.append(allocator, try readRoot(query, allocator));
    }
    return roots.toOwnedSlice(allocator);
}

const natural_name = "CAST(name AS TEXT) COLLATE jffi_name";

pub const Sort = struct {
    pub const Column = enum { name, modified, size, type, extension, category };
    pub const Direction = enum { asc, desc };
    const type_key = "CASE kind WHEN 'directory' THEN 'folder' WHEN 'sym_link' THEN 'link' ELSE coalesce(file_type, 'file') END";
    const category_key = "CASE WHEN kind = 'file' THEN category END";

    column: Column,
    direction: Direction = .asc,

    fn textField(self: Sort) bool {
        return self.column == .type or self.column == .extension or self.column == .category;
    }

    fn expression(self: Sort, folder_sizes: bool) []const u8 {
        return switch (self.column) {
            .name => natural_name,
            .modified => "modified_ms",
            .size => if (folder_sizes) "size" else "entries.size",
            .type => type_key ++ " COLLATE NOCASE",
            .extension => "extension COLLATE NOCASE",
            .category => category_key ++ " COLLATE NOCASE",
        };
    }

    fn topExpression(self: Sort) []const u8 {
        return switch (self.column) {
            .name => "jffi_top(?16, id, name, NULL)",
            .size => "jffi_top(?16, id, name, entries.size)",
            .modified => "jffi_top(?16, id, name, modified_ms)",
            .type => "jffi_top(?16, id, name, " ++ type_key ++ ")",
            .extension => "jffi_top(?16, id, name, extension)",
            .category => "jffi_top(?16, id, name, " ++ category_key ++ ")",
        };
    }
};

pub const Page = struct {
    category: ?types.Category = null,
    file_type: ?[]const u8 = null,
    limit: i64 = 100,
    offset: i64 = 0,
    include_offline: bool = false,
    sort: ?Sort = null,
};

pub fn listRoots(self: Store, output: *std.Io.Writer) !void {
    const version = try self.schemaVersion();
    if (version == 0) return output.writeAll("[]");
    const query = try self.prepare(if (version >= 6)
        "SELECT " ++ root_columns ++ " FROM roots ORDER BY id DESC;"
    else if (version == 5)
        "SELECT " ++ v5_root_columns ++ " FROM roots ORDER BY id DESC;"
    else
        "SELECT " ++ legacy_root_columns ++ " FROM roots ORDER BY id DESC;");
    defer query.close();
    var json: std.json.Stringify = .{ .writer = output, .options = .{ .emit_null_optional_fields = false } };
    try json.beginArray();
    while (try query.next()) {
        try json.write(.{
            .rootId = query.columnInt(0).?,
            .path = query.columnBytes(1).?,
            .identity = query.columnBytes(2),
            .offline = query.columnInt(3).? == 0,
            .indexing = query.columnInt(4).? != 0,
        });
    }
    try json.endArray();
}

pub fn loadDrivePrompts(self: Store, allocator: std.mem.Allocator) ![]const []const u8 {
    if (try self.schemaVersion() < 3) return &.{};
    const query = try self.prepare("SELECT path FROM drive_prompts ORDER BY path;");
    defer query.close();
    var paths: std.ArrayList([]const u8) = .empty;
    while (try query.next()) {
        try paths.append(allocator, try allocator.dupe(u8, query.columnBytes(0).?));
    }
    return paths.items;
}

pub fn queueDrivePrompt(self: Store, path: []const u8) Error!void {
    const query = try self.prepare("INSERT INTO drive_prompts(path) VALUES (?1) ON CONFLICT DO NOTHING;");
    defer query.close();
    try query.bindBlob(1, path);
    try query.finish();
}

pub fn dismissDrivePrompt(self: Store, path: []const u8) Error!void {
    const query = try self.prepare("DELETE FROM drive_prompts WHERE path = ?1;");
    defer query.close();
    try query.bindBlob(1, path);
    try query.finish();
}

pub const ResolveMode = enum { file, media, thumbnail, entry };

pub fn resolvePath(self: Store, allocator: std.mem.Allocator, root: i64, path: []const u8, entry: i64, mode: ResolveMode, output: *std.Io.Writer) !void {
    const query = try self.entryPath(root, entry, mode);
    defer query.close();

    if (!try query.next()) return output.writeAll("null");
    var json: std.json.Stringify = .{ .writer = output, .options = .{ .emit_strings_as_arrays = true } };
    try json.beginObject();
    try json.objectField("root");
    try writeNativePath(&json, allocator, path);
    try json.objectField("components");
    try json.beginArray();
    var is_directory = false;
    while (true) {
        try writeNativePath(&json, allocator, query.columnBytes(0).?);
        is_directory = std.mem.eql(u8, query.columnBytes(1).?, "directory");
        if (!try query.next()) break;
    }
    try json.endArray();
    if (mode == .entry) {
        try json.objectField("isDirectory");
        try json.write(is_directory);
    }
    try json.endObject();
}

fn entryPath(self: Store, root: i64, entry: i64, mode: ResolveMode) !Statement {
    const query = try self.prepare(
        \\WITH RECURSIVE trail(id, parent_id, name, kind, depth) AS (
        \\    SELECT id, parent_id, name, kind, 0 FROM entries
        \\    WHERE root_id = ?1 AND id = ?2 AND (kind = 'file' OR (?3 AND kind = 'directory'))
        \\    AND (NOT ?4 OR category IN ('images', 'video') OR (?5 AND file_type = 'pdf'))
        \\    UNION ALL SELECT entries.id, entries.parent_id, entries.name, entries.kind, trail.depth + 1
        \\        FROM trail JOIN entries ON entries.id = trail.parent_id AND entries.root_id = ?1
        \\) SELECT name, kind, parent_id FROM trail ORDER BY depth DESC;
    );
    errdefer query.close();
    try query.bindInt(1, root);
    try query.bindInt(2, entry);
    try query.bindInt(3, @intFromBool(mode == .entry));
    try query.bindInt(4, @intFromBool(mode == .media or mode == .thumbnail));
    try query.bindInt(5, @intFromBool(mode == .thumbnail));
    return query;
}

pub const RenameTarget = struct {
    components: [][]const u8,
    is_directory: bool,
    parent_id: ?i64,
};

pub fn renameTarget(self: Store, allocator: std.mem.Allocator, root: i64, entry: i64) !RenameTarget {
    const query = try self.entryPath(root, entry, .entry);
    defer query.close();
    var names: std.ArrayList([]const u8) = .empty;
    var is_directory = false;
    var parent_id: ?i64 = null;
    while (try query.next()) {
        try names.append(allocator, try allocator.dupe(u8, query.columnBytes(0).?));
        is_directory = std.mem.eql(u8, query.columnBytes(1).?, "directory");
        parent_id = query.columnInt(2);
    }
    if (names.items.len == 0) return error.EntryNotFound;
    return .{ .components = names.items, .is_directory = is_directory, .parent_id = parent_id };
}

pub fn folderLocations(self: Store, ids: []const i64, output: *std.Io.Writer) !void {
    const query = try self.prepare(
        \\WITH RECURSIVE trail(id, root_id, parent_id, name, depth) AS (
        \\    SELECT id, root_id, parent_id, name, 0 FROM entries WHERE id = ?1 AND kind = 'directory'
        \\    UNION ALL SELECT parent.id, parent.root_id, parent.parent_id, parent.name, trail.depth + 1
        \\    FROM trail JOIN entries AS parent ON parent.id = trail.parent_id AND parent.root_id = trail.root_id
        \\) SELECT id, root_id, name FROM trail ORDER BY depth DESC;
    );
    defer query.close();
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (ids) |id| {
        try query.bindInt(1, id);
        if (!try query.next()) {
            try self.check(sqlite.sqlite3_reset(query.handle));
            continue;
        }
        try json.beginObject();
        try json.objectField("id");
        try json.write(id);
        try json.objectField("rootId");
        try json.write(query.columnInt(1).?);
        try json.objectField("trail");
        try json.beginArray();
        while (true) {
            try json.write(.{ .id = query.columnInt(0).?, .name = query.columnBytes(2).? });
            if (!try query.next()) break;
        }
        try self.check(sqlite.sqlite3_reset(query.handle));
        try json.endArray();
        try json.endObject();
    }
    try json.endArray();
}

pub const Descendants = struct {
    shape: [16]u8,
    ids: []const i64,
};

// Restoring a folder issues fresh IDs for its children too. Capture a
// bounded prefix in stable breadth-first, binary name order, independent of
// OS enumeration and row insertion order. Only the client uses this hint.
// No paths or file data are retained and no guard is derived from these IDs.
pub fn historyDescendants(self: Store, allocator: std.mem.Allocator, root: i64, id: i64) !?Descendants {
    const children = try self.prepare("SELECT id, name, kind FROM entries INDEXED BY entries_identity " ++
        "WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 ORDER BY name;");
    defer children.close();
    try children.bindInt(1, root);
    var dirs: std.ArrayList(i64) = .empty;
    defer dirs.deinit(allocator);
    var ids: std.ArrayList(i64) = .empty;
    errdefer ids.deinit(allocator);
    var hash = std.hash.Wyhash.init(0);
    try dirs.append(allocator, id);
    var cursor: usize = 0;
    outer: while (cursor < dirs.items.len) : (cursor += 1) {
        try children.bindInt(2, dirs.items[cursor]);
        hash.update(std.mem.asBytes(&cursor));
        while (try children.next()) {
            const child = children.columnInt(0).?;
            const name = children.columnBytes(1).?;
            const kind = children.columnBytes(2).?;
            hash.update(std.mem.asBytes(&name.len));
            hash.update(name);
            hash.update(kind);
            try ids.append(allocator, child);
            if (ids.items.len == 4096) break :outer;
            if (std.mem.eql(u8, kind, "directory")) try dirs.append(allocator, child);
        }
        try self.check(sqlite.sqlite3_reset(children.handle));
    }
    if (ids.items.len == 0) return null;
    return .{ .shape = std.fmt.bytesToHex(std.mem.toBytes(hash.final()), .lower), .ids = try ids.toOwnedSlice(allocator) };
}

pub fn removeIndexedEntry(self: Store, root: i64, id: i64) !void {
    const remove = try self.prepare("DELETE FROM entries WHERE root_id = ?1 AND id = ?2;");
    defer remove.close();
    try remove.bindInt(1, root);
    try remove.bindInt(2, id);
    try remove.finish();
}

pub fn sameName(a: []const u8, b: []const u8) bool {
    if (builtin.os.tag == .windows) return std.os.windows.eqlIgnoreCaseWtf8(a, b);
    return std.mem.eql(u8, a, b);
}

const Folder = struct { id: i64, name: []const u8 };

pub fn folderTrail(self: Store, allocator: std.mem.Allocator, root: i64, relative: []const u8, separators: []const u8) !?[]Folder {
    const sql = "SELECT id, name FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 AND kind = 'directory'";
    const exact = try self.prepare(sql ++ " AND name = ?3;");
    defer exact.close();
    var trail: std.ArrayList(Folder) = .empty;
    var parent: i64 = 0;
    var parts = std.mem.tokenizeAny(u8, relative, separators);
    while (parts.next()) |name| {
        try exact.bindInt(1, root);
        try exact.bindInt(2, parent);
        try exact.bindBlob(3, name);
        var folder: ?Folder = null;
        if (try exact.next()) {
            folder = .{ .id = exact.columnInt(0).?, .name = name };
        } else if (builtin.os.tag == .windows) {
            // SQLite NOCASE handles ASCII only. Limit Unicode comparisons to
            // directories under this parent and reject ambiguous case variants.
            const siblings = try self.prepare(sql ++ ";");
            defer siblings.close();
            try siblings.bindInt(1, root);
            try siblings.bindInt(2, parent);
            while (try siblings.next()) {
                const candidate = siblings.columnBytes(1).?;
                if (!sameName(candidate, name)) continue;
                if (folder != null) return null;
                folder = .{ .id = siblings.columnInt(0).?, .name = try allocator.dupe(u8, candidate) };
            }
        }
        try self.check(sqlite.sqlite3_reset(exact.handle));
        const item = folder orelse return null;
        try trail.append(allocator, item);
        parent = item.id;
    }
    return try trail.toOwnedSlice(allocator);
}

pub fn hasChild(self: Store, root: i64, parent: ?i64, name: []const u8) !bool {
    const query = try self.prepare("SELECT 1 FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 AND name = ?3;");
    defer query.close();
    try query.bindInt(1, root);
    try query.bindInt(2, parent orelse 0);
    try query.bindBlob(3, name);
    return query.next();
}

pub fn entryAtPath(self: Store, root: i64, relative_path: []const u8) !?i64 {
    const query = try self.prepare("SELECT id FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = ?2 AND name = ?3;");
    defer query.close();
    try query.bindInt(1, root);
    var parent: ?i64 = null;
    var parts = std.mem.tokenizeScalar(u8, relative_path, std.fs.path.sep);
    while (parts.next()) |name| {
        try query.bindInt(2, parent orelse 0);
        try query.bindBlob(3, name);
        if (!try query.next()) return null;
        parent = query.columnInt(0).?;
        try query.finish();
    }
    return parent;
}

pub fn moveEntry(self: Store, root: i64, entry: i64, destination_root: i64, destination_parent: ?i64, is_directory: bool) !void {
    const update = try self.prepare(
        \\UPDATE entries AS source
        \\SET root_id = ?3, parent_id = ?4, generation = (SELECT generation FROM roots WHERE id = ?3)
        \\WHERE source.root_id = ?1 AND source.id = ?2 AND NOT EXISTS (
        \\    SELECT 1 FROM entries AS sibling WHERE sibling.root_id = ?3
        \\    AND sibling.parent_id IS ?4 AND sibling.name = source.name
        \\);
    );
    defer update.close();
    try update.bindInt(1, root);
    try update.bindInt(2, entry);
    try update.bindInt(3, destination_root);
    try update.bindInt(4, destination_parent);
    try update.finish();
    if (sqlite.sqlite3_changes(self.db) == 0) return error.NameInUse;
    if (!is_directory or root == destination_root) return;

    const descendants = try self.prepare(
        \\WITH RECURSIVE subtree(id) AS (
        \\    SELECT id FROM entries WHERE root_id = ?1 AND parent_id = ?2
        \\    UNION ALL SELECT child.id FROM subtree
        \\    JOIN entries AS child ON child.parent_id = subtree.id AND child.root_id = ?1
        \\)
        \\UPDATE entries SET root_id = ?3, generation = (SELECT generation FROM roots WHERE id = ?3)
        \\WHERE id IN (SELECT id FROM subtree);
    );
    defer descendants.close();
    try descendants.bindInt(1, root);
    try descendants.bindInt(2, entry);
    try descendants.bindInt(3, destination_root);
    try descendants.finish();
}

pub fn prepareCopy(self: Store, root: i64) !CopyEntries {
    const insert = try self.prepare(
        \\INSERT INTO entries(root_id, parent_id, name, kind, size, modified_ms, extension, file_type, category, generation, id)
        \\SELECT ?1, ?2, ?3, ?4, ?5, ?6, lower(?7), ?8, ?9, generation, ?10 FROM roots WHERE id = ?1
        \\ON CONFLICT DO NOTHING;
    );
    errdefer insert.close();
    try insert.bindInt(1, root);
    return .{ .insert = insert, .next_id = try self.nextEntryId() };
}

pub const CopyEntries = struct {
    insert: Statement,
    next_id: i64,

    pub fn close(self: CopyEntries) void {
        self.insert.close();
    }

    pub fn record(self: *CopyEntries, parent: ?i64, name: []const u8, stat: std.Io.File.Stat) !i64 {
        const insert = self.insert;
        const id = self.next_id;
        const is_file = stat.kind == .file;
        const classification = if (is_file) types.classify(name) else types.Classification{};
        try insert.bindInt(2, parent);
        try insert.bindBlob(3, name);
        try insert.bindText(4, @tagName(stat.kind));
        try insert.bindInt(5, switch (stat.kind) {
            .file => std.math.cast(i64, stat.size),
            .directory => 0,
            else => null,
        });
        try insert.bindInt(6, std.math.cast(i64, @divFloor(stat.mtime.toNanoseconds(), std.time.ns_per_ms)));
        try insert.bindText(7, classification.extension);
        try insert.bindText(8, classification.file_type);
        try insert.bindText(9, @tagName(classification.category));
        try insert.bindInt(10, id);
        try insert.finish();
        if (sqlite.sqlite3_changes(insert.store.db) == 0) return error.NameInUse;
        self.next_id = std.math.add(i64, id, 1) catch return error.Sqlite;
        return id;
    }

    pub fn finish(self: CopyEntries) !void {
        const update = try self.insert.store.prepare("UPDATE entry_id_state SET next_id = ?1 WHERE id = 1;");
        defer update.close();
        try update.bindInt(1, self.next_id);
        try update.finish();
    }
};

pub fn updateFolderTime(self: Store, root: i64, id: i64, modified_ms: i64) !void {
    const update = try self.prepare(
        \\UPDATE entries SET modified_ms = ?3
        \\WHERE root_id = ?1 AND id = ?2 AND kind = 'directory' AND modified_ms IS NOT ?3;
    );
    defer update.close();
    try update.bindInt(1, root);
    try update.bindInt(2, id);
    try update.bindInt(3, modified_ms);
    try update.finish();
}

pub fn updateEntryName(self: Store, root: i64, entry: i64, name: []const u8, is_directory: bool) !void {
    const update = try self.prepare(
        \\UPDATE entries AS source
        \\SET name = ?3, extension = lower(?4), file_type = ?5, category = ?6
        \\WHERE source.root_id = ?1 AND source.id = ?2 AND NOT EXISTS (
        \\    SELECT 1 FROM entries AS sibling WHERE sibling.root_id = ?1 AND sibling.id <> ?2
        \\    AND coalesce(sibling.parent_id, 0) = coalesce(source.parent_id, 0) AND sibling.name = ?3
        \\);
    );
    defer update.close();
    const classification = if (is_directory) types.Classification{} else types.classify(name);
    try update.bindInt(1, root);
    try update.bindInt(2, entry);
    try update.bindBlob(3, name);
    try update.bindText(4, classification.extension);
    try update.bindText(5, classification.file_type);
    try update.bindText(6, @tagName(classification.category));
    try update.finish();
    if (sqlite.sqlite3_changes(self.db) == 0) return error.NameInUse;
}

fn writeNativePath(json: *std.json.Stringify, allocator: std.mem.Allocator, path: []const u8) !void {
    if (builtin.os.tag == .windows) {
        const units = try std.unicode.wtf8ToWtf16LeAlloc(allocator, path);
        defer allocator.free(units);
        try json.write(units);
    } else {
        try json.write(path);
    }
}

fn requireFolder(self: Store, root: i64, id: i64) !void {
    const folder = try self.prepare("SELECT 1 FROM entries WHERE root_id = ?1 AND id = ?2 AND kind = 'directory';");
    defer folder.close();
    try folder.bindInt(1, root);
    try folder.bindInt(2, id);
    if (!try folder.next()) return error.FolderNotFound;
}

// Lists, locate targets and every search strategy filter the same indexed
// metadata before ordering and paging. Omit unused predicates altogether.
pub const Filters = struct {
    extension: ?[]const u8 = null,
    min_size: ?i64 = null,
    max_size: ?i64 = null,
    modified_from: ?i64 = null,
    modified_before: ?i64 = null,

    fn hasSize(self: Filters) bool {
        return self.min_size != null or self.max_size != null;
    }

    pub fn empty(self: Filters) bool {
        return self.extension == null and !self.hasSize() and self.modified_from == null and self.modified_before == null;
    }

    pub fn format(self: Filters, writer: *std.Io.Writer) std.Io.Writer.Error!void {
        if (self.extension != null or self.hasSize()) try writer.writeAll(" AND kind = 'file'");
        // The index stores SQLite lower() of the classified extension, including tar.gz.
        if (self.extension != null) try writer.writeAll(" AND extension = lower(?7)");
        if (self.hasSize()) try writer.writeAll(" AND entries.size >= ?10");
        if (self.max_size != null) try writer.writeAll(" AND entries.size < ?11");
        if (self.modified_from != null) try writer.writeAll(" AND modified_ms >= ?12");
        if (self.modified_before != null) try writer.writeAll(" AND modified_ms < ?13");
    }

    fn bind(self: Filters, query: Statement) Error!void {
        if (self.extension) |value| try query.bindText(7, value);
        // Even an upper bound alone excludes unknown (NULL or negative) sizes.
        if (self.hasSize()) try query.bindInt(10, self.min_size orelse 0);
        if (self.max_size) |bytes| try query.bindInt(11, bytes);
        if (self.modified_from) |ms| try query.bindInt(12, ms);
        if (self.modified_before) |ms| try query.bindInt(13, ms);
    }
};

const list_parent = " FROM entries WHERE root_id = ?1 AND parent_id IS ?2";
const list_from = list_parent ++
    " AND (?3 IS NULL OR (kind = 'file' AND category = ?3)) AND (?4 IS NULL OR file_type = ?4){f}";
// Read-only clients can browse a pre-v12 database before its first writer upgrades it.
const list_size = "coalesce(entries.size, CASE WHEN kind = 'directory' THEN jffi_folder_bytes(?14, entries.id) END)";

// Keep metadata out of the temporary name sort for deep pages. Repeat the
// order on the selected page since a join need not preserve input order.
fn namePage(comptime from: []const u8, comptime order: []const u8, comptime limit: []const u8) []const u8 {
    return " FROM (SELECT id AS page_id" ++ from ++ order ++ limit ++
        ") AS page JOIN entries ON id = page.page_id" ++ order ++ ";";
}

pub const Locate = union(enum) {
    id: i64,
    name: []const u8,
    end,
    prefix: struct { text: []const u8, after: ?i64 = null },
};

fn valueBytes(value: ?*sqlite.sqlite3_value) []const u8 {
    const data: ?[*]const u8 = @ptrCast(sqlite.sqlite3_value_blob(value));
    return if (data) |ptr| ptr[0..@intCast(sqlite.sqlite3_value_bytes(value))] else "";
}

fn prefixMatch(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
    sqlite.sqlite3_result_int(ctx, @intFromBool(hasPrefix(valueBytes(args[0]), valueBytes(args[1]))));
}

fn containsMatch(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
    // Keep subtree walks allocation-free on ASCII names. The query has
    // already been normalized once, before the search plan was selected.
    const name = valueBytes(args[0]);
    const term = valueBytes(args[1]);
    const found = if (nonAscii(name)) blk: {
        var scratch: [512]u8 = undefined;
        const folded = sqlite.jffi_fold_buffer(name.ptr, name.len, &scratch, scratch.len) orelse return sqlite.sqlite3_result_error_nomem(ctx);
        defer if (folded != &scratch[0]) std.c.free(folded);
        break :blk std.ascii.findIgnoreCase(std.mem.span(folded), term) != null;
    } else std.ascii.findIgnoreCase(name, term) != null;
    sqlite.sqlite3_result_int(ctx, @intFromBool(found));
}

fn hasPrefix(name: []const u8, prefix: []const u8) bool {
    for (prefix, 0..) |byte, i| {
        if (i == name.len) return false;
        if (byte >= 0x80 or name[i] >= 0x80) {
            // Case pairs can have different UTF-8 widths. Take the same number
            // of codepoints, then use Zig's cross-platform filename comparison.
            const count = std.unicode.utf8CountCodepoints(prefix[i..]) catch return false;
            const view = std.unicode.Wtf8View.init(name[i..]) catch return false;
            var it = view.iterator();
            return std.os.windows.eqlIgnoreCaseWtf8(it.peek(count), prefix[i..]);
        }
        if (std.ascii.toLower(byte) != std.ascii.toLower(name[i])) return false;
    }
    return true;
}

const name_keys = natural_name ++ " {s}, id";
const list_by_name = " ORDER BY kind <> 'directory', " ++ name_keys;
const field_tie = if (builtin.os.tag == .windows) "CAST(name AS TEXT) COLLATE jffi_tie" else "lower(CAST(name AS TEXT))";
const list_by_field = " ORDER BY kind <> 'directory', {s} {s} NULLS LAST, " ++ field_tie ++ ", id";
// Older indexes can contain either storage class. Probe the exact bytes
// without casting the indexed column, including on a cached position lookup.
const locate_name = "SELECT id FROM entries WHERE root_id = ?1 AND coalesce(parent_id, 0) = coalesce(?2, 0)" ++
    " AND name IN (?8, CAST(?8 AS TEXT))";

// Compare only versions from the same read-only connection. Changes by
// other panes and the background sync worker advance this value.
pub fn dataVersion(store: Store) !i64 {
    const version = try store.prepare("PRAGMA data_version;");
    defer version.close();
    if (!try version.next()) return error.Sqlite;
    return version.columnInt(0).?;
}

// Keep a bounded window of one ordered view. Never retain a statement or
// a transaction between requests, so WAL checkpoints can run.
pub const PageOrder = struct {
    const max_rows = 128 * 1024;
    const home_rows = 8 * 1024;
    const allocator = std.heap.page_allocator;
    // In an infix stream the first N IDs are promoted by history.
    // Subsequent IDs are in folded filename and entry ID order.
    const Stream = union(enum) { filter: SearchPlan, infix: usize };

    view: ?PageView = null,
    text: std.heap.ArenaAllocator = .init(std.heap.smp_allocator),
    version: i64 = 0,
    // ids[home..] begins at start. For a deep sort we can also keep
    // the first few thousand IDs that pass through the sorter anyway.
    start: usize = 0,
    home: usize = 0,
    ids: std.ArrayList(i64) = .empty,
    // Folders precede files in either direction. A size sort already had
    // to visit each subtree, so reuse its total for the visible rows.
    folder_sizes: std.ArrayList(i64) = .empty,
    at_end: bool = false,
    stream: ?Stream = null,
    extent: Extent = .{},

    // A count on the pane reader normally precedes an End jump. Keep the
    // scalar and its own query key separate from the forward ID prefix.
    // Changes to the database invalidate both in the same read snapshot.
    const Extent = struct {
        view: ?PageView = null,
        version: i64 = 0,
        total: i64 = 0,
        tail_start: i64 = -1,
        tail_ids: []i64 = &.{},
        seek: RankedSeek = .{},
        text: std.heap.ArenaAllocator = .init(std.heap.smp_allocator),

        fn matches(self: *const Extent, store: Store, view: PageView) !bool {
            const saved = self.view orelse return false;
            return saved.matches(view) and self.version == try dataVersion(store);
        }

        fn measure(self: *Extent, store: Store, view: PageView, criteria: Search, version: i64, online_only: bool) !i64 {
            if (try self.matches(store, view)) return self.total;
            const size = try store.searchTotal(criteria, view.page, version, online_only);
            self.remember(view, try dataVersion(store), size);
            return size;
        }

        fn remember(self: *Extent, view: PageView, revision: i64, size: i64) void {
            if (self.version == revision and self.total == size and
                self.view != null and self.view.?.matches(view)) return;
            self.view = null;
            _ = self.text.reset(.free_all);
            self.version = revision;
            self.total = size;
            self.seek = .{};
            self.tail_ids = &.{};
            self.tail_start = -1;
            self.view = view.copy(self.text.allocator()) catch null;
        }
    };

    fn knownTotal(order: ?*const PageOrder, store: Store, view: PageView) !?i64 {
        const cache = order orelse return null;
        return if (try cache.extent.matches(store, view)) cache.extent.total else null;
    }

    const SearchPlan = struct {
        strategy: SearchStrategy,
        online_only: bool,

        fn criteria(view: PageView) Search {
            return .{
                .term = view.term.?,
                .root = view.root,
                .parent = view.parent,
                .filters = view.filters,
            };
        }

        fn orderedIds(plan: SearchPlan, store: Store, view: PageView, limit: ?usize, after: ?i64) !Statement {
            var page = view.page;
            page.offset = 0;
            if (limit) |n| page.limit = @intCast(n);
            const query = try store.searchQuery(criteria(view), page, plan.online_only, plan.strategy, false, if (after != null) .after else if (limit == null) .sorted else .ids);
            errdefer query.close();
            if (after) |id| try query.bindInt(15, id);
            return query;
        }

        fn topIds(plan: SearchPlan, store: Store, view: PageView, ids: []i64) !?i64 {
            const sort = view.page.sort orelse return null;
            if (ids.len > combined_cutoff) return null;
            const query = try store.searchQuery(criteria(view), view.page, plan.online_only, plan.strategy, false, .keys);
            defer query.close();
            return Top.read(query, .{ .column = sort }, ids);
        }
    };

    // Keep only the best IDs and count every verified match, including
    // those outside the bounded heap.
    const Top = struct {
        const tag = "jffi.top";
        const temp = std.heap.smp_allocator;
        const Ranking = struct { matcher: *sqlite.jffi_query, relevance: *Relevance };
        const Order = union(enum) { column: Sort, rank: Ranking };
        heap: std.PriorityQueue(SortKey, ?Sort, SortKey.worstFirst),
        ranking: ?Ranking,
        total: i64 = 0,
        fallback: bool = false,

        fn read(query: Statement, order: Order, ids: []i64) !?i64 {
            var top = Top{
                .heap = .initContext(if (order == .column) order.column else null),
                .ranking = if (order == .rank) order.rank else null,
            };
            defer {
                for (top.heap.items) |item| release(item);
                top.heap.deinit(temp);
            }
            top.heap.ensureTotalCapacityPrecise(temp, ids.len) catch return null;
            try query.store.check(sqlite.sqlite3_bind_pointer(query.handle, 16, &top, tag, null));
            if (!try query.next()) return error.Sqlite;
            if (top.fallback) return null;
            while (top.heap.pop()) |item| {
                ids[top.heap.count()] = item.id;
                release(item);
            }
            return top.total;
        }

        fn release(key: SortKey) void {
            if (key.value == .text) temp.free(key.value.text);
            temp.free(key.name);
        }

        fn retain(key: SortKey) !SortKey {
            // Keep at most 8 MiB of names and metadata in the heap.
            const label = if (key.value == .text) key.value.text.len else 0;
            if (key.name.len + label > 8 * 1024 * 1024 / combined_cutoff) return error.KeyTooLong;
            var owned = key;
            owned.name = try temp.dupe(u8, key.name);
            errdefer temp.free(owned.name);
            if (key.value == .text) owned.value = .{ .text = try temp.dupe(u8, key.value.text) };
            return owned;
        }

        fn step(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
            const ptr = sqlite.sqlite3_value_pointer(args[0], tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing sort", -1);
            const self: *Top = @ptrCast(@alignCast(ptr));
            if (self.fallback) return;
            const heap = &self.heap;
            const sort = heap.context;
            const natural = sort != null and sort.?.column == .name;
            var value: SortKey.Value = .missing;
            const full = heap.count() == heap.capacity();
            if (sort) |s| {
                value = SortKey.field(s, args[3]) orelse {
                    self.fallback = true;
                    return;
                };
                self.total += 1;
                if (full and SortKey.primary(s.direction, value, heap.peek().?.value) == .gt) return;
            }
            const raw = valueBytes(args[2]);
            var scratch: [512]u8 = undefined;
            const folded = if (natural) null else sqlite.jffi_fold_buffer(
                raw.ptr,
                raw.len,
                &scratch,
                scratch.len,
            ) orelse return sqlite.sqlite3_result_error_nomem(ctx);
            defer if (folded != null and folded != &scratch[0]) std.c.free(folded);
            const id = sqlite.sqlite3_value_int64(args[1]);
            if (self.ranking) |ranking| {
                // Verify once and use the same folded bytes to break ties.
                // Only real hits need ancestor checks or history lookups.
                const rank = sqlite.jffi_rank_folded(ranking.matcher, folded.?);
                if (rank < 0) return;
                const parent = sqlite.sqlite3_value_int64(args[3]);
                const relevance = ranking.relevance;
                if (relevance.criteria.hide_noise) {
                    const folder = if (sqlite.sqlite3_value_int(args[4]) != 0) id else parent;
                    const ok = relevance.allowed(folder) catch |err|
                        return sqlite.sqlite3_result_error(ctx, @errorName(err).ptr, -1);
                    if (!ok) return;
                }
                self.total += 1;
                // History has 129 possible priorities within each tier.
                value = .{ .number = 256 * rank + relevance.boostFor(id, parent) };
            }
            const key = SortKey{
                .id = id,
                .name = if (folded) |s| std.mem.span(s) else raw,
                .value = value,
            };
            if (full) {
                if (SortKey.compare(sort, key, heap.peek().?) != .lt) return;
                release(heap.pop().?);
            }
            const owned = retain(key) catch {
                self.fallback = true;
                return;
            };
            heap.push(temp, owned) catch unreachable;
        }

        fn finish(ctx: ?*sqlite.sqlite3_context) callconv(.c) void {
            sqlite.sqlite3_result_null(ctx);
        }
    };

    pub fn deinit(self: *PageOrder) void {
        self.text.deinit();
        self.extent.text.deinit();
        self.ids.deinit(allocator);
        self.folder_sizes.deinit(allocator);
    }

    // Once a jump reaches roughly the second half of a folder, sorting it
    // outright is cheaper than maintaining a large SQLite top-N heap.
    fn fits(store: Store, key: PageView, limit: usize) !bool {
        const probe = try store.prepare("SELECT 1" ++ list_parent ++ " LIMIT 1 OFFSET ?3;");
        defer probe.close();
        try probe.bindInt(1, key.root);
        try probe.bindInt(2, key.parent);
        try probe.bindInt(3, @intCast(limit));
        return !try probe.next();
    }

    fn folderIds(store: Store, view: PageView, limit: usize, full: bool, totals: ?*FolderTotals) !Statement {
        const sort = view.page.sort orelse Sort{ .column = .name };
        const plain = !view.filtered();
        const measure = totals != null;
        var sql: [2048]u8 = undefined;
        // These predicates require kind = 'file', so there are no directories to group.
        const files = builtin.os.tag == .windows and (view.page.category != null or view.filters.extension != null or view.filters.hasSize());
        const direction = @tagName(sort.direction);
        const suffix = if (full) "" else " LIMIT ?5";
        const query = try store.prepare(if (plain and sort.column == .name)
            try std.mem.printSentinel(&sql, "SELECT id" ++ list_parent ++ list_by_name ++ "{s};", .{ direction, suffix }, 0)
        else if (sort.column == .name and files)
            try std.mem.printSentinel(&sql, "SELECT id" ++ list_from ++ " ORDER BY " ++ name_keys ++ "{s};", .{ view.filters, direction, suffix }, 0)
        else if (sort.column == .name)
            try std.mem.printSentinel(&sql, "SELECT id" ++ list_from ++ list_by_name ++ "{s};", .{ view.filters, direction, suffix }, 0)
        else
            try std.mem.printSentinel(&sql, "SELECT id{s}" ++ list_from ++ list_by_field ++ "{s};", .{
                if (measure) ", " ++ list_size ++ " AS size, kind = 'directory'" else "",
                view.filters,
                sort.expression(measure),
                direction,
                suffix,
            }, 0));
        errdefer query.close();
        try query.bindInt(1, view.root);
        try query.bindInt(2, view.parent);
        if (!plain or sort.column != .name) try query.bindFilters(3, view.page);
        try view.filters.bind(query);
        if (!full) try query.bindInt(5, @intCast(limit));
        if (totals) |reader| try reader.bind(query, view.root.?);
        return query;
    }

    fn windowIndex(self: *const PageOrder, page: Page) ?usize {
        const offset: usize = @intCast(page.offset);
        if (offset >= self.start) return self.home + (offset - self.start);
        return if (offset + @as(usize, @intCast(page.limit)) <= self.home) offset else null;
    }

    fn hit(self: *PageOrder, store: Store, view: PageView) !bool {
        const saved = self.view orelse return false;
        if (!saved.matches(view)) return false;
        const offset = self.windowIndex(view.page) orelse return false;
        const end = offset + @as(usize, @intCast(view.page.limit));
        const extend = !self.at_end and end > self.ids.items.len;
        if (extend and end > max_rows) return false;
        if (extend and self.stream == null) return false;
        if (self.version != try dataVersion(store)) return false;
        if (extend) {
            const stream = self.stream.?;
            if (stream == .infix) return InfixPlan.extend(store, self, view, offset, end, stream.infix);
            // Dense filters can stream in index order. Resume at the last
            // exact (folded filename, ID) pair in this same SQLite snapshot.
            const previous = self.ids.items.len;
            const capacity = std.math.ceilPowerOfTwoAssert(usize, end);
            self.ids.ensureTotalCapacityPrecise(allocator, capacity) catch return false;
            const query = try stream.filter.orderedIds(store, view, end - previous, self.ids.items[previous - 1]);
            defer query.close();
            errdefer self.ids.shrinkRetainingCapacity(previous);
            while (try query.next()) self.ids.appendAssumeCapacity(query.columnInt(0).?);
            self.at_end = self.ids.items.len < end;
        }
        return true;
    }

    fn aheadLimit(end: usize, page: Page, maximum: usize) usize {
        return @min(maximum, end + 11 * @as(usize, @intCast(page.limit)));
    }

    fn rememberMatches(self: *PageOrder, store: Store, view: PageView, ids: []const i64, window: Page, total: ?i64, stream: ?Stream) !void {
        const version = try dataVersion(store);
        if (total) |size| {
            // History changes the order but not the number of matches.
            var count_view = view;
            count_view.recent = &.{};
            count_view.frequent = &.{};
            self.extent.remember(count_view, version, size);
        }
        self.ids.ensureTotalCapacityPrecise(allocator, ids.len) catch return;
        self.view = null;
        _ = self.text.reset(.free_all);
        self.ids.clearRetainingCapacity();
        self.ids.appendSliceAssumeCapacity(ids);
        self.folder_sizes.clearAndFree(allocator);
        self.start = @intCast(window.offset);
        self.home = 0;
        self.stream = stream;
        self.at_end = ids.len < window.limit or total == window.limit;
        self.version = version;
        self.view = view.copy(self.text.allocator()) catch null;
    }

    // A folder listing groups directories first. A search mixes both
    // kinds and uses Unicode-folded names for metadata ties.
    const SortKey = struct {
        const Value = union(enum) { missing, number: i64, text: []const u8 };
        id: i64,
        name: []const u8,
        directory: bool = false,
        value: Value,

        fn field(sort: Sort, arg: ?*sqlite.sqlite3_value) ?Value {
            if (sort.column == .name) return .missing;
            const kind = sqlite.sqlite3_value_type(arg);
            if (kind == sqlite.SQLITE_NULL) return .missing;
            if (!sort.textField())
                return if (kind == sqlite.SQLITE_INTEGER) .{ .number = sqlite.sqlite3_value_int64(arg) } else null;
            return if (kind == sqlite.SQLITE_TEXT) .{ .text = valueBytes(arg) } else null;
        }

        fn nocase(x: []const u8, y: []const u8) std.math.Order {
            // Match SQLite NOCASE, including its length tie and ASCII-only folding.
            const len = @min(x.len, y.len);
            if (len != 0) {
                const cmp = sqlite.sqlite3_strnicmp(x.ptr, y.ptr, @intCast(len));
                if (cmp != 0) return std.math.order(cmp, 0);
            }
            return std.math.order(x.len, y.len);
        }

        fn primary(direction: Sort.Direction, a: Value, b: Value) std.math.Order {
            if (a == .missing) return if (b == .missing) .eq else .gt;
            if (b == .missing) return .lt;
            const order = switch (a) {
                .missing => unreachable,
                .number => std.math.order(a.number, b.number),
                .text => nocase(a.text, b.text),
            };
            return if (direction == .asc) order else order.invert();
        }

        fn compare(sort: ?Sort, a: SortKey, b: SortKey) std.math.Order {
            if (a.directory != b.directory) return if (a.directory) .lt else .gt;
            const direction = if (sort) |s| s.direction else .asc;
            if (sort != null and sort.?.column == .name) {
                if (name_order.order(a.name, b.name).differ()) |order|
                    return if (direction == .asc) order else order.invert();
            } else {
                if (primary(direction, a.value, b.value).differ()) |order| return order;
                if (std.mem.order(u8, a.name, b.name).differ()) |order| return order;
            }
            return std.math.order(a.id, b.id);
        }

        fn less(sort: Sort, a: *const SortKey, b: *const SortKey) bool {
            return compare(sort, a.*, b.*) == .lt;
        }

        fn worstFirst(sort: ?Sort, a: SortKey, b: SortKey) std.math.Order {
            return compare(sort, b, a);
        }
    };

    // Choose between SQLite's bounded sort and ordering all the siblings.
    // These samples affect only the choice of algorithm, never which rows
    // are included. Both paths read the current snapshot.
    fn preferFolderOrder(self: *const PageOrder, store: Store, view: PageView, sort: Sort) !bool {
        if (view.page.offset != 0) {
            if (sort.column != .name or view.page.offset + view.page.limit > 2048) return true;
            // A folder read in name order often also has increasing IDs.
            // Sorting that sequence is cheap. Keep a smaller window for
            // shuffled input until the reader asks for a deeper page.
            const previous = self.view orelse return false;
            return previous.matches(view) and self.ids.items.len >= 64 and
                std.sort.isSorted(i64, self.ids.items, {}, std.sort.asc(i64));
        }
        if (sort.direction == .asc or (sort.column != .name and sort.column != .modified)) return false;

        // A descending LIMIT heap replaces an entry on nearly every step
        // when the input is already in ascending order.
        const sample = try store.prepare(if (sort.column == .name)
            "SELECT name" ++ list_parent ++ " LIMIT 128;"
        else
            "SELECT modified_ms" ++ list_parent ++ " LIMIT 1024;");
        defer sample.close();
        try sample.bindInt(1, view.root);
        try sample.bindInt(2, view.parent);
        if (sort.column == .name) {
            var buffer: [1024]u8 = undefined;
            var last: []const u8 = "";
            for (0..128) |_| {
                if (!try sample.next()) return false;
                const name = sample.columnBytes(0).?;
                if (name.len > buffer.len or name_order.order(last, name) == .gt) return false;
                @memcpy(buffer[0..name.len], name);
                last = buffer[0..name.len];
            }
            return true;
        }
        var previous: i64 = std.math.minInt(i64);
        var changed = false;
        for (0..1024) |i| {
            if (!try sample.next()) return false;
            const value = sample.columnInt(0) orelse return false;
            if (value < previous) return false;
            if (i > 0 and value > previous) changed = true;
            previous = value;
        }
        return changed;
    }

    // SQLite's top-N sorter revisits every sibling as the window grows.
    // Sort a bounded set once and discard the keys before serving pages
    // from the ordered IDs. Use the same ties as list_by_name/list_by_field.
    fn loadFolderOrder(self: *PageOrder, store: Store, view: PageView, sort: Sort) !bool {
        const probe = try store.prepare("SELECT count(*) FROM (SELECT id" ++ list_parent ++ " LIMIT ?3);");
        defer probe.close();
        try probe.bindInt(1, view.root);
        try probe.bindInt(2, view.parent);
        try probe.bindInt(3, max_rows + 1);
        if (!try probe.next()) return error.Sqlite;
        const count: usize = @intCast(probe.columnInt(0).?);
        if (count > max_rows) return false;
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        const temp = arena.allocator();
        // The parent index bounds the allocation without reading metadata.
        // Only matching rows belong in the cached order and its position count.
        const buffer = temp.alloc(SortKey, count) catch return false;
        const fields = "SELECT id, name, kind = 'directory', {s}";
        const extra = if (sort.column == .name) "NULL" else sort.expression(false);
        var sql: [1024]u8 = undefined;
        const query = try store.prepare(if (view.filtered())
            try std.mem.printSentinel(&sql, fields ++ list_from ++ ";", .{ extra, view.filters }, 0)
        else
            try std.mem.printSentinel(&sql, fields ++ list_parent ++ ";", .{extra}, 0));
        defer query.close();
        try query.bindInt(1, view.root);
        try query.bindInt(2, view.parent);
        if (view.filtered()) try query.bindFilters(3, view.page);
        try view.filters.bind(query);
        var budget: usize = 8 * 1024 * 1024;
        var used: usize = 0;
        while (try query.next()) : (used += 1) {
            const key = &buffer[used];
            const raw = query.columnBytes(1).?;
            if (raw.len > budget) return false;
            budget -= raw.len;
            const name = temp.alloc(u8, raw.len) catch return false;
            // Match SQLite lower(CAST(name AS TEXT)) for field ties.
            if (sort.column == .name) @memcpy(name, raw) else _ = std.ascii.lowerString(name, raw);
            key.* = .{
                .id = sqlite.sqlite3_column_int64(query.handle, 0),
                .name = name,
                .directory = sqlite.sqlite3_column_int(query.handle, 2) != 0,
                .value = if (sort.column == .name) .missing else switch (sqlite.sqlite3_column_type(query.handle, 3)) {
                    sqlite.SQLITE_INTEGER => if (sort.textField()) return false else .{ .number = sqlite.sqlite3_column_int64(query.handle, 3) },
                    sqlite.SQLITE_TEXT => label: {
                        if (!sort.textField()) return false;
                        const text = query.requiredBytes(3);
                        if (text.len > budget) return false;
                        budget -= text.len;
                        break :label .{ .text = temp.dupe(u8, text) catch return false };
                    },
                    sqlite.SQLITE_NULL => .missing,
                    else => return false,
                },
            };
            // A legacy directory may still need a recursive size query.
            if (sort.column == .size and key.directory and key.value == .missing) return false;
        }
        // Move pointers during sorting, leaving the larger name and
        // metadata records in place until their IDs have been copied.
        const keys = temp.alloc(*const SortKey, used) catch return false;
        for (keys, buffer[0..used]) |*slot, *key| slot.* = key;
        std.mem.sortUnstable(*const SortKey, keys, sort, SortKey.less);
        const version = try dataVersion(store);
        self.ids.ensureTotalCapacityPrecise(allocator, used) catch return false;
        self.view = null;
        self.ids.clearRetainingCapacity();
        for (keys) |key| self.ids.appendAssumeCapacity(key.id);
        self.folder_sizes.clearAndFree(allocator);
        _ = self.text.reset(.free_all);
        self.view = view.copy(self.text.allocator()) catch return false;
        self.version = version;
        self.start = 0;
        self.home = 0;
        self.at_end = true;
        self.stream = null;
        return true;
    }

    fn load(self: *PageOrder, store: Store, view: PageView, plan: ?SearchPlan) !bool {
        const streaming = if (plan) |ordered| view.page.sort == null and
            (ordered.strategy == .ordered or ordered.strategy == .extension_order) else false;
        const distant = view.page.offset > max_rows - view.page.limit;
        if (distant and streaming) return false;
        const sort = view.page.sort orelse Sort{ .column = .name };
        const measure = plan == null and sort.column == .size and !view.filters.hasSize();
        const plain = plan == null and !view.filtered();
        const first: usize = if (builtin.os.tag != .windows and plain and sort.column == .name) 1024 else 2048;
        const initial = !streaming and view.page.offset == 0;
        const sortable = builtin.os.tag == .windows and plan == null and !distant;
        const order_folder = sortable and try self.preferFolderOrder(store, view, sort);
        if (order_folder and try self.loadFolderOrder(store, view, sort)) return true;
        const prefetch = builtin.os.tag == .windows and initial and !order_folder and
            (plan == null or view.page.sort != null);
        // A legacy size sort visits every descendant. For a bounded sibling
        // set, keep those sums now so scrolling won't repeat the walk.
        const keep_sizes = initial and measure and view.filters.extension == null and view.page.category == null and
            view.page.file_type == null and try fits(store, view, first);
        if (initial and !prefetch and !keep_sizes) return false;
        const offset: usize = @intCast(view.page.offset);
        const end = offset + @as(usize, @intCast(view.page.limit));
        const version = try dataVersion(store);
        // Keep shallow reads small. For a deep sort, SQLite's LIMIT heap
        // can grow to hundreds of thousands of keys and spill on every
        // insert. Stream the full sorter once and retain only nearby IDs.
        const deep = !streaming and end >= 32768;
        const bound = if (deep) max_rows else if (initial) first else 2 * end;
        const full = deep or keep_sizes or (plan == null and end >= 4096 and try fits(store, view, bound));
        // Keep the first unfiltered name sort small. When filtering the
        // folder, amortize the metadata scan over more pages of IDs.
        const pages: usize = if (plain and sort.column == .name) 3 else 12;
        const limit = if (streaming) end else if (full) bound else if (prefetch)
            @min(pages * end, first)
        else
            @min(end + 4096, std.math.ceilPowerOfTwoAssert(usize, @max(first, end)));
        self.view = null;
        self.start = if (deep and offset >= 3 * max_rows / 4) offset - max_rows / 2 else 0;
        self.home = if (self.start == 0) 0 else home_rows;
        _ = self.text.reset(.free_all);
        self.ids.clearRetainingCapacity();
        self.ids.ensureTotalCapacityPrecise(allocator, limit) catch return false;
        if (measure) {
            self.folder_sizes.clearRetainingCapacity();
            self.folder_sizes.ensureTotalCapacityPrecise(allocator, limit) catch return false;
        } else self.folder_sizes.clearAndFree(allocator);
        const selected = if (builtin.os.tag == .windows and plan != null and !full)
            try plan.?.topIds(store, view, self.ids.allocatedSlice()[0..limit])
        else
            null;
        if (selected) |total| {
            self.ids.items.len = @min(limit, @as(usize, @intCast(total)));
            self.extent.remember(view, version, total);
        } else {
            var totals: FolderTotals = .{};
            defer totals.close();
            const query = if (plan) |ordered|
                try ordered.orderedIds(store, view, if (full) null else limit, null)
            else
                try folderIds(store, view, limit, full, if (measure) &totals else null);
            defer query.close();
            var skip = self.start - self.home;
            while (self.ids.items.len < limit and try query.next()) {
                if (skip > 0 and self.ids.items.len == self.home) {
                    skip -= 1;
                    continue;
                }
                if (measure and query.columnInt(2).? != 0) {
                    self.folder_sizes.appendAssumeCapacity(query.columnInt(1).?);
                }
                self.ids.appendAssumeCapacity(query.columnInt(0).?);
            }
        }
        self.at_end = self.ids.items.len < limit or (selected != null and selected.? == limit);
        self.view = view.copy(self.text.allocator()) catch return false;
        self.stream = if (streaming) .{ .filter = plan.? } else null;
        self.version = version;
        return true;
    }

    // The full ID array already encodes the filters, ordering and total.
    // Only consult it inside the same validated snapshot as the name reads.
    fn locate(self: *const PageOrder, store: Store, target: Locate, output: *std.Io.Writer) !bool {
        const ids = self.ids.items;
        const offset: ?usize = switch (target) {
            .end => if (ids.len != 0) ids.len - 1 else null,
            .id => |id| std.mem.indexOfScalar(i64, ids, id),
            .name => |name| found: {
                const query = try store.prepare(locate_name);
                defer query.close();
                try query.bindInt(1, self.view.?.root);
                try query.bindInt(2, self.view.?.parent);
                try query.bindBlob(8, name);
                if (!try query.next()) break :found null;
                const id = query.columnInt(0).?;
                if (try query.next()) return false;
                break :found std.mem.indexOfScalar(i64, ids, id);
            },
            .prefix => |prefix| found: {
                const anchor = if (prefix.after) |id| std.mem.indexOfScalar(i64, ids, id) else null;
                var index = if (anchor) |i| i + 1 else 0;
                const query = try store.prepare("SELECT name FROM entries WHERE id = ?1;");
                defer query.close();
                // Nearby matches and cycling need just a few probes. For a
                // distant hit or miss on a large view, prefer the sibling scan.
                const probes = if (ids.len > 4096) 512 else ids.len;
                for (0..probes) |_| {
                    if (index == ids.len) index = 0;
                    try query.bindInt(1, ids[index]);
                    if (!try query.next()) return error.Sqlite;
                    if (hasPrefix(query.columnBytes(0).?, prefix.text)) break :found index;
                    try store.check(sqlite.sqlite3_reset(query.handle));
                    index += 1;
                }
                if (probes < ids.len) return false;
                break :found null;
            },
        };
        if (target == .prefix) {
            const id = if (offset) |i| ids[i] else null;
            try std.json.Stringify.value(.{ .offset = offset, .total = ids.len, .id = id }, .{}, output);
        } else {
            try std.json.Stringify.value(.{ .offset = offset, .total = ids.len }, .{}, output);
        }
        return true;
    }

    fn write(self: *const PageOrder, store: Store, page: Page, search_rows: ?*SearchRows, output: *std.Io.Writer) !void {
        const ids = self.ids.items;
        const start = @min(self.windowIndex(page).?, ids.len);
        const end = @min(start + @as(usize, @intCast(page.limit)), ids.len);
        try writeIds(store, ids[start..end], start, self.folder_sizes.items, search_rows, output);
    }

    fn writeIds(store: Store, ids: []const i64, start: usize, sizes: []const i64, search_rows: ?*SearchRows, output: *std.Io.Writer) !void {
        var json: std.json.Stringify = .{ .writer = output };
        try json.beginArray();
        try appendIds(store, ids, start, sizes, search_rows, &json);
        try json.endArray();
    }

    fn appendIds(store: Store, ids: []const i64, start: usize, sizes: []const i64, search_rows: ?*SearchRows, json: *std.json.Stringify) !void {
        const select = "SELECT id, root_id, parent_id, name, kind, ";
        const tail = ", modified_ms, extension, file_type, category FROM entries WHERE id = ?1;";
        const query = try store.prepare(if (sizes.len == 0) select ++ "size" ++ tail else select ++ "coalesce(?2, size)" ++ tail);
        defer query.close();
        for (ids, start..) |id, index| {
            try query.bindInt(1, id);
            if (sizes.len != 0) try query.bindInt(2, if (index < sizes.len) sizes[index] else null);
            if (!try query.next()) return error.Sqlite;
            try json.beginObject();
            try query.writeEntryFields(json);
            if (search_rows) |rows| {
                _ = try rows.tracePath(query.columnInt(2), null);
                try rows.writeTrail(json);
            }
            try json.endObject();
            try store.check(sqlite.sqlite3_reset(query.handle));
        }
    }
};

pub fn list(self: Store, root: i64, parent: ?i64, filters: Filters, page: Page, locate: ?Locate, order: ?*PageOrder, output: *std.Io.Writer) !void {
    try self.exec("BEGIN;");
    errdefer self.rollback();
    if (parent) |id| try self.requireFolder(root, id);
    const sort = page.sort orelse Sort{ .column = .name };
    const view: PageView = .{ .root = root, .parent = parent, .filters = filters, .page = page };
    if (locate) |target| {
        if (order) |cache| {
            if (cache.start == 0 and cache.at_end and try cache.hit(self, view) and try cache.locate(self, target, output))
                return self.exec("COMMIT;");
        }
        try self.locateEntry(root, parent, filters, page, sort, target, output);
        return self.exec("COMMIT;");
    }
    if (order) |cache| {
        if (try cache.hit(self, view) or try cache.load(self, view, null)) {
            try cache.write(self, page, null, output);
            return self.exec("COMMIT;");
        }
    }
    const fields = "SELECT id, root_id, parent_id, name, kind, {s}, modified_ms, extension, file_type, category";
    const names = comptime fields ++ namePage(list_from, list_by_name, " LIMIT ?5 OFFSET ?6");
    const listing = fields ++ list_from ++ list_by_field ++ " LIMIT ?5 OFFSET ?6;";
    const direction = @tagName(sort.direction);
    const measure = sort.column == .size and !filters.hasSize();
    var totals: FolderTotals = .{};
    defer totals.close();
    const size = if (measure) list_size ++ " AS size" else "size";
    var sql: [2048]u8 = undefined;
    const query = try self.prepare(if (sort.column == .name)
        try std.mem.printSentinel(&sql, names, .{ size, filters, direction, direction }, 0)
    else
        try std.mem.printSentinel(&sql, listing, .{ size, filters, sort.expression(measure), direction }, 0));
    defer query.close();
    try query.bindInt(1, root);
    try query.bindInt(2, parent);
    try query.bindPage(3, page);
    try filters.bind(query);
    if (measure) try totals.bind(query, root);
    try query.writeEntries(output);
    try self.exec("COMMIT;");
}

fn locateEntry(self: Store, root: i64, parent: ?i64, filters: Filters, page: Page, sort: Sort, target: Locate, output: *std.Io.Writer) !void {
    // Keep only the target. Count preceding siblings and all matches together.
    // LEFT JOIN keeps the total intact on a miss, when sum() returns NULL.
    const rank = "WITH siblings AS NOT MATERIALIZED (" ++
        "SELECT id, name, {s} AS tie_name, kind = 'directory' AS folder, {s} AS sort_key" ++ list_from ++
        \\), target AS MATERIALIZED ({s})
        \\SELECT sum({s}), count(*), (SELECT id FROM target)
        \\FROM siblings AS s LEFT JOIN target AS t ON true;
    ;
    // Does s come before t? Only the primary key changes direction, so the
    // name and ID ties stay ascending either way. Compare each key once.
    const compare =
        \\CASE
        \\    WHEN t.id IS NULL THEN NULL
        \\    WHEN s.folder <> t.folder THEN s.folder
        \\    WHEN t.sort_key IS NULL THEN s.sort_key IS NOT NULL OR (s.tie_name, s.id) < (t.tie_name, t.id)
        \\    ELSE
    ;
    const precedes = switch (sort.direction) {
        .asc => compare ++ " (s.sort_key, s.tie_name, s.id) < (t.sort_key, t.tie_name, t.id) END",
        .desc => compare ++ " (t.sort_key, s.tie_name, s.id) < (s.sort_key, t.tie_name, t.id) END",
    };
    const by_id = "SELECT * FROM siblings WHERE id = ";
    const by_name = by_id ++ "(" ++ locate_name ++ ")";
    // Prefer candidates strictly after the visible anchor, then wrap. A
    // missing anchor puts every candidate in the same group. IS TRUE keeps
    // NULL comparisons in the wrap group alongside the anchor itself.
    const matches = "SELECT * FROM siblings WHERE jffi_prefix(name, ?8)";
    const order = "t.folder DESC, t.sort_key {s} NULLS LAST, t.tie_name, t.id LIMIT 1";
    const first_match = "SELECT * FROM (" ++ matches ++ ") AS t ORDER BY " ++ order;
    // LIMIT -1 prevents flattening the joined subquery. Stream each matching
    // sort key once even when both the comparison and order need a folder size.
    const next_match = "WITH anchor AS MATERIALIZED (" ++ by_id ++ "?9) " ++
        "SELECT t.* FROM (" ++ matches ++ " LIMIT -1) AS t LEFT JOIN anchor AS s ON true " ++
        "ORDER BY ({s}) IS TRUE DESC, " ++ order;
    var match_sql: [1024]u8 = undefined;
    const selection = switch (target) {
        .id => by_id ++ "?8",
        .name => by_name,
        .prefix => |prefix| if (prefix.after != null)
            try std.fmt.bufPrint(&match_sql, next_match, .{ precedes, @tagName(sort.direction) })
        else
            try std.fmt.bufPrint(&match_sql, first_match, .{@tagName(sort.direction)}),
        .end => "",
    };
    // jffi_name already breaks ties by exact spelling.
    const tie = if (sort.column == .name) "0" else "lower(CAST(name AS TEXT))";
    const measure = target != .end and sort.column == .size and !filters.hasSize();
    var totals: FolderTotals = .{};
    defer totals.close();
    const key = if (measure) list_size else sort.expression(false);
    const count = "SELECT nullif(count(*), 0) - 1, count(*)";
    // Without filters entries_parent covers the count on its own.
    const unfiltered_end = target == .end and page.category == null and page.file_type == null and filters.empty();
    var sql: [2048]u8 = undefined;
    const query = try self.prepare(if (unfiltered_end)
        count ++ list_parent
    else if (target == .end)
        try std.mem.printSentinel(&sql, count ++ list_from, .{filters}, 0)
    else
        try std.mem.printSentinel(&sql, rank, .{ tie, key, filters, selection, precedes }, 0));
    defer query.close();
    try query.bindInt(1, root);
    try query.bindInt(2, parent);
    if (!unfiltered_end) try query.bindFilters(3, page);
    if (measure) try totals.bind(query, root);
    try filters.bind(query);
    switch (target) {
        .id => |id| try query.bindInt(8, id),
        .name => |name| try query.bindBlob(8, name),
        .prefix => |prefix| {
            try query.bindBlob(8, prefix.text);
            if (prefix.after) |id| try query.bindInt(9, id);
        },
        .end => {},
    }
    if (!try query.next()) return error.Sqlite;
    if (target == .prefix) {
        return std.json.Stringify.value(.{ .offset = query.columnInt(0), .total = query.columnInt(1).?, .id = query.columnInt(2) }, .{}, output);
    }
    try std.json.Stringify.value(.{ .offset = query.columnInt(0), .total = query.columnInt(1).? }, .{}, output);
}

// The listing, size sort and selection lookup must agree about totals. Keep
// one child cursor per read transaction. Each directory is visited once,
// summing regular files and queueing only pending directory IDs.
const FolderTotals = struct {
    const allocator = std.heap.smp_allocator;
    const tag = "jffi.folder_totals";

    children: ?Statement = null,
    pending: std.ArrayList(i64) = .empty,

    fn open(self: *FolderTotals, store: Store, root: i64) !void {
        self.children = try store.prepare(
            "SELECT kind = 'directory', CASE kind WHEN 'directory' THEN id WHEN 'file' THEN size END" ++
                " FROM entries INDEXED BY entries_parent WHERE parent_id = ?2 AND root_id = ?1;",
        );
        try self.children.?.bindInt(1, root);
    }

    fn close(self: *FolderTotals) void {
        if (self.children) |query| query.close();
        self.pending.deinit(allocator);
    }

    fn sum(self: *FolderTotals, id: i64) !i64 {
        const children = self.children.?;
        var total: i64 = 0;
        try self.pending.append(allocator, id);
        while (self.pending.pop()) |parent| {
            try children.bindInt(2, parent);
            while (try children.next()) {
                // SQLite converts NULL to zero for links and unknown sizes.
                const value = sqlite.sqlite3_column_int64(children.handle, 1);
                if (sqlite.sqlite3_column_int(children.handle, 0) != 0) {
                    try self.pending.append(allocator, value);
                } else {
                    total = try std.math.add(i64, total, value);
                }
            }
            try children.store.check(sqlite.sqlite3_reset(children.handle));
        }
        return total;
    }

    // Only the owning statement can use this pointer. It is finalized before
    // the stack-local reader is released, including on error.
    fn bind(self: *FolderTotals, query: Statement, root: i64) !void {
        try self.open(query.store, root);
        try query.store.check(sqlite.sqlite3_bind_pointer(query.handle, 14, self, tag, null));
    }

    fn scalar(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
        const context = sqlite.sqlite3_value_pointer(args[0], tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing folder reader", -1);
        const self: *FolderTotals = @ptrCast(@alignCast(context));
        const total = self.sum(sqlite.sqlite3_value_int64(args[1])) catch |err|
            return sqlite.sqlite3_result_error(ctx, @errorName(err).ptr, -1);
        sqlite.sqlite3_result_int64(ctx, total);
    }
};

pub fn folderSizes(self: Store, root: i64, ids: []const i64, output: *std.Io.Writer) !void {
    try self.exec("BEGIN;");
    defer self.rollback();
    const folder = try self.prepare("SELECT size FROM entries WHERE root_id = ?1 AND id = ?2 AND kind = 'directory';");
    defer folder.close();
    try folder.bindInt(1, root);
    var totals: FolderTotals = .{};
    defer totals.close();
    try totals.open(self, root);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginObject();
    for (ids) |id| {
        try folder.bindInt(2, id);
        const found = try folder.next();
        const saved = if (found) folder.columnInt(0) else null;
        try self.check(sqlite.sqlite3_reset(folder.handle));
        if (!found) continue;
        const total = saved orelse try totals.sum(id);
        var key: [24]u8 = undefined;
        try json.objectField(try std.fmt.bufPrint(&key, "{d}", .{id}));
        try json.write(total);
    }
    try json.endObject();
}

// An immutable list of IDs travels with each page. History never authorizes
// access or changes scope. A saved column order always wins over a boost.
const Relevance = struct {
    const tag = "jffi.relevance";
    const allocator = std.heap.smp_allocator;

    criteria: Search,
    parents: ?Statement = null,
    visible: std.AutoHashMapUnmanaged(i64, bool) = .empty,
    path: std.ArrayList(i64) = .empty,

    fn close(self: *Relevance) void {
        if (self.parents) |p| p.close();
        self.visible.deinit(allocator);
        self.path.deinit(allocator);
    }

    fn bind(self: *Relevance, query: Statement) !void {
        try query.store.check(sqlite.sqlite3_bind_pointer(query.handle, 14, self, tag, null));
        if (self.criteria.hide_noise and self.parents == null) {
            self.parents = try query.store.prepare("SELECT parent_id, name FROM entries WHERE id = ?1;");
        }
    }

    // Match SQLite lower() on the original filename bytes. Resetting the
    // parent statement would otherwise rebuild the IN list for each folder.
    fn hidden(name: []const u8) bool {
        inline for (.{ "node_modules", ".git", ".cache", "caches", "__pycache__", "deriveddata", ".venv" }) |key| {
            if (std.ascii.eqlIgnoreCase(name, key)) return true;
        }
        return false;
    }

    // Only inspect ancestors of actual hits, once per directory per read.
    // The selected scope itself is a boundary: explicitly opening a hidden
    // folder and searching inside it should still find its contents.
    fn allowed(self: *Relevance, start: i64) !bool {
        const p = self.parents.?;
        var id = start;
        if (self.visible.count() >= 65536) self.visible.clearRetainingCapacity();
        self.path.clearRetainingCapacity();
        var result = true;
        while (id != 0 and self.criteria.parent != id) {
            if (self.visible.get(id)) |known| {
                result = known;
                break;
            }
            if (self.path.items.len > 4096) return error.CyclicPath;
            try self.path.append(allocator, id);
            try p.bindInt(1, id);
            if (!try p.next()) return error.FolderNotFound;
            id = p.columnInt(0) orelse 0;
            result = !hidden(p.columnBytes(1).?);
            try p.store.check(sqlite.sqlite3_reset(p.handle));
            if (!result) break;
        }
        for (self.path.items) |folder| try self.visible.put(allocator, folder, result);
        return result;
    }

    fn filter(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
        const ptr = sqlite.sqlite3_value_pointer(args[0], tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing folder visibility", -1);
        const self: *Relevance = @ptrCast(@alignCast(ptr));
        const ok = self.allowed(sqlite.sqlite3_value_int64(args[1])) catch |err|
            return sqlite.sqlite3_result_error(ctx, @errorName(err).ptr, -1);
        sqlite.sqlite3_result_int(ctx, @intFromBool(ok));
    }

    fn priority(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
        const ptr = sqlite.sqlite3_value_pointer(args[0], tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing search preferences", -1);
        const self: *const Relevance = @ptrCast(@alignCast(ptr));
        const id = sqlite.sqlite3_value_int64(args[1]);
        const parent = sqlite.sqlite3_value_int64(args[2]);
        sqlite.sqlite3_result_int(ctx, self.boostFor(id, parent));
    }

    fn boostFor(self: *const Relevance, id: i64, parent: i64) c_int {
        for (self.criteria.recent, 0..) |recent, i| {
            if (id == recent) return @intCast(i);
        }
        for (self.criteria.frequent, 0..) |folder, i| {
            if (id == folder or parent == folder) return @intCast(64 + i);
        }
        return 128;
    }

    // Enumerate small folders directly. For a very large one it can be
    // cheaper to seek to the prefix and stop after the requested page.
    // Partition a copy so the order used to assign priorities stays intact.
    fn partitionFolders(self: *Relevance, store: Store, folders: []i64) !usize {
        if (folders.len == 0) return 0;
        const probe = try store.prepare("SELECT 1 FROM entries INDEXED BY entries_parent WHERE parent_id=?1 LIMIT 1 OFFSET 4096;");
        defer probe.close();
        var small: usize = 0;
        var large = folders.len;
        for (self.criteria.frequent) |parent| {
            try probe.bindInt(1, parent);
            if (try probe.next()) {
                large -= 1;
                folders[large] = parent;
            } else {
                folders[small] = parent;
                small += 1;
            }
            try store.check(sqlite.sqlite3_reset(probe.handle));
        }
        return small;
    }

    const visibility = " AND jffi_visible(?14, CASE kind WHEN 'directory' THEN id ELSE parent_id END)";
    const boost = "jffi_priority(?14, id, parent_id), ";
};

// A boost can only move an item earlier in its match tier. Take the natural
// prefix window up to the requested page, add *all* eligible priority hits,
// then deduplicate and rank. The simple infix pass is needed only for a
// common substring without enough prefixes. An incomplete window is never
// published: fall back to the full match below.
fn rankedWindow(self: Store, relevance: *Relevance, page: Page, online_only: bool, rows: *SearchRows) !bool {
    const criteria = relevance.criteria;
    if (page.sort != null or criteria.parent != null or page.offset > 4096 or
        criteria.term.len == 0 or std.mem.indexOfScalar(u8, criteria.term, '"') != null) return false;
    var upper_buffer: [256]u8 = undefined;
    const upper = prefixUpperBound(criteria.term, &upper_buffer) orelse return false;
    const end = page.offset + page.limit;
    const filtered = criteria.byType(page) and !criteria.needsMatcher();
    const enough = !filtered and try hasPrefixes(self, criteria.term, upper, end);
    var folder_ids: [64]i64 = undefined;
    if (criteria.frequent.len > folder_ids.len) return false;
    const folders = folder_ids[0..criteria.frequent.len];
    const split = try relevance.partitionFolders(self, folders);
    var window_ids: ?[]const i64 = null;
    if (filtered) {
        if (!criteria.prioritize(page)) return rows.filteredNames(criteria, page, latest_schema, online_only, relevance);
        if (split != folders.len or end > rows.ids.len) return false;
        // Promotions can move a result from below the requested page.
        // Combine the complete leading window with every priority hit.
        var first = page;
        first.offset = 0;
        first.limit = end;
        if (!try rows.filteredNames(criteria, first, latest_schema, online_only, relevance)) return false;
        window_ids = try rows.candidates.allocator().dupe(i64, rows.ids[0..rows.id_count]);
        rows.id_count = 0;
    } else if (!enough) {
        if (criteria.needsMatcher()) return false;
        const strategy = filenameStrategy(criteria.term, latest_schema, false);
        if (split == folders.len and try InfixPlan.eligible(self, criteria, page, latest_schema, online_only)) {
            if (strategy == .trigram and try rows.shortlist(criteria.term)) {
                rows.postings = try rows.candidates.allocator().dupe(i64, rows.ids[0..rows.id_count]);
                rows.id_count = 0;
                return false;
            }
            const prefixes = try RankedSeek.count(self, criteria, upper);
            switch (try InfixPlan.choose(rows, strategy, criteria.term, page.limit, prefixes)) {
                .window => |ids| window_ids = ids,
                .sparse => |hits| {
                    rows.postings = hits;
                    return false;
                },
            }
        } else if (!try self.hasManySubstringHits(strategy, criteria.term, dense_cutoff)) return false;
    }

    const lexical = "phlr_fold(name), id";
    const location = if (criteria.root != null) " AND root_id = ?8" else if (online_only)
        " AND root_id IN (SELECT id FROM roots WHERE online=1)"
    else
        "";
    // Share precisely the same filters between both windows and the promoted set.
    var predicates: [640]u8 = undefined;
    const filters = try std.fmt.bufPrint(&predicates, " AND (?2 IS NULL OR (kind='file' AND category=?2)) AND (?3 IS NULL OR file_type=?3){f}{s}{s}", .{ criteria.filters, location, if (criteria.hide_noise) Relevance.visibility else "" });
    const window = "SELECT id FROM entries INDEXED BY entries_filename_order WHERE ";
    const end_window = " ORDER BY " ++ lexical ++ " LIMIT ?15";
    const extras = "SELECT value FROM carray(?16) UNION ALL SELECT value FROM carray(?17)" ++
        " UNION ALL SELECT id FROM carray(?18) CROSS JOIN entries INDEXED BY entries_parent ON parent_id=value";
    const infix = "instr(phlr_fold(name), lower(?1)) > 1";
    const order = "CASE WHEN phlr_fold(name) = lower(?1) THEN 0 WHEN " ++ infix ++ " THEN 2 ELSE 1 END";
    // Each folder is its own priority tier. A single shared LIMIT could
    // omit a higher-ranked folder whose matching names sort later. When
    // there are too few prefixes, all of them are already in the first
    // window, so only the infix tier needs extra candidates.
    var extra_sql: [1280]u8 = undefined;
    const large = if (split == folders.len) "" else try std.fmt.bufPrint(&extra_sql, " UNION SELECT hit.id FROM carray(?19) AS favorite CROSS JOIN entries AS hit ON hit.id IN (" ++ window ++
        "{s} AND parent_id = favorite.value{s}" ++ end_window ++ ")", .{ if (enough) prefix_match else infix, filters });
    var sql: [4096]u8 = undefined;
    const query = try self.prepare(try std.mem.printSentinel(&sql, "WITH candidates AS (SELECT id FROM (" ++ window ++ prefix_match ++ "{s}" ++ end_window ++ ")" ++
        "{s}{s}{s}" ++
        " UNION SELECT id FROM entries WHERE id IN (" ++ extras ++ ") AND {s}{s}{s})" ++
        " SELECT entries.id FROM candidates CROSS JOIN entries USING(id)" ++
        " ORDER BY " ++ order ++ ", " ++ Relevance.boost ++ lexical ++ " LIMIT ?4 OFFSET ?5;", .{
        filters,
        if (enough) "" else if (window_ids != null) " UNION SELECT value FROM carray(?20)" else " UNION SELECT id FROM (" ++ window ++ infix,
        if (enough or window_ids != null) "" else filters,
        if (enough or window_ids != null) "" else end_window ++ ")",
        if (enough) prefix_match else "instr(phlr_fold(name), lower(?1)) > 0",
        filters,
        large,
    }, 0));
    defer query.close();
    try query.bindText(1, criteria.term);
    try query.bindPage(2, page);
    try query.bindText(6, upper);
    try criteria.filters.bind(query);
    if (criteria.root) |root| try query.bindInt(8, root);
    try relevance.bind(query);
    // The filtered window already contains every prefix needed for this page.
    try query.bindInt(15, if (filtered) 0 else end);
    if (window_ids) |ids| try query.bindIds(20, ids);
    for ([_][]const i64{ criteria.recent, criteria.frequent, folders[0..split], folders[split..] }, 16..) |ids, index| {
        if (index == 19 and large.len == 0) continue;
        try query.bindIds(@intCast(index), ids);
    }
    while (try query.next()) {
        rows.ids[rows.id_count] = query.columnInt(0).?;
        rows.id_count += 1;
    }
    if (rows.id_count == page.limit) return true;
    rows.id_count = 0;
    return false;
}

// Conventional single-word searches keep the prefix windows and cached plans
// below. Other queries shortlist candidates in FTS and verify the whole name
// before ranking, counting or taking a page. An old index has raw ASCII-lower
// postings, so never require those to find canonically equivalent spellings.
fn matchingSearch(self: Store, criteria: Search, page: Page, count: bool, version: i64, online_only: bool, order: ?*PageOrder, output: *std.Io.Writer) !void {
    var relevance: Relevance = .{ .criteria = criteria };
    defer relevance.close();
    var json: std.json.Stringify = .{ .writer = output };
    var rows: SearchRows = .{
        .json = &json,
        .scope = .small,
        .parents = try self.prepare("SELECT parent_id, name FROM entries WHERE id = ?1;"),
    };
    defer rows.close();
    const ranked = !count and criteria.prioritize(page);
    const view = criteria.orderedView(page);
    const cache = if (builtin.os.tag == .windows and version >= 13 and !count) order else null;
    if (cache) |saved| {
        if (try saved.hit(self, view)) return saved.write(self, page, &rows, output);
    }
    if (!count and version >= 13 and try self.rankedWindow(&relevance, page, online_only, &rows)) {
        try rows.rememberTotal(cache, criteria.view(page));
        return PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
    }
    // With only metadata and visibility filters every nonempty name has
    // the same rank. The filename index already has the final tie order.
    const filter_only = builtin.os.tag == .windows and criteria.term.len == 0;
    if (filter_only and !count and try rows.filteredNames(criteria, page, version, online_only, &relevance)) {
        return PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
    }
    const matcher: ?*sqlite.jffi_query = if (filter_only) null else sqlite.jffi_query_new(
        criteria.term.ptr,
        criteria.term.len,
        @intFromBool(criteria.fuzzy),
    ) orelse return error.OutOfMemory;
    defer if (matcher) |m| sqlite.jffi_query_free(m);
    const filter = if (matcher) |m| sqlite.jffi_query_filter(m) else null;
    const indexed = version >= 13 and filter != null;
    // A literal, exact FTS phrase needs no additional ranking for totals or
    // explicit sorts. Multi-word, fuzzy and ambiguous phrases still verify.
    const literal = builtin.os.tag == .windows and indexed and !criteria.needsMatcher();
    const name = if (literal) filenameStrategy(criteria.term, version, false) else .literal;
    const use_category = criteria.byType(page) and (filter_only or (literal and try self.preferCategory(criteria, page, name, version)));
    const exact = !use_category and (count or page.sort != null) and exactPosting(name, criteria.term);
    const source = if (use_category)
        "entries INDEXED BY entries_category WHERE "
    else if (filter_only and criteria.root == null and criteria.filters.extension == null)
        "entries NOT INDEXED WHERE "
    else if (rows.postings != null)
        "carray(?6) CROSS JOIN entries ON entries.id = value WHERE "
    else if (!indexed)
        "entries WHERE "
    else if (sqlite.jffi_query_short(matcher) != 0)
        "short_filename_search CROSS JOIN entries ON entries.id = short_filename_search.rowid WHERE short_filename_search MATCH ?6 AND "
    else
        "filename_search CROSS JOIN entries ON entries.id = filename_search.rowid WHERE filename_search MATCH ?6 AND ";
    const location = if (criteria.root != null)
        " AND root_id = ?8"
    else if (online_only and (builtin.os.tag != .windows or !try RankedSeek.covers(self, criteria, online_only)))
        " AND root_id IN (SELECT id FROM roots WHERE online = 1)"
    else
        "";
    var sort_buffer: [256]u8 = undefined;
    const lexical = "phlr_fold(name), id";
    const ordering = if (page.sort) |sort| try std.fmt.bufPrint(&sort_buffer, "{s} {s} NULLS LAST, {s}", .{
        sort.expression(false), if (sort.direction == .desc) "DESC" else "ASC", if (sort.column == .name) "id" else lexical,
    }) else if (filter_only)
        lexical
    else if (ranked)
        "jffi_rank(?1, name), " ++ Relevance.boost ++ lexical
    else
        "jffi_rank(?1, name), " ++ lexical;
    const from = "{s} SELECT {s} FROM {s}{s}{s}" ++
        " AND (?2 IS NULL OR (kind = 'file' AND category = ?2)) AND (?3 IS NULL OR file_type = ?3){f}{s}{s}{s}";
    // The full matcher must visit every candidate before applying LIMIT.
    // Keep nearby IDs only on that path. Prefix probes above stay small.
    var window = page;
    if (cache != null) {
        window.offset = @max(0, page.offset - page.limit);
        window.limit = @min(combined_cutoff, 6 * page.limit);
    }
    var selected: ?i64 = null;
    const top: ?[]const u8 = if (page.sort) |sort|
        sort.topExpression()
    else if (filter_only)
        null
    else if (criteria.hide_noise)
        "jffi_best(?16, id, name, parent_id, kind = 'directory')"
    else if (ranked)
        "jffi_best(?16, id, name, parent_id, NULL)"
    else
        "jffi_best(?16, id, name, NULL, NULL)";
    var keys = cache != null and top != null and
        window.offset <= combined_cutoff - window.limit;
    while (true) {
        const rank_in_heap = keys and page.sort == null;
        const args = .{
            if (criteria.parent != null) search_folders else "",
            if (count) "count(*)" else if (keys) top.? else "id",
            source,
            if (use_category) categoryMatch(page, false) else "1",
            if (filter_only or exact or rank_in_heap) "" else " AND jffi_rank(?1, name) >= 0",
            criteria.filters,
            location,
            if (criteria.parent != null) " AND parent_id IN (SELECT folder_id FROM folders)" else "",
            if (criteria.hide_noise and !rank_in_heap) Relevance.visibility else "",
        };
        var sql: [2048]u8 = undefined;
        const query = try self.prepare(if (count or keys)
            try std.mem.printSentinel(&sql, from ++ ";", args, 0)
        else
            try std.mem.printSentinel(&sql, from ++ " ORDER BY {s} LIMIT ?4 OFFSET ?5;", args ++ .{ordering}, 0));
        defer query.close();
        if (ranked or criteria.hide_noise) try relevance.bind(query);
        if (matcher) |m| try self.check(sqlite.jffi_bind_query(query.handle, 1, m));
        if (count or keys) try query.bindFilters(2, page) else try query.bindPage(2, window);
        if (rows.postings) |hits| {
            try query.bindIds(6, hits);
        } else if (indexed and !use_category) try query.bindText(6, std.mem.span(filter));
        try criteria.filters.bind(query);
        if (criteria.root) |root| try query.bindInt(8, root);
        if (criteria.parent) |parent| try query.bindInt(9, parent);
        if (count) {
            if (!try query.next()) return error.Sqlite;
            return std.json.Stringify.value(.{ .total = query.columnInt(0).? }, .{}, output);
        }

        if (keys) {
            const limit: usize = @intCast(window.offset + window.limit);
            const ordering_key: PageOrder.Top.Order = if (page.sort) |sort|
                .{ .column = sort }
            else
                .{ .rank = .{ .matcher = matcher.?, .relevance = &relevance } };
            if (try PageOrder.Top.read(query, ordering_key, rows.ids[0..limit])) |total| {
                window.offset = 0;
                window.limit = @intCast(limit);
                rows.id_count = @min(limit, @as(usize, @intCast(total)));
                selected = total;
                break;
            }
            // Unusual storage classes or long sort keys need SQLite's ordering.
            keys = false;
            continue;
        }
        while (try query.next()) {
            rows.ids[rows.id_count] = query.columnInt(0).?;
            rows.id_count += 1;
        }
        break;
    }
    const ids = rows.ids[0..rows.id_count];
    if (cache) |saved| try saved.rememberMatches(self, view, ids, window, selected, null);
    const first = @min(ids.len, @as(usize, @intCast(page.offset - window.offset)));
    const last = @min(ids.len, first + @as(usize, @intCast(page.limit)));
    try PageOrder.writeIds(self, ids[first..last], 0, &.{}, &rows, output);
}

pub const Search = struct {
    term: []const u8,
    fuzzy: bool = false,
    hide_noise: bool = false,
    recent: []const i64 = &.{},
    frequent: []const i64 = &.{},
    root: ?i64 = null,
    parent: ?i64 = null,
    filters: Filters = .{},

    // History changes the order within a tier, never the number of matches.
    fn view(self: Search, page: Page) PageView {
        return .{
            .root = self.root,
            .parent = self.parent,
            .term = self.term,
            .filters = self.filters,
            .page = page,
            .fuzzy = self.fuzzy,
            .hide_noise = self.hide_noise,
        };
    }

    fn prioritize(self: Search, page: Page) bool {
        return page.sort == null and self.term.len != 0 and (self.recent.len != 0 or self.frequent.len != 0);
    }

    fn orderedView(self: Search, page: Page) PageView {
        var key = self.view(page);
        if (self.prioritize(page)) {
            key.recent = self.recent;
            key.frequent = self.frequent;
        }
        return key;
    }

    fn byType(self: Search, page: Page) bool {
        return builtin.os.tag == .windows and self.root == null and self.filters.extension == null and
            (page.category != null or page.file_type != null);
    }

    // The matcher treats a quoted word literally and allows edits only
    // from four characters onward. Keep phrases and embedded quotes with
    // the parser so removing syntax can never turn one word into several.
    fn simplifyWord(self: *Search) void {
        const text = self.term;
        if (text.len > 2 and text[0] == '"' and text[text.len - 1] == '"') {
            const word = text[1 .. text.len - 1];
            for (word) |c| if (c == '"' or c == 0 or std.ascii.isWhitespace(c)) return;
            self.term = word;
            self.fuzzy = false;
        } else if (self.fuzzy and (std.unicode.utf8CountCodepoints(text) catch return) < 4) {
            self.fuzzy = false;
        }
    }

    fn needsMatcher(self: Search) bool {
        const name = self.term;
        if (name.len == 0) return false;
        if (self.fuzzy or (name.len > 2 and name[0] == '"' and name[name.len - 1] == '"')) return true;
        for (name) |byte| if (std.ascii.isWhitespace(byte)) return true;
        return false;
    }

    fn localStrategy(self: Search) SearchStrategy {
        return if (self.term.len == 0) .all else .literal;
    }

    fn needsScopeCheck(self: Search, strategy: SearchStrategy) bool {
        return self.parent != null and strategy != .literal and strategy != .all;
    }
};

fn nonAscii(text: []const u8) bool {
    for (text) |c| if (c >= 128) return true;
    return false;
}

pub fn search(self: Store, request: Search, page: Page, result: enum { rows, count, page }, order: ?*PageOrder, output: *std.Io.Writer) !void {
    try self.exec("BEGIN;");
    errdefer self.rollback();
    const version = try self.schemaVersion();
    var criteria = request;
    const unicode = nonAscii(request.term) and std.mem.indexOfScalar(u8, request.term, 0) == null;
    const normalized = if (unicode) sqlite.jffi_fold(request.term.ptr, request.term.len) orelse return error.OutOfMemory else null;
    defer if (normalized) |ptr| std.c.free(ptr);
    if (normalized) |ptr| criteria.term = std.mem.span(ptr);
    if (builtin.os.tag == .windows and version >= 13) criteria.simplifyWord();
    const term = criteria.term;
    const online_only = !page.include_offline and version >= 5;
    if (criteria.root) |root| {
        if (version == 0) return error.RootNotFound;
        const location = try self.prepare(if (version >= 5)
            "SELECT online FROM roots WHERE id = ?1;"
        else
            "SELECT 1 FROM roots WHERE id = ?1;");
        defer location.close();
        try location.bindInt(1, root);
        if (!try location.next()) return error.RootNotFound;
        if (criteria.parent) |id| try self.requireFolder(root, id);
        if (online_only and location.columnInt(0).? == 0) {
            try self.exec("COMMIT;");
            return output.writeAll(switch (result) {
                .count => "{\"total\":0}",
                .page => "{\"rows\":[],\"total\":0}",
                .rows => "[]",
            });
        }
    }
    const view = criteria.view(page);
    const literal = (!criteria.needsMatcher() and !criteria.hide_noise and (!unicode or version >= 13)) or
        std.mem.indexOfScalar(u8, term, 0) != null;
    if (result == .count) {
        if (try PageOrder.knownTotal(order, self, view)) |total| {
            try std.json.Stringify.value(.{ .total = total }, .{}, output);
        } else if (!literal) {
            try self.matchingSearch(criteria, page, true, version, online_only, order, output);
        } else {
            const total = if (order) |cache|
                try cache.extent.measure(self, view, criteria, version, online_only)
            else
                try self.searchTotal(criteria, page, version, online_only);
            try std.json.Stringify.value(.{ .total = total }, .{}, output);
        }
        return self.exec("COMMIT;");
    }
    if (result == .page) try output.writeAll("{\"rows\":");
    if (literal)
        try self.searchPage(criteria, view, version, online_only, order, output)
    else
        try self.matchingSearch(criteria, page, false, version, online_only, order, output);
    if (result == .page) {
        // Never start a count here. Check the key and data version while
        // the transaction that supplied the rows is still open.
        const total = try PageOrder.knownTotal(order, self, view);
        try output.writeAll(",\"total\":");
        try std.json.Stringify.value(total, .{}, output);
        try output.writeByte('}');
    }
    try self.exec("COMMIT;");
}

fn searchPage(self: Store, criteria: Search, view: PageView, version: i64, online_only: bool, order: ?*PageOrder, output: *std.Io.Writer) !void {
    const term = criteria.term;
    const page = view.page;
    var json: std.json.Stringify = .{ .writer = output };
    var rows: SearchRows = .{
        .json = &json,
        .scope = .small,
        .parents = try self.prepare("SELECT parent_id, name FROM entries WHERE id = ?1;"),
    };
    defer rows.close();

    const prioritized = criteria.prioritize(page) and std.mem.indexOfScalar(u8, term, 0) == null;
    // A cached result already has the final ranking. Consult it before
    // asking SQLite for a reverse read near the end of the same view.
    if (order) |cache| {
        const key = if (prioritized) criteria.orderedView(page) else view;
        if (try cache.hit(self, key)) return cache.write(self, page, &rows, output);
        // Returning to the top can reuse an existing sparse order.
        // Never build one just to serve the first page.
        if (builtin.os.tag == .windows and page.offset == 0 and cache.extent.seek.reusable(criteria) and
            try cache.extent.matches(self, view))
        {
            const ids = cache.extent.seek.ordered.?;
            const n = @min(ids.len, @as(usize, @intCast(page.limit)));
            return PageOrder.writeIds(self, ids[0..n], 0, &.{}, &rows, output);
        }
        // Keep the first page independent of the count. During ordinary
        // scrolling, switch to a seek once cheap prefix reads run out.
        const warm = page.offset != 0 and try cache.extent.matches(self, view);
        const eligible = RankedSeek.eligible(criteria, page, version) and
            (!prioritized or std.mem.indexOfScalar(u8, term, '"') == null);
        if (builtin.os.tag == .windows and !warm and eligible and criteria.filters.empty() and
            page.offset <= combined_cutoff - page.limit and
            try RankedSeek.prefixWindow(self, criteria, key, online_only, &rows, cache))
            return PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
        // The Windows pane repeats the last visible row to verify the
        // boundary, so its second request starts at offset 99.
        const next_page = (Page{}).limit - @as(i64, @intFromBool(builtin.os.tag == .windows));
        const seek = page.offset != 0 and eligible and
            (warm or page.offset >= 4096 or (page.offset >= next_page and try RankedSeek.outsidePrefix(self, criteria, page))) and
            (warm or try RankedSeek.covers(self, criteria, online_only));
        if (seek or (!prioritized and (page.offset >= 32768 or (warm and page.offset >= 512)))) {
            if (builtin.os.tag == .windows and seek and !warm and page.offset <= scoped_cutoff and
                try InfixPlan.leading(self, criteria, key, &rows, cache))
                return PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
            const size = try cache.extent.measure(self, view, criteria, version, online_only);
            if ((seek and try cache.extent.seek.read(self, criteria, page, size, online_only, &rows, cache.extent.text.allocator())) or
                (!prioritized and try rows.tail(criteria, page, version, online_only, &cache.extent)))
            {
                try PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
                return;
            }
        }
    }
    if (prioritized) {
        try self.matchingSearch(criteria, page, false, version, online_only, order, output);
        return;
    }
    if (term.len == 0 and (!criteria.filters.empty() or page.file_type != null) and
        try rows.filteredNames(criteria, page, version, online_only, null))
    {
        try PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
        return;
    }
    rows.scope = try self.searchScope(criteria, version);
    var remaining = page;
    var infix_only = false;
    const filtered = try self.filteredStrategy(criteria, version, page, online_only, &rows);
    const extension_index = filtered == .extension_order;
    if (filtered == .prefix_window) {
        try PageOrder.writeIds(self, rows.ids[0..rows.id_count], 0, &.{}, &rows, output);
        return;
    }
    const primary = filtered orelse if (criteria.parent != null) criteria.localStrategy() else filenameStrategy(term, version, false);
    // Cache only complete SQL orderings. Ranked prefix/infix merging and
    // post-query scope checks still have work to do after a query returns.
    const cached = if (page.sort != null or (criteria.parent != null and term.len != 0) or (term.len == 0 and
        (!criteria.filters.empty() or page.category != null or page.file_type != null))) order else null;
    if (cached) |cache| {
        if ((page.sort != null or filtered != null) and !criteria.needsScopeCheck(primary) and
            try cache.load(self, view, .{ .online_only = online_only, .strategy = primary }))
        {
            try cache.write(self, page, &rows, output);
            return;
        }
    }
    try json.beginArray();
    if ((filtered == null or extension_index) and version >= 7 and page.sort == null) {
        var upper_buffer: [256]u8 = undefined;
        const upper = prefixUpperBound(term, &upper_buffer);
        if (upper != null or (criteria.parent != null and term.len == 0)) {
            const strategy: SearchStrategy = if (extension_index) .extension_prefix else if (upper != null) .prefix else .ordered;
            const emitted = try rows.fetch(criteria, page, online_only, strategy, upper, false);
            remaining.limit -= emitted;
            remaining.offset += emitted;
            // A scoped probe is bounded. Its fallback must still consider later
            // prefixes, skipping only rows already sent to the client.
            if (criteria.parent == null and (page.offset == 0 or emitted > 0)) {
                infix_only = true;
                remaining.offset = 0;
            } else if (extension_index) {
                // This page starts after the last prefix. Count only those
                // prefixes to resume the infixes without ranking the whole type.
                const count = try self.searchQuery(criteria, page, online_only, .extension_prefix, false, .count);
                defer count.close();
                try count.bindText(6, upper.?);
                if (!try count.next()) return error.Sqlite;
                remaining.offset -= count.columnInt(0).?;
                infix_only = true;
            }
        }
    }
    if (remaining.limit > 0) {
        var strategy = primary;
        if (extension_index and page.sort == null and term.len > 0) {
            strategy = try self.extensionInfix(criteria, &rows);
        } else if (page.sort == null and filtered == null and strategy == .trigram and try rows.shortlist(term)) {
            strategy = .candidates;
        } else if (infix_only and (strategy == .trigram or strategy == .short)) {
            if (filtered == null and try InfixPlan.eligible(self, criteria, page, version, online_only)) {
                switch (try InfixPlan.choose(&rows, strategy, term, page.limit, page.limit - remaining.limit)) {
                    .window => |ids| {
                        try PageOrder.appendIds(self, ids, 0, &.{}, &rows, &json);
                        remaining.limit = 0;
                    },
                    .sparse => |hits| {
                        strategy = .candidates;
                        rows.postings = hits;
                    },
                }
            } else if (try self.hasManySubstringHits(strategy, term, dense_cutoff)) {
                strategy = .ordered_infix;
            }
        }
        if (remaining.limit > 0) _ = try rows.fetch(criteria, remaining, online_only, strategy, null, infix_only);
    }
    try json.endArray();
    try rows.rememberTotal(order, view);
}

// The vocabulary's doc column counts matching rows inside FTS5, without
// sending every ID through SQLite's virtual table cursor. Only a complete
// single token proves membership. Longer phrases still need positions.
fn tokenCount(self: Store, term: []const u8, short: bool) !i64 {
    try self.exec(if (short)
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.short_vocab USING fts5vocab(main, short_filename_search, row);"
    else
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.trigram_vocab USING fts5vocab(main, filename_search, row);");
    const query = try self.prepare(if (short)
        "SELECT doc FROM temp.short_vocab WHERE term = lower(?1);"
    else
        "SELECT doc FROM temp.trigram_vocab WHERE term = lower(?1);");
    defer query.close();
    try query.bindText(1, term);
    return if (try query.next()) query.columnInt(0).? else 0;
}

// Both filename indexes contain one document per entry, including
// directories and filenames shorter than a trigram. FTS5 needs just
// one row to expose its table-wide count, or none for an empty index.
fn filenameRows(self: Store) !i64 {
    const query = try self.prepare("SELECT jffi_filename_rows(filename_search) FROM filename_search LIMIT 1;");
    defer query.close();
    return if (try query.next()) query.columnInt(0).? else 0;
}

// Count in the same read snapshot as the root and folder checks. A count
// has no ranking or page window. Never reuse a bounded prefix probe here.
fn searchTotal(self: Store, criteria: Search, page: Page, version: i64, online_only: bool) !i64 {
    var check_online = online_only and criteria.root == null;
    if (check_online) {
        const offline = try self.prepare("SELECT 1 FROM roots WHERE online = 0 LIMIT 1;");
        defer offline.close();
        check_online = try offline.next();
    }
    const term = criteria.term;
    const name = filenameStrategy(term, version, false);
    const global = if (criteria.root == null) !check_online else version >= 13 and criteria.parent == null and try RankedSeek.covers(self, criteria, online_only);
    if (global and criteria.filters.extension != null and RankedSeek.eligible(criteria, page, version))
        return RankedSeek.count(self, criteria, null);
    if (global and criteria.filters.empty() and
        page.category == null and page.file_type == null)
    {
        const phrase = name == .trigram and version >= 13 and exactPosting(name, term);
        if (builtin.os.tag == .windows and version >= 13 and name == .all) return self.filenameRows();
        if (builtin.os.tag == .windows and version >= 13 and
            (name == .short or (phrase and (std.unicode.utf8CountCodepoints(term) catch 0) == 3)))
            return self.tokenCount(term, name == .short);
        if (name == .short or name == .all or phrase) {
            const count = try self.prepare(if (name == .all)
                "SELECT count(*) FROM entries;"
            else if (phrase)
                "SELECT count(*) FROM filename_search WHERE filename_search" ++ filename_match ++ ";"
            else
                "SELECT count(*) FROM short_filename_search WHERE short_filename_search" ++ filename_match ++ ";");
            defer count.close();
            if (name != .all) try count.bindText(1, term);
            if (!try count.next()) return error.Sqlite;
            return count.columnInt(0).?;
        }
    }

    const strategy: SearchStrategy = if (criteria.parent != null)
        criteria.localStrategy()
    else if (criteria.filters.extension != null and version >= 11)
        .extension_order
    else if (try self.preferCategory(criteria, page, name, version))
        .category
    else
        name;
    const query = try self.searchQuery(criteria, page, check_online, strategy, false, .count);
    defer query.close();
    if (!try query.next()) return error.Sqlite;
    return query.columnInt(0).?;
}

// A common filename fragment can still be much rarer than its category.
// Compare the filters on small samples spread across the index. The sample
// selects a plan only. Both plans check every candidate in this snapshot.
fn preferCategory(self: Store, criteria: Search, page: Page, name: SearchStrategy, version: i64) !bool {
    const global = builtin.os.tag == .windows and criteria.root == null;
    if (page.category == null and (!global or page.file_type == null)) return false;
    if (criteria.term.len == 0) return true;
    if (!global or version < 13) return page.category != null and name == .short and
        try self.hasManySubstringHits(.short, criteria.term, dense_cutoff);
    // Probe only a single posting list. Intersecting multiple trigrams
    // just to estimate the cost would repeat much of the search.
    if (name != .short and !(name == .trigram and (std.unicode.utf8CountCodepoints(criteria.term) catch return false) == 3)) return false;
    if (!try self.hasManySubstringHits(name, criteria.term, category_cutoff)) return false;

    const range = try self.prepare("SELECT (SELECT min(id) FROM entries), (SELECT max(id) FROM entries);");
    defer range.close();
    if (!try range.next()) return error.Sqlite;
    const first = range.columnInt(0) orelse return false;
    const groups = 128;
    const step = @divTrunc(range.columnInt(1).? -| first, groups);
    const probe = try self.prepare(
        "SELECT sum(jffi_contains(name, ?1)), sum((?2 IS NULL OR category = ?2) AND (?3 IS NULL OR file_type = ?3))" ++
            " FROM (SELECT name, category, file_type FROM entries WHERE id >= ?4 ORDER BY id LIMIT 16);",
    );
    defer probe.close();
    try probe.bindText(1, criteria.term);
    try probe.bindFilters(2, page);
    var names: i64 = 0;
    var categories: i64 = 0;
    var id = first + @divTrunc(step, 2);
    for (0..groups) |_| {
        try probe.bindInt(4, id);
        if (!try probe.next()) return error.Sqlite;
        names += probe.columnInt(0) orelse 0;
        categories += probe.columnInt(1) orelse 0;
        try self.check(sqlite.sqlite3_reset(probe.handle));
        id +|= step;
    }
    // A single trigram is cheap to read. For the larger short-token
    // lists, favor clustered type lookups even when counts are close.
    if (name == .trigram) return names >= categories;
    return 3 * names >= 2 * categories;
}

const SearchStrategy = enum {
    prefix,
    extension_prefix,
    extension_order,
    prefix_window,
    candidates,
    all,
    ordered_infix,
    trigram,
    short,
    literal,
    extension_trigram,
    extension_short,
    category,
    ordered,
};
const filename_match = " MATCH '\"' || replace(lower(?1), '\"', '\"\"') || '\"'";
const extension_match = " MATCH '\".' || replace(lower(?7), '\"', '\"\"') || '\"'";

fn categoryMatch(page: Page, comptime named: bool) []const u8 {
    const name_check = if (named) " AND jffi_contains(name, ?1)" else "";
    if (page.category != null)
        return if (page.file_type == null) "category = ?2" ++ name_check else "category = ?2 AND file_type = ?3" ++ name_check;

    // The index starts with category. Seek to each distinct category and
    // use both keys, including categories recorded by older classifiers.
    std.debug.assert(page.file_type != null);
    return "file_type = ?3 AND category IN (" ++
        "WITH RECURSIVE categories(k) AS (" ++
        "SELECT min(category) FROM entries INDEXED BY entries_category UNION ALL " ++
        "SELECT (SELECT min(category) FROM entries INDEXED BY entries_category WHERE category > k)" ++
        " FROM categories WHERE k IS NOT NULL) SELECT k FROM categories)" ++ name_check;
}

// Short tokens retain the original bytes. Case-sensitive trigrams keep
// positions, but SQLite maps U+FFFE, U+FFFF and malformed input to U+FFFD.
// Check the folded bytes again when the phrase could match any of those.
fn exactPosting(strategy: SearchStrategy, term: []const u8) bool {
    return strategy == .short or (strategy == .trigram and
        std.mem.indexOf(u8, term, "\xef\xbf\xbd") == null and
        std.mem.indexOf(u8, term, "\xef\xbf\xbe") == null and
        std.mem.indexOf(u8, term, "\xef\xbf\xbf") == null);
}

fn filenameStrategy(text: []const u8, version: i64, extension: bool) SearchStrategy {
    if (text.len == 0) return .all;
    if (std.mem.indexOfScalar(u8, text, 0) != null) return .literal;
    // Extension postings include the leading dot.
    const characters = (std.unicode.utf8CountCodepoints(text) catch return .literal) + @as(usize, @intFromBool(extension));
    if (version >= 7 and characters >= 3) return if (extension) .extension_trigram else .trigram;
    if (version >= 9) return if (extension) .extension_short else .short;
    return .literal;
}

const scoped_cutoff = 512;
const combined_cutoff = 4096;
const category_cutoff = 8 * 1024;
const dense_cutoff = 24 * 1024;
const prefix_probe_ratio = 4;
const SearchScope = enum {
    small,
    compact,
    medium,
    broad,

    fn prefixLimit(self: SearchScope, term: []const u8, page: Page) i64 {
        return switch (self) {
            .small, .compact => scoped_cutoff,
            .medium => if (term.len == 1) scoped_cutoff else 4096,
            // A deep page can exhaust the usual prefix probe before it
            // reaches the requested offset. Allow up to four candidates
            // per row in large scopes, keeping a hard cap on sparse probes.
            .broad => std.math.clamp((page.offset +| page.limit) *| prefix_probe_ratio, dense_cutoff, 4 * dense_cutoff),
        };
    }
};

// Only sample a bounded number of children. First scans usually allocate
// IDs in traversal order, so a wide spread is a useful hint for trying a
// larger probe. IDs never decide membership or exclude search results.
fn searchScope(self: Store, criteria: Search, version: i64) !SearchScope {
    if (criteria.parent) |parent| {
        if (version < 7) return .small;
        const probe = try self.prepare(search_folders ++
            " SELECT count(*), max(id) - min(id) FROM (" ++
            "SELECT id FROM folders CROSS JOIN entries INDEXED BY entries_parent" ++
            " ON parent_id = folder_id AND root_id = ?8 LIMIT ?1);");
        defer probe.close();
        try probe.bindInt(1, scoped_cutoff);
        try probe.bindInt(8, criteria.root.?);
        try probe.bindInt(9, parent);
        if (!try probe.next() or probe.columnInt(0).? < scoped_cutoff) return .small;
        const spread = probe.columnInt(1).?;
        if (spread < 32 * 1024) return .compact;
        return if (spread < 128 * 1024) .medium else .broad;
    }
    if (criteria.root) |root| {
        const probe = try self.prepare("SELECT 1 FROM entries INDEXED BY entries_identity WHERE root_id = ?1 LIMIT 1 OFFSET 4095;");
        defer probe.close();
        try probe.bindInt(1, root);
        if (!try probe.next()) return .small;
    }
    return .broad;
}

fn filteredStrategy(self: Store, criteria: Search, version: i64, page: Page, online_only: bool, rows: *SearchRows) !?SearchStrategy {
    const scope = rows.scope;
    const local = criteria.localStrategy();
    if (scope == .small) return local;
    // A rare extension is a good starting point even with a common filename
    // term. For dense extensions, keep the normal filename fast paths.
    const cutoff: i64 = if (criteria.parent != null) scoped_cutoff else dense_cutoff;
    if (criteria.filters.extension) |ext| {
        // A small root or subtree can be much smaller than the global
        // extension posting. Keep the scope-aware plans for those views.
        if (version >= 11 and criteria.parent == null) return .extension_order;
        const strategy = filenameStrategy(ext, version, true);
        if (strategy == .extension_trigram or strategy == .extension_short) {
            if (criteria.parent == null and page.sort == null and criteria.term.len != 0) {
                // Skip the prefix window if the entire extension posting
                // list is cheap to verify, including a missing extension.
                if (!try self.hasManySubstringHits(strategy, ext, scoped_cutoff)) return strategy;
                if (page.offset <= scoped_cutoff - page.limit and
                    try rows.filteredPrefix(criteria, page, online_only)) return .prefix_window;
                if (strategy == .extension_trigram and filenameStrategy(criteria.term, version, false) == .trigram and
                    try rows.shortlistExtension(criteria.term, ext)) return .candidates;
            }
            if (criteria.parent == null and criteria.term.len == 0 and page.sort != null) return strategy;
            if (!try self.hasManySubstringHits(strategy, ext, cutoff)) return strategy;
            if (criteria.term.len == 0 and criteria.parent == null) return .ordered;
            if (criteria.term.len == 0 and scope == .broad and page.sort == null and page.offset < scoped_cutoff and
                page.file_type == null and page.category == null and !criteria.filters.hasSize() and
                criteria.filters.modified_from == null and criteria.filters.modified_before == null) return null;
        }
    }
    if (version >= 13 and criteria.term.len != 0 and criteria.byType(page)) {
        const name = filenameStrategy(criteria.term, version, false);
        if (name == .short or name == .trigram) {
            if (try rows.filteredNames(criteria, page, version, online_only, null)) return .prefix_window;
            return if (try self.preferCategory(criteria, page, name, version)) .category else name;
        }
    }
    if (criteria.term.len == 0 and version >= 7 and scope == .broad) {
        if (builtin.os.tag == .windows and criteria.root == null and page.file_type != null) return .category;
        // A sparse category fits in one probe, even after scope filtering.
        // Dense categories can stream in name order until the page fills.
        const ordered = page.sort == null and page.file_type == null and criteria.filters.empty();
        if (page.category) |category| {
            if (criteria.parent == null and !ordered) return .category;
            const probe = try self.prepare("SELECT 1 FROM entries INDEXED BY entries_category WHERE category = ?1 LIMIT 1 OFFSET ?2;");
            defer probe.close();
            try probe.bindText(1, @tagName(category));
            try probe.bindInt(2, category_cutoff - 1);
            if (!try probe.next()) return .category;
        }
        if (ordered) {
            if (criteria.parent == null) return .ordered;
            if (page.offset < scoped_cutoff) return null;
        }
    }
    if (criteria.parent != null) {
        const strategy = filenameStrategy(criteria.term, version, false);
        if (strategy != .trigram and strategy != .short) return local;
        // A full prefix page already proves the term is common. Check the
        // covering name index before opening the more expensive FTS cursors.
        const common_prefix = strategy == .trigram and try self.manyPrefixes(criteria.term);
        if (!common_prefix) {
            if (strategy == .trigram and try rows.shortlist(criteria.term)) return .candidates;
            if (!try self.hasManySubstringHits(strategy, criteria.term, cutoff)) return strategy;
        }
        if (page.sort != null or page.offset >= scope.prefixLimit(criteria.term, page)) return local;
    }
    return null;
}

const prefix_match = "phlr_fold(name) >= lower(?1) AND phlr_fold(name) < ?6";

fn hasPrefixes(store: Store, term: []const u8, upper: []const u8, count: i64) !bool {
    const probe = try store.prepare("SELECT 1 FROM entries INDEXED BY entries_filename_order WHERE " ++ prefix_match ++ " LIMIT 1 OFFSET ?2;");
    defer probe.close();
    try probe.bindText(1, term);
    try probe.bindInt(2, count - 1);
    try probe.bindText(6, upper);
    return probe.next();
}

// Most extensions are small enough to scan in lexical order. If the
// extension spans thousands of files, a rare name can be cheaper to find
// via its characters. All filters still apply to the resulting candidates.
fn extensionInfix(self: Store, criteria: Search, rows: *SearchRows) !SearchStrategy {
    const extension = criteria.filters.extension.?;
    const count = try self.prepare("SELECT 1 FROM entries INDEXED BY entries_extension_order " ++
        "WHERE kind = 'file' AND extension = lower(?1) LIMIT 1 OFFSET 4095;");
    defer count.close();
    try count.bindText(1, extension);
    if (!try count.next()) return .extension_order;
    const name = filenameStrategy(criteria.term, latest_schema, false);
    if (name == .trigram) {
        if (try rows.shortlist(criteria.term)) return .candidates;
        if (filenameStrategy(extension, latest_schema, true) == .extension_trigram and
            try rows.shortlistExtension(criteria.term, extension)) return .candidates;
    } else if (name == .short and !try self.hasManySubstringHits(name, criteria.term, scoped_cutoff)) {
        return .short;
    }
    return .extension_order;
}

fn manyPrefixes(self: Store, term: []const u8) Error!bool {
    var upper_buffer: [256]u8 = undefined;
    const upper = prefixUpperBound(term, &upper_buffer) orelse return false;
    return hasPrefixes(self, term, upper, scoped_cutoff);
}

fn hasManySubstringHits(self: Store, strategy: SearchStrategy, term: []const u8, cutoff: i64) Error!bool {
    // Sorting sparse postings is cheaper than scanning the filename index.
    // For dense terms, stop counting and stream results in filename order.
    const short = "SELECT 1 FROM short_filename_search WHERE short_filename_search";
    const trigram = "SELECT 1 FROM filename_search WHERE filename_search";
    const limit = " LIMIT 1 OFFSET ?8;";
    const query = try self.prepare(switch (strategy) {
        .short => short ++ filename_match ++ limit,
        .trigram => trigram ++ filename_match ++ limit,
        .extension_short => short ++ extension_match ++ limit,
        .extension_trigram => trigram ++ extension_match ++ limit,
        else => unreachable,
    });
    defer query.close();
    try query.bindText(if (strategy == .extension_short or strategy == .extension_trigram) 7 else 1, term);
    try query.bindInt(8, cutoff - 1);
    return query.next();
}

fn prefixUpperBound(term: []const u8, buffer: []u8) ?[]const u8 {
    if (term.len == 0 or term.len > buffer.len) return null;
    const upper = buffer[0..term.len];
    for (term, upper) |byte, *output| {
        if (byte < 32) return null;
        output.* = std.ascii.toLower(byte);
    }
    // Binary UTF-8 order follows scalar order. Advance the final scalar
    // rather than incrementing a continuation byte into invalid UTF-8.
    var i = upper.len - 1;
    while (i != 0 and upper[i] & 0xc0 == 0x80) i -= 1;
    if ((std.unicode.utf8ByteSequenceLength(upper[i]) catch return null) != upper.len - i) return null;
    const last = std.unicode.utf8Decode(upper[i..]) catch return null;
    if (last == 0x10ffff) return null;
    const next: u21 = if (last == 0xd7ff) 0xe000 else last + 1;
    const n = std.unicode.utf8CodepointSequenceLength(next) catch return null;
    if (i + n > buffer.len) return null;
    _ = std.unicode.utf8Encode(next, buffer[i..]) catch return null;
    return buffer[0 .. i + n];
}

// Keep only directory IDs in the recursive queue. CROSS JOIN keeps the
// subtree on the outside of both lookups, even for very common search terms.
// Apply all result filters after recursion so nonmatching folders still lead
// to their children.
const search_folders =
    \\WITH RECURSIVE folders(folder_id) AS (
    \\    VALUES (?9)
    \\    UNION ALL
    \\    SELECT child.id FROM folders CROSS JOIN entries AS child INDEXED BY entries_parent
    \\    WHERE child.parent_id = folder_id AND child.root_id = ?8 AND child.kind = 'directory'
    \\)
;

// All strategies share the same filters, ordering and pagination. Bind ?1 for
// the term, ?2–5 for the page, ?6 for a prefix bound, ?7 for extension,
// ?8–9 for scope, ?10–13 for size and modification time, ?14 for candidate IDs
// or the suffix start, ?15 for the last ID in an ordered filter-only search,
// and ?16 for the bounded search sorter.
fn searchQuery(self: Store, criteria: Search, page: Page, online_only: bool, strategy: SearchStrategy, infix_only: bool, result: enum { fields, ids, sorted, after, count, reverse, keys }) !Statement {
    const subtree = criteria.parent != null;
    const source = switch (strategy) {
        .extension_prefix, .extension_order => "entries INDEXED BY entries_extension_order WHERE ",
        .candidates => "carray(?14) CROSS JOIN entries ON entries.id = value WHERE ",
        .prefix, .prefix_window, .ordered_infix, .ordered => "entries INDEXED BY entries_filename_order WHERE ",
        .category => "entries INDEXED BY entries_category WHERE ",
        .trigram, .extension_trigram => "filename_search CROSS JOIN entries ON entries.id = filename_search.rowid WHERE filename_search",
        .short, .extension_short => "short_filename_search CROSS JOIN entries ON entries.id = short_filename_search.rowid WHERE short_filename_search",
        // The identity index also contains the name, so a failed substring
        // test need not fetch the rest of the entry from the table.
        .all, .literal => if (subtree)
            (if (strategy == .literal)
                "folders CROSS JOIN entries INDEXED BY entries_identity ON coalesce(parent_id, 0) = folder_id WHERE "
            else
                "folders CROSS JOIN entries INDEXED BY entries_parent ON parent_id = folder_id WHERE ")
        else if (criteria.root != null) "entries INDEXED BY entries_identity WHERE " else "entries NOT INDEXED WHERE ",
    };
    const position = "instr(phlr_fold(name), lower(?1))";
    // Counts and explicit sorts do not need a match position. When the
    // FTS phrase proves membership, check only the remaining filters.
    const exact = builtin.os.tag == .windows and (page.sort != null or result == .count) and !infix_only and
        exactPosting(strategy, criteria.term) and try self.schemaVersion() >= 13;
    const matches = switch (strategy) {
        .candidates => if (infix_only) position ++ " > 1" else position ++ " > 0",
        .prefix, .prefix_window, .extension_prefix => prefix_match,
        .ordered_infix => position ++ " > 1",
        .all => "?1 = ''",
        // SQLite uses the scalar lower bound to seek the expression index.
        // The tuple alone scans it from the start. Keep the ID tie-breaker
        // for equal names in separate folders or with different spelling.
        .ordered, .extension_order => if (criteria.term.len != 0)
            (if (infix_only) position ++ " > 1" else position ++ " > 0")
        else if (result == .after)
            "?1 = '' AND phlr_fold(name) >= (SELECT phlr_fold(name) FROM entries WHERE id = ?15)" ++
                " AND (phlr_fold(name), id) > (SELECT phlr_fold(name), id FROM entries WHERE id = ?15)"
        else
            "?1 = ''",
        .category => if (criteria.term.len != 0) categoryMatch(page, true) else categoryMatch(page, false),
        .literal => if (infix_only)
            position ++ " > 1"
        else if (subtree and std.unicode.utf8ValidateSlice(criteria.term))
            "jffi_contains(name, ?1)"
        else
            position ++ " > 0",
        .trigram, .short => if (infix_only)
            filename_match ++ " AND " ++ position ++ " > 1"
        else if (exact)
            filename_match
        else
            filename_match ++ " AND " ++ position ++ " > 0",
        .extension_trigram, .extension_short => if (criteria.term.len == 0)
            extension_match
        else
            extension_match ++ " AND " ++ position ++ " > 0",
    };
    const location = if (criteria.root != null)
        " AND root_id = ?8"
    else if (online_only and (!exact or !try RankedSeek.covers(self, criteria, online_only)))
        " AND root_id IN (SELECT id FROM roots WHERE online = 1)"
    else
        "";
    // Keep ranked searches and other columns' ties in filename-index order.
    // jffi_name already compares exact spelling, so only identical names need an ID tie.
    const lexical = "phlr_fold(name), id";
    const backwards = "phlr_fold(name) DESC, id DESC";
    const rank = "CASE WHEN phlr_fold(name) = lower(?1) THEN 0 WHEN " ++ position ++ " = 1 THEN 1 ELSE 2 END";
    const by_name = if (page.sort) |sort| sort.column == .name else false;
    const reverse = result == .reverse;
    const ranked = strategy != .prefix and strategy != .prefix_window and strategy != .extension_prefix and !infix_only and criteria.term.len != 0;
    var order: [224]u8 = undefined;
    const ordering = if (page.sort) |sort|
        try std.fmt.bufPrint(&order, "{s} {s} NULLS {s}, {s}", .{
            sort.expression(false),
            if ((sort.direction == .desc) != reverse) "DESC" else "ASC",
            if (reverse) "FIRST" else "LAST",
            if (reverse) (if (by_name) "id DESC" else backwards) else if (by_name) "id" else lexical,
        })
    else if (reverse)
        (if (ranked) rank ++ " DESC, " ++ backwards else backwards)
    else if (ranked) rank ++ ", " ++ lexical else lexical;
    const fields = "{s} SELECT id, root_id, parent_id, name, kind, size, modified_ms, extension, file_type, category";
    const filters = " AND (?2 IS NULL OR (kind = 'file' AND category = ?2)) AND (?3 IS NULL OR file_type = ?3){f}{s}";
    const from = " FROM {s}{s}" ++ filters;
    // Test the folded suffix on the covering index before looking up file
    // metadata. Count skipped names against the budget by returning NULL.
    const window = "SELECT CASE WHEN substr(CAST(phlr_fold(name) AS BLOB), ?14) = " ++
        "CAST('.' || lower(?7) AS BLOB)" ++ filters ++ " THEN id END FROM {s}{s} ORDER BY " ++ lexical ++ " LIMIT ?4;";
    const limit = " LIMIT ?4 OFFSET ?5";
    const ordered_ids = "{s} SELECT id" ++ from ++ " ORDER BY {s}";
    const names = comptime fields ++ namePage(from, " ORDER BY {s}", limit);
    const query = fields ++ from ++ " ORDER BY {s}" ++ limit ++ ";";
    const args = .{
        if (subtree) search_folders else "",
        source,
        matches,
        criteria.filters,
        location,
        ordering,
    };
    var sql: [2048]u8 = undefined;
    const statement = try self.prepare(if (strategy == .prefix_window)
        try std.mem.printSentinel(&sql, window, .{ criteria.filters, location, source, matches }, 0)
    else if (result == .count)
        try std.mem.printSentinel(&sql, "{s} SELECT count(*)" ++ from, .{ if (subtree) search_folders else "", source, matches, criteria.filters, location }, 0)
    else if (result == .keys)
        try std.mem.printSentinel(&sql, "{s} SELECT {s}" ++ from, .{
            if (subtree) search_folders else "",
            page.sort.?.topExpression(),
            source,
            matches,
            criteria.filters,
            location,
        }, 0)
    else if (result == .sorted)
        try std.mem.printSentinel(&sql, ordered_ids ++ ";", args, 0)
    else if (result != .fields)
        try std.mem.printSentinel(&sql, ordered_ids ++ limit ++ ";", args, 0)
    else if (by_name or exact)
        try std.mem.printSentinel(&sql, names, args ++ .{ordering}, 0)
    else
        try std.mem.printSentinel(&sql, query, args, 0));
    errdefer statement.close();
    try statement.bindText(1, criteria.term);
    if (result == .count or result == .sorted or result == .keys) try statement.bindFilters(2, page) else try statement.bindPage(2, page);
    try criteria.filters.bind(statement);
    if (criteria.root) |root| try statement.bindInt(8, root);
    if (criteria.parent) |parent| try statement.bindInt(9, parent);
    return statement;
}

// A ranked filename search consists of exact names, other prefixes and
// infixes. Seek independently in each group and retain the two endpoints
// of the previous result. A sparse set can instead keep just its ordered IDs.
const RankedSeek = struct {
    const Point = struct { rank: i64, id: i64 };

    all_roots: ?bool = null,
    prefixes: ?i64 = null,
    exact: ?i64 = null,
    preferred: ?*Preferred = null,
    sparse: ?bool = null,
    ordered: ?[]i64 = null,
    sorted: bool = false,
    first: ?Point = null,
    last: ?Point = null,

    // Recent files, frequent folders and their immediate children move
    // ahead only within their match tier. Enumerate a bounded set once per
    // preference snapshot. Large sets retain the general ranking query.
    const Preferred = struct {
        const limit = 4096;
        recent: [64]i64 = undefined,
        frequent: [64]i64 = undefined,
        recent_len: usize = 0,
        frequent_len: usize = 0,
        ids: [limit]i64 = undefined,
        counts: [3]usize = .{ 0, 0, 0 },
        tried: bool = false,
        ready: bool = false,

        fn matches(self: *const Preferred, criteria: Search) bool {
            return std.mem.eql(i64, self.recent[0..self.recent_len], criteria.recent) and
                std.mem.eql(i64, self.frequent[0..self.frequent_len], criteria.frequent);
        }

        fn tier(self: *const Preferred, index: usize) []const i64 {
            var start: usize = 0;
            for (self.counts[0..index]) |n| start += n;
            return self.ids[start..][0..self.counts[index]];
        }

        fn reset(self: *Preferred, criteria: Search) void {
            self.tried = false;
            self.ready = false;
            self.recent_len = criteria.recent.len;
            self.frequent_len = criteria.frequent.len;
            @memcpy(self.recent[0..self.recent_len], criteria.recent);
            @memcpy(self.frequent[0..self.frequent_len], criteria.frequent);
            self.counts = .{ 0, 0, 0 };
        }

        fn load(self: *Preferred, store: Store, criteria: Search) !void {
            self.tried = true;
            if (criteria.frequent.len != 0) {
                const probe = try store.prepare("SELECT 1 FROM carray(?1) CROSS JOIN entries INDEXED BY entries_parent ON parent_id=value LIMIT 1 OFFSET ?2;");
                defer probe.close();
                try probe.bindIds(1, criteria.frequent);
                try probe.bindInt(2, limit);
                if (try probe.next()) return;
            }
            const candidates = "SELECT value FROM carray(?16) UNION SELECT value FROM carray(?17)" ++
                " UNION SELECT id FROM carray(?17) CROSS JOIN entries INDEXED BY entries_parent ON parent_id=value";
            const position = "instr(phlr_fold(name), lower(?1))";
            const tier_sql = "CASE WHEN phlr_fold(name) = lower(?1) THEN 0 WHEN " ++ position ++ " = 1 THEN 1 ELSE 2 END";
            var sql: [1024]u8 = undefined;
            const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT id, " ++ tier_sql ++ " AS tier FROM (" ++ candidates ++
                ") CROSS JOIN entries ON id=value WHERE " ++ position ++ " > 0{f} ORDER BY tier, " ++ Relevance.boost ++ "phlr_fold(name), id;", .{criteria.filters}, 0));
            defer query.close();
            var relevance: Relevance = .{ .criteria = criteria };
            defer relevance.close();
            try relevance.bind(query);
            try query.bindText(1, criteria.term);
            try criteria.filters.bind(query);
            try query.bindIds(16, criteria.recent);
            try query.bindIds(17, criteria.frequent);
            var n: usize = 0;
            while (try query.next()) : (n += 1) {
                if (n == limit) return;
                self.ids[n] = query.columnInt(0).?;
                self.counts[@intCast(query.columnInt(1).?)] += 1;
            }
            self.ready = true;
        }
    };

    fn eligible(criteria: Search, page: Page, version: i64) bool {
        const f = criteria.filters;
        return version >= 13 and criteria.parent == null and page.sort == null and
            !f.hasSize() and f.modified_from == null and f.modified_before == null and
            page.category == null and page.file_type == null and
            std.mem.indexOfScalar(u8, criteria.term, 0) == null;
    }

    fn reusable(self: *const RankedSeek, criteria: Search) bool {
        if (!self.sorted) return false;
        if (self.preferred) |preferred| return preferred.matches(criteria);
        return criteria.recent.len == 0 and criteria.frequent.len == 0;
    }

    fn covers(store: Store, criteria: Search, online_only: bool) !bool {
        // The filename index contains no root or online flags. Only omit
        // those predicates after proving that every root is eligible.
        if (criteria.root == null and !online_only) return true;
        const excluded = try store.prepare(if (criteria.root != null)
            "SELECT 1 FROM roots WHERE id != ?1 LIMIT 1;"
        else
            "SELECT 1 FROM roots WHERE online = 0 LIMIT 1;");
        defer excluded.close();
        if (criteria.root) |root| try excluded.bindInt(1, root);
        return !try excluded.next();
    }

    fn source(criteria: Search) []const u8 {
        return if (criteria.filters.extension != null)
            " FROM entries INDEXED BY entries_extension_order WHERE "
        else
            " FROM entries INDEXED BY entries_filename_order WHERE ";
    }

    fn outsidePrefix(store: Store, criteria: Search, page: Page) !bool {
        if (criteria.term.len == 0 or criteria.filters.extension != null) return false;
        var buffer: [256]u8 = undefined;
        const upper = prefixUpperBound(criteria.term, &buffer) orelse return false;
        return !try hasPrefixes(store, criteria.term, upper, page.offset + page.limit);
    }

    // The covering index already puts exact names before longer prefixes.
    // Only split those groups if history actually promotes a prefix hit.
    fn prefixWindow(store: Store, criteria: Search, view: PageView, online_only: bool, rows: *SearchRows, cache: *PageOrder) !bool {
        var buffer: [256]u8 = undefined;
        const upper = prefixUpperBound(criteria.term, &buffer) orelse return false;
        const page = view.page;
        if (!try hasPrefixes(store, criteria.term, upper, page.offset + page.limit) or
            !try covers(store, criteria, online_only)) return false;
        var preferred: Preferred = .{};
        if (criteria.prioritize(page)) {
            try preferred.load(store, criteria);
            if (!preferred.ready) return false;
        }
        const first: usize = @intCast(page.offset);
        const end = first + @as(usize, @intCast(page.limit));
        const cap = if (first == 0) end else PageOrder.aheadLimit(end, page, rows.ids.len);
        const split = preferred.counts[0] != 0 or preferred.counts[1] != 0;
        var len: usize = 0;
        for (0..2) |tier| {
            if (tier == 0 and !split) continue;
            const promoted = preferred.tier(tier);
            const n = @min(promoted.len, cap - len);
            @memcpy(rows.ids[len..][0..n], promoted[0..n]);
            len += n;
            if (len == cap) break;
            const select = "SELECT id FROM entries INDEXED BY entries_filename_order WHERE ";
            const order = " ORDER BY phlr_fold(name), id;";
            const query = try store.prepare(if (!split)
                select ++ prefix_match ++ order
            else if (tier == 0)
                select ++ "phlr_fold(name) = lower(?1)" ++ order
            else
                select ++ "phlr_fold(name) > lower(?1) AND phlr_fold(name) < ?6" ++ order);
            defer query.close();
            try query.bindText(1, criteria.term);
            if (tier != 0) try query.bindText(6, upper);
            while (len < cap and try query.next()) {
                const id = sqlite.sqlite3_column_int64(query.handle, 0);
                if (std.mem.indexOfScalar(i64, promoted, id) != null) continue;
                rows.ids[len] = id;
                len += 1;
            }
            if (len == cap) break;
        }
        return rows.takeWindow(cache, view, 0, len, null);
    }

    fn count(store: Store, criteria: Search, upper: ?[]const u8) !i64 {
        var sql: [512]u8 = undefined;
        const test_name = if (upper != null) prefix_match else if (criteria.term.len == 0) "1" else "instr(phlr_fold(name), lower(?1)) > 0";
        const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT count(*){s}{s}{f};", .{
            source(criteria), test_name, criteria.filters,
        }, 0));
        defer query.close();
        if (criteria.term.len != 0) try query.bindText(1, criteria.term);
        if (upper) |end| try query.bindText(6, end);
        try criteria.filters.bind(query);
        if (!try query.next()) return error.Sqlite;
        return query.columnInt(0).?;
    }

    const Hit = struct {
        id: i64,
        key: []const u8,
        priority: c_int,

        fn less(_: void, a: *const Hit, b: *const Hit) bool {
            if (a.priority != b.priority) return a.priority < b.priority;
            if (std.mem.order(u8, a.key, b.key).differ()) |o| return o == .lt;
            return a.id < b.id;
        }
    };

    // A literal posting already proves membership. Fold each filename once
    // for both its tier and its tie order, then retain only the ordered IDs.
    fn orderHits(self: *const RankedSeek, store: Store, relevance: *const Relevance, postings: []const u8, ids: []i64) !bool {
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        const temp = arena.allocator();
        const hits = temp.alloc(Hit, ids.len) catch return false;
        const order = temp.alloc(*const Hit, ids.len) catch return false;
        const term = std.ascii.allocLowerString(temp, relevance.criteria.term) catch return false;
        var sql: [512]u8 = undefined;
        const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT id, name, parent_id FROM {s}" ++ filename_match ++ ";", .{postings}, 0));
        defer query.close();
        try query.bindText(1, term);
        var budget: usize = 8 * 1024 * 1024;
        for (hits, order) |*hit, *slot| {
            if (!try query.next()) return false;
            const raw = query.requiredBytes(1);
            var scratch: [512]u8 = undefined;
            const folded = sqlite.jffi_fold_buffer(raw.ptr, raw.len, &scratch, scratch.len) orelse return error.OutOfMemory;
            defer if (folded != &scratch[0]) std.c.free(folded);
            const name = std.mem.span(folded);
            if (name.len > budget) return false;
            budget -= name.len;
            const id = sqlite.sqlite3_column_int64(query.handle, 0);
            const tier: c_int = if (self.prefixes.? == 0 or !std.mem.startsWith(u8, name, term)) 2 else if (term.len == name.len) 0 else 1;
            hit.* = .{
                .id = id,
                .key = temp.dupe(u8, name) catch return false,
                .priority = 256 * tier + relevance.boostFor(id, sqlite.sqlite3_column_int64(query.handle, 2)),
            };
            slot.* = hit;
        }
        if (try query.next()) return false;
        std.mem.sortUnstable(*const Hit, order, {}, Hit.less);
        for (ids, order) |*id, hit| id.* = hit.id;
        return true;
    }

    // A filename-index scan for a rare infix can visit millions of unrelated
    // names. Check density once, then order just the matching FTS postings.
    // Cap the retained result at 512 KiB. No paths or rows live in this cache.
    fn sparseOrder(self: *RankedSeek, store: Store, criteria: Search, total: i64, allocator: std.mem.Allocator) !bool {
        if (self.sorted) return true;
        if (total > 65536 or criteria.filters.extension != null or criteria.term.len == 0) return false;
        if (self.sparse == null) {
            if (builtin.os.tag == .windows) {
                self.sparse = try store.filenameRows() > total * 16;
            } else {
                const probe = try store.prepare("SELECT 1 FROM entries INDEXED BY entries_parent LIMIT 1 OFFSET ?1;");
                defer probe.close();
                try probe.bindInt(1, total * 16);
                self.sparse = try probe.next();
            }
        }
        if (!self.sparse.?) return false;
        const strategy = filenameStrategy(criteria.term, latest_schema, false);
        const postings = switch (strategy) {
            .short => "short_filename_search CROSS JOIN entries ON id = short_filename_search.rowid WHERE short_filename_search",
            .trigram => "filename_search CROSS JOIN entries ON id = filename_search.rowid WHERE filename_search",
            else => return false,
        };
        if (self.ordered == null) self.ordered = allocator.alloc(i64, @intCast(total)) catch return false;
        const ids = self.ordered.?;
        var relevance: Relevance = .{ .criteria = criteria };
        defer relevance.close();
        const boost = criteria.recent.len > 0 or criteria.frequent.len > 0;
        // The global FTS query already proves membership for literal
        // tokens. Without prefixes every match belongs to the infix tier.
        const exact = builtin.os.tag == .windows and exactPosting(strategy, criteria.term);
        if (exact and try self.orderHits(store, &relevance, postings, ids)) {
            self.sorted = true;
            return true;
        }
        const rank = !exact or self.prefixes.? != 0;
        const matcher: ?*sqlite.jffi_query = if (rank) sqlite.jffi_query_new(criteria.term.ptr, criteria.term.len, 0) orelse return error.OutOfMemory else null;
        defer if (matcher) |m| sqlite.jffi_query_free(m);
        var sql: [768]u8 = undefined;
        const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT id FROM {s}" ++ filename_match ++
            "{s} ORDER BY {s}{s}phlr_fold(name), id;", .{
            postings,
            if (exact) "" else " AND jffi_rank(?15, name) >= 0",
            if (rank) "jffi_rank(?15, name), " else "",
            if (boost) Relevance.boost else "",
        }, 0));
        defer query.close();
        try query.bindText(1, criteria.term);
        if (matcher) |m| try store.check(sqlite.jffi_bind_query(query.handle, 15, m));
        if (boost) try relevance.bind(query);
        for (ids) |*id| {
            if (!try query.next()) return false;
            id.* = query.columnInt(0).?;
        }
        if (try query.next()) return false;
        self.sorted = true;
        return true;
    }

    fn read(self: *RankedSeek, store: Store, criteria: Search, page: Page, total: i64, online_only: bool, rows: *SearchRows, allocator: std.mem.Allocator) !bool {
        if (page.offset >= total) return true;
        if (self.all_roots == null) self.all_roots = try covers(store, criteria, online_only);
        if (!self.all_roots.?) return false;
        var buffer: [256]u8 = undefined;
        const upper = if (criteria.term.len == 0) null else prefixUpperBound(criteria.term, &buffer) orelse return false;
        if (self.prefixes == null) self.prefixes = if (upper == null) 0 else try count(store, criteria, upper);
        const split = self.prefixes.?;
        if (split > total) return false;
        const start = page.offset;
        const end = start + @min(page.limit, total - start);
        const ids = rows.ids[0..@intCast(end - start)];
        if (criteria.prioritize(page) and self.preferred == null) {
            const preferred = allocator.create(Preferred) catch return false;
            preferred.* = .{};
            self.preferred = preferred;
        }
        if (self.preferred) |preferred| {
            if (!preferred.matches(criteria)) {
                self.first = null;
                self.last = null;
                self.sorted = false;
                preferred.reset(criteria);
            }
        }
        // Even the last page of a rare term may require walking most of
        // the name index backwards. A small posting list bounds the work.
        const small = builtin.os.tag == .windows and total <= 2048;
        if ((self.sorted or (end > split and (small or total - end > 512))) and try self.sparseOrder(store, criteria, total, allocator)) {
            @memcpy(ids, self.ordered.?[@intCast(start)..@intCast(end)]);
            rows.id_count = ids.len;
            return true;
        }
        if (self.preferred) |preferred| {
            if (!preferred.tried) try preferred.load(store, criteria);
            if (!preferred.ready) return false;
            if (self.exact == null) {
                var sql: [512]u8 = undefined;
                const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT count(*){s}phlr_fold(name) = lower(?1){f};", .{ source(criteria), criteria.filters }, 0));
                defer query.close();
                try query.bindText(1, criteria.term);
                try criteria.filters.bind(query);
                if (!try query.next()) return error.Sqlite;
                self.exact = query.columnInt(0).?;
            }
        }
        // Promoted hits occupy the first positions of their tier. Exclude
        // them from the lexical seek so they cannot appear a second time.
        const boundaries = [_]i64{ 0, self.exact orelse 0, split, total };
        for (0..3) |tier| {
            const low = boundaries[tier];
            const high = boundaries[tier + 1];
            const from = @max(start, low);
            const to = @min(end, high);
            if (from >= to) continue;
            const promoted = if (self.preferred) |preferred| preferred.tier(tier) else &.{};
            const normal = low + @as(i64, @intCast(promoted.len));
            if (normal > high) return false;
            const middle = std.math.clamp(normal, from, to);
            if (from < middle) {
                @memcpy(ids[@intCast(from - start)..@intCast(middle - start)], promoted[@intCast(from - low)..@intCast(middle - low)]);
            }
            if (middle < to and !try self.segment(store, criteria, if (tier == 1) upper else null, normal, high, middle, ids[@intCast(middle - start)..@intCast(to - start)], tier, promoted)) return false;
        }
        self.first = .{ .rank = start, .id = ids[0] };
        self.last = .{ .rank = end - 1, .id = ids[ids.len - 1] };
        rows.id_count = ids.len;
        return true;
    }

    fn segment(self: *const RankedSeek, store: Store, criteria: Search, upper: ?[]const u8, low: i64, high: i64, start: i64, ids: []i64, tier: usize, promoted: []const i64) !bool {
        const end = start + @as(i64, @intCast(ids.len));
        var backwards = high - end < start - low;
        var skip = @min(start - low, high - end);
        var anchor: ?i64 = null;
        for ([_]?Point{ self.first, self.last }) |point| {
            const p = point orelse continue;
            if (p.rank < low or p.rank >= high) continue;
            const reverse = p.rank >= end - 1;
            const distance = if (reverse) p.rank - (end - 1) else start - p.rank;
            if (distance < 0 or distance >= skip) continue;
            backwards = reverse;
            skip = distance;
            anchor = p.id;
        }
        // Keep the scalar bound as well as the tuple. SQLite can seek the
        // expression index on it, then use the ID to break equal-name ties.
        const token = "(SELECT phlr_fold(name) FROM entries WHERE id = ?8)";
        const after = " AND phlr_fold(name) >= " ++ token ++ " AND (phlr_fold(name), id) >= (" ++ token ++ ", ?8)";
        const before = " AND phlr_fold(name) <= " ++ token ++ " AND (phlr_fold(name), id) <= (" ++ token ++ ", ?8)";
        const name = switch (tier) {
            0 => "phlr_fold(name) = lower(?1)",
            1 => if ((self.exact orelse 0) == 0) prefix_match else "phlr_fold(name) > lower(?1) AND phlr_fold(name) < ?6",
            else => if (criteria.term.len != 0) "instr(phlr_fold(name), lower(?1)) > 1" else "1",
        };
        var sql: [1024]u8 = undefined;
        const query = try store.prepare(try std.mem.printSentinel(&sql, "SELECT id{s}{s}{f}{s}{s} ORDER BY {s} LIMIT ?4 OFFSET ?5;", .{
            source(criteria),
            name,
            criteria.filters,
            if (promoted.len > 0) " AND id NOT IN carray(?9)" else "",
            if (anchor == null) "" else if (backwards) before else after,
            if (backwards) "phlr_fold(name) DESC, id DESC" else "phlr_fold(name), id",
        }, 0));
        defer query.close();
        if (criteria.term.len != 0) try query.bindText(1, criteria.term);
        try query.bindInt(4, @intCast(ids.len));
        try query.bindInt(5, skip);
        if (upper) |value| try query.bindText(6, value);
        try criteria.filters.bind(query);
        if (anchor) |id| try query.bindInt(8, id);
        if (promoted.len > 0) try query.bindIds(9, promoted);
        for (0..ids.len) |i| {
            if (!try query.next()) return false;
            ids[if (backwards) ids.len - 1 - i else i] = query.columnInt(0).?;
        }
        return true;
    }
};

// After the prefixes, the page needs the earliest infixes in filename order.
// The FTS density probe already visits the sparse candidates. Keep their IDs
// for verification instead of running the same posting query twice.
const InfixPlan = union(enum) {
    sparse: []const i64,
    window: []const i64,

    fn eligible(store: Store, criteria: Search, page: Page, version: i64, online_only: bool) !bool {
        return builtin.os.tag == .windows and page.offset == 0 and !criteria.hide_noise and
            criteria.filters.empty() and RankedSeek.eligible(criteria, page, version) and
            try RankedSeek.covers(store, criteria, online_only);
    }

    // Early scrolling can outrun the background count. A bounded scan of
    // the filename index can already supply several pages of a dense term.
    // Only use it after checking that every root is eligible and the page
    // lies beyond every prefix. A partial probe says nothing about totals.
    fn leading(store: Store, criteria: Search, view: PageView, rows: *SearchRows, cache: *PageOrder) !bool {
        var buffer: [256]u8 = undefined;
        const upper = prefixUpperBound(criteria.term, &buffer) orelse return false;
        const split = try RankedSeek.count(store, criteria, upper);
        const page = view.page;
        if (page.offset < split) return false;
        const first: usize = @intCast(page.offset - split);
        const end = first + @as(usize, @intCast(page.limit));
        var preferred: RankedSeek.Preferred = .{};
        if (criteria.prioritize(page)) {
            try preferred.load(store, criteria);
            if (!preferred.ready) return false;
        }
        const promoted = preferred.tier(2);
        const capacity = PageOrder.aheadLimit(end, page, rows.ids.len);
        const n = @min(promoted.len, capacity);
        @memcpy(rows.ids[0..n], promoted[0..n]);
        const length = n + try readAhead(store, criteria.term, rows.ids[n..capacity], promoted, null);
        const stream: ?PageOrder.Stream = if (length > n) .{ .infix = n } else null;
        return rows.takeWindow(cache, view, split, length, stream);
    }

    // Continue only from an unpromoted hit. The first promoted IDs in
    // the cache must be excluded from every subsequent lexical window.
    fn extend(store: Store, cache: *PageOrder, view: PageView, offset: usize, end: usize, promoted: usize) !bool {
        const previous = cache.ids.items.len;
        if (offset > previous) return false;
        const cap = PageOrder.aheadLimit(end, view.page, PageOrder.max_rows);
        cache.ids.ensureTotalCapacityPrecise(PageOrder.allocator, std.math.ceilPowerOfTwoAssert(usize, cap)) catch return false;
        const added = try readAhead(
            store,
            view.term.?,
            cache.ids.allocatedSlice()[previous..cap],
            cache.ids.items[0..promoted],
            cache.ids.items[previous - 1],
        );
        if (previous + added < end) return false;
        cache.ids.items.len = previous + added;
        return true;
    }

    fn readAhead(store: Store, term: []const u8, ids: []i64, exclude: []const i64, after: ?i64) !usize {
        if (ids.len == 0) return 0;
        var buffer: [256]u8 = undefined;
        var window = Window{ .ids = ids, .term = std.ascii.lowerString(&buffer, term), .exclude = exclude };
        const names = try window.open(store, after);
        defer names.close();
        _ = try window.read(names, if (after == null) 8192 else 32768);
        return window.found;
    }

    fn choose(rows: *SearchRows, strategy: SearchStrategy, term: []const u8, limit: i64, prefixes: i64) !InfixPlan {
        const store = rows.parents.store;
        const query = try store.prepare(switch (strategy) {
            .short => "SELECT rowid FROM short_filename_search WHERE short_filename_search" ++ filename_match ++ " LIMIT ?2;",
            .trigram => "SELECT rowid FROM filename_search WHERE filename_search" ++ filename_match ++ " LIMIT ?2;",
            else => unreachable,
        });
        defer query.close();
        try query.bindText(1, term);
        // Longer phrases require intersecting more trigram lists. Switch
        // back to the ordered scan sooner as that probe gets more expensive.
        const characters = std.unicode.utf8CountCodepoints(term) catch unreachable;
        const max_postings: usize = if (characters >= 8) dense_cutoff else 32 * 1024;
        try query.bindInt(2, @intCast(max_postings));
        const temp = rows.candidates.allocator();
        // For a large page a small set of hits is cheaper to read once
        // than to split between two scans.
        const sample: usize = if (limit > scoped_cutoff) combined_cutoff else 2048;
        if (try rows.collect(query, sample)) {
            const hits = try temp.dupe(i64, rows.ids[0..rows.id_count]);
            rows.id_count = 0;
            if (exactPosting(strategy, term)) rows.posting_total = @intCast(hits.len);
            return .{ .sparse = hits };
        }

        // Keep a cursor on the covering index. If the posting list keeps
        // growing, resume the same name scan without revisiting any ties.
        var window = Window{
            .ids = try temp.alloc(i64, @intCast(limit - prefixes)),
            .term = try std.ascii.allocLowerString(temp, term),
        };
        const names = try window.open(store, null);
        defer names.close();
        if (try window.read(names, 8192)) |ids| return .{ .window = ids };

        // At most 256 KiB per request. A partial set of postings is never
        // ranked: resume the ordered scan instead when the probe overflows.
        const hits = try temp.alloc(i64, max_postings);
        @memcpy(hits[0..sample], rows.ids[0..sample]);
        var seen: usize = sample;
        for ([_]usize{ dense_cutoff / 4, dense_cutoff / 2, max_postings }) |target| {
            while (seen < target) : (seen += 1) {
                if (!try query.next()) {
                    if (seen >= limit and exactPosting(strategy, term)) {
                        rows.posting_total = @intCast(seen);
                        return .{ .window = try window.firstIds(store, hits[0..seen], limit) };
                    }
                    return .{ .sparse = hits[0..seen] };
                }
                hits[seen] = sqlite.sqlite3_column_int64(query.handle, 0);
            }
            // A longer ordered scan is only likely to pay off if the
            // preceding window supplied a substantial part of this page.
            if (target == dense_cutoff / 2 and window.found * 4 < window.ids.len) continue;
            const budget: ?usize = if (target == max_postings) null else target * 4;
            if (try window.read(names, budget)) |ids| return .{ .window = ids };
        }
        unreachable;
    }

    const Window = struct {
        term: []const u8,
        ids: []i64,
        exclude: []const i64 = &.{},
        found: usize = 0,
        remaining: usize = 0,

        const tag = "jffi.infix_window";

        fn open(self: *Window, store: Store, after: ?i64) !Statement {
            const source = "SELECT phlr_fold(name), id FROM entries INDEXED BY entries_filename_order WHERE ";
            const anchor = "phlr_fold(name) >= (SELECT phlr_fold(name) FROM entries WHERE id = ?2)" ++
                " AND (phlr_fold(name), id) > (SELECT phlr_fold(name), id FROM entries WHERE id = ?2) AND ";
            const scan = "jffi_infix_probe(?1, phlr_fold(name)) ORDER BY phlr_fold(name), id;";
            const names = try store.prepare(if (after != null) source ++ anchor ++ scan else source ++ scan);
            errdefer names.close();
            try store.check(sqlite.sqlite3_bind_pointer(names.handle, 1, self, tag, null));
            if (after) |id| try names.bindInt(2, id);
            return names;
        }

        // Skip misses in the SQLite loop. Yield the last key of each probe
        // even on a miss so the caller can switch back to reading postings.
        fn probe(ctx: ?*sqlite.sqlite3_context, _: c_int, args: [*c]?*sqlite.sqlite3_value) callconv(.c) void {
            const ptr = sqlite.sqlite3_value_pointer(args[0], tag) orelse return sqlite.sqlite3_result_error(ctx, "Missing search window", -1);
            const self: *Window = @ptrCast(@alignCast(ptr));
            self.remaining -|= 1;
            sqlite.sqlite3_result_int(ctx, @intFromBool(self.remaining == 0 or self.infix(valueBytes(args[1]))));
        }

        // The first limit matches include enough infixes even if every
        // prefix sorts before them. Only inspect that many folded names.
        fn firstIds(self: *Window, store: Store, hits: []const i64, limit: i64) ![]const i64 {
            const query = try store.prepare("SELECT phlr_fold(name), id FROM carray(?1) CROSS JOIN entries ON id = value" ++
                " ORDER BY phlr_fold(name), id LIMIT ?2;");
            defer query.close();
            try query.bindIds(1, hits);
            try query.bindInt(2, limit);
            self.found = 0;
            return (try self.read(query, null)).?;
        }

        // The first occurrence determines the tier even if a prefix is
        // repeated later. Search for its first byte before comparing a slice.
        fn infix(self: Window, name: []const u8) bool {
            if (name.len <= self.term.len) return false;
            const starts = name[0 .. name.len - self.term.len + 1];
            var start: usize = 0;
            while (std.mem.findScalarPos(u8, starts, start, self.term[0])) |i| {
                if (std.mem.eql(u8, name[i..][0..self.term.len], self.term)) return i != 0;
                start = i + 1;
            }
            return false;
        }

        fn read(self: *Window, query: Statement, budget: ?usize) !?[]const i64 {
            self.remaining = budget orelse std.math.maxInt(usize);
            while (self.found < self.ids.len) {
                if (self.remaining == 0) return null;
                if (!try query.next()) break;
                // The probe yields a boundary key even on a miss. firstIds
                // can also include prefixes that were already emitted.
                if (!self.infix(query.columnBytes(0).?)) continue;
                const id = query.columnInt(1).?;
                if (std.mem.indexOfScalar(i64, self.exclude, id) != null) continue;
                self.ids[self.found] = id;
                self.found += 1;
            }
            return self.ids[0..self.found];
        }
    };
};

// A page often contains many files in the same directories. Resolve each
// ancestor once per read transaction and reuse it for scope checks and trails.
const SearchRows = struct {
    const Link = struct { parent: ?i64, folder: Folder };

    json: *std.json.Stringify,
    scope: SearchScope,
    parents: Statement,
    arena: std.heap.ArenaAllocator = .init(std.heap.smp_allocator),
    // The path cache can reset while a statement still borrows its ID array.
    candidates: std.heap.ArenaAllocator = .init(std.heap.smp_allocator),
    cache: std.AutoHashMapUnmanaged(i64, Link) = .empty,
    path: std.ArrayList(Folder) = .empty,
    ids: [combined_cutoff]i64 = undefined,
    id_count: usize = 0,
    postings: ?[]const i64 = null,
    // Only InfixPlan sets this, after exhausting an exact posting list
    // covering every eligible root with no additional filters.
    posting_total: ?i64 = null,

    // Both prefix and substring probes may stop before the last hit.
    // Remember only the proven range, with no total or end marker.
    fn takeWindow(self: *SearchRows, cache: *PageOrder, view: PageView, start: i64, len: usize, stream: ?PageOrder.Stream) !bool {
        const first: usize = @intCast(view.page.offset - start);
        const count: usize = @intCast(view.page.limit);
        if (len < first + count) return false;
        if (view.page.offset != 0) {
            var window = view.page;
            window.offset = start;
            window.limit = @intCast(len);
            try cache.rememberMatches(self.parents.store, view, self.ids[0..len], window, null, stream);
        }
        if (first != 0) @memmove(self.ids[0..count], self.ids[first..][0..count]);
        self.id_count = count;
        return true;
    }

    fn rememberTotal(self: *SearchRows, order: ?*PageOrder, view: PageView) !void {
        const total = self.posting_total orelse return;
        const cache = order orelse return;
        cache.extent.remember(view, try dataVersion(self.parents.store), total);
    }

    // OFFSET is absolute in the forward order, even while scrolling up
    // after an End jump. Invert every tie-breaker, including NULL placement,
    // read the IDs from the end, then restore display order.
    fn tail(self: *SearchRows, criteria: Search, page: Page, version: i64, online_only: bool, extent: *PageOrder.Extent) !bool {
        const total = extent.total;
        if (page.offset >= total) {
            self.id_count = 0;
            return true;
        }
        var reverse = page;
        reverse.limit = @min(page.limit, total - page.offset);
        reverse.offset = total - page.offset - reverse.limit;
        if (reverse.offset >= page.offset or reverse.offset > 32768) return false;

        const extension = version >= 11 and criteria.filters.extension != null;
        const global_order = version >= 7 and criteria.parent == null and page.sort == null;
        const name = criteria.term.len > 0;
        // A full suffix of infixes must be the end of the ranked search.
        // On a partial probe the page may span prefixes too. Fall through
        // to the full reverse ranking without emitting any partial results.
        if (global_order and name and total >= category_cutoff) {
            const infixes: SearchStrategy = if (extension) .extension_order else .ordered_infix;
            if (try self.reverseIds(criteria, reverse, online_only, infixes, true)) return true;
        }
        const strategy: SearchStrategy = if (criteria.parent != null)
            criteria.localStrategy()
        else if (extension)
            .extension_order
        else if (!name and global_order and total >= category_cutoff)
            .ordered
        else if (!name and page.category != null)
            .category
        else
            filenameStrategy(criteria.term, version, false);
        if (page.sort != null) return self.sortedTail(criteria, reverse, online_only, strategy, extent);
        return self.reverseIds(criteria, reverse, online_only, strategy, false);
    }

    // A reverse sort for every upward wheel step still visits all matches.
    // Keep nearby IDs in display order, using the count's view and data
    // version. This leaves the forward ID window intact for Home.
    fn sortedTail(self: *SearchRows, criteria: Search, reverse: Page, online_only: bool, strategy: SearchStrategy, extent: *PageOrder.Extent) !bool {
        const count: i64 = @min(extent.total, combined_cutoff);
        const first = extent.total - reverse.offset - reverse.limit;
        if (extent.tail_start < 0 or first < extent.tail_start or first + reverse.limit > extent.tail_start + count) {
            var probe = reverse;
            probe.limit = count;
            // Keep some room to reverse direction after an upward scroll.
            probe.offset = @min(extent.total - count, @max(0, reverse.offset - 512));
            if (!try self.reverseIds(criteria, probe, online_only, strategy, false)) return false;
            if (extent.tail_ids.len == 0) {
                extent.tail_ids = try extent.text.allocator().alloc(i64, self.id_count);
            }
            @memcpy(extent.tail_ids, self.ids[0..self.id_count]);
            extent.tail_start = extent.total - probe.offset - count;
        }
        const start: usize = @intCast(first - extent.tail_start);
        self.id_count = @intCast(reverse.limit);
        @memcpy(self.ids[0..self.id_count], extent.tail_ids[start..][0..self.id_count]);
        return true;
    }

    fn reverseIds(self: *SearchRows, criteria: Search, page: Page, online_only: bool, strategy: SearchStrategy, infixes: bool) !bool {
        const query = try self.parents.store.searchQuery(criteria, page, online_only, strategy, infixes, .reverse);
        defer query.close();
        var remaining: usize = @intCast(page.limit);
        while (remaining > 0) {
            if (!try query.next()) return false;
            remaining -= 1;
            self.ids[remaining] = query.columnInt(0).?;
        }
        self.id_count = @intCast(page.limit);
        return true;
    }

    // Exact names and prefixes precede infixes. If the first few thousand
    // names fill this filtered page, skip the larger extension count.
    // Never emit a partial probe: the next match may be beyond the window.
    fn filteredPrefix(self: *SearchRows, criteria: Search, page: Page, online_only: bool) !bool {
        var buffer: [256]u8 = undefined;
        const upper = prefixUpperBound(criteria.term, &buffer) orelse return false;
        const store = self.parents.store;
        var probe = page;
        probe.limit = category_cutoff;
        const query = try store.searchQuery(criteria, probe, online_only, .prefix_window, false, .ids);
        defer query.close();
        try query.bindText(6, upper);
        try query.bindInt(14, -@as(i64, @intCast(criteria.filters.extension.?.len + 1)));
        var window = FilteredWindow{ .ids = self.ids[0..@intCast(page.limit)], .skip = page.offset };
        if (try window.read(query, category_cutoff) != .full) return false;
        self.id_count = window.ids.len;
        return true;
    }

    // Test a bounded part of the global name order. For a named search,
    // exhaust prefixes before looking for infixes. Discard partial pages
    // on either budget limit and let the full query rank all candidates.
    fn filteredNames(self: *SearchRows, criteria: Search, page: Page, version: i64, online_only: bool, relevance: ?*Relevance) !bool {
        if (builtin.os.tag != .windows or version < 13 or criteria.root != null or
            criteria.filters.extension != null or page.sort != null or page.offset > 4096) return false;
        const named = criteria.term.len != 0;
        const check_online = online_only and !try RankedSeek.covers(self.parents.store, criteria, online_only);
        var buffer: [256]u8 = undefined;
        const upper = if (named) prefixUpperBound(criteria.term, &buffer) orelse return false else null;
        var window = FilteredWindow{ .ids = self.ids[0..@intCast(page.limit)], .skip = page.offset };
        const passes: usize = if (named) 2 else 1;
        for (0..passes) |pass| {
            const prefix = named and pass == 0;
            const budget: usize = if (prefix or (!named and page.category != null and page.file_type == null)) dense_cutoff else category_cutoff;
            var sql: [1024]u8 = undefined;
            const query = try self.parents.store.prepare(try std.mem.printSentinel(&sql, "SELECT CASE WHEN {s}(?2 IS NULL OR (kind='file' AND category=?2))" ++
                " AND (?3 IS NULL OR file_type=?3){f}{s}{s} THEN id END" ++
                " FROM entries INDEXED BY entries_filename_order{s} ORDER BY phlr_fold(name), id LIMIT ?4;", .{
                if (pass == 1) "instr(phlr_fold(name), lower(?1)) > 1 AND " else "",
                criteria.filters,
                if (check_online) " AND root_id IN (SELECT id FROM roots WHERE online=1)" else "",
                if (criteria.hide_noise) Relevance.visibility else "",
                if (prefix) " WHERE " ++ prefix_match else "",
            }, 0));
            defer query.close();
            if (named) try query.bindText(1, criteria.term);
            try query.bindFilters(2, page);
            try query.bindInt(4, @intCast(budget));
            if (prefix) try query.bindText(6, upper.?);
            try criteria.filters.bind(query);
            if (criteria.hide_noise) try relevance.?.bind(query);
            switch (try window.read(query, budget)) {
                .full => {
                    self.id_count = window.ids.len;
                    return true;
                },
                .incomplete => return false,
                .exhausted => {},
            }
        }
        return false;
    }

    const FilteredWindow = struct {
        ids: []i64,
        skip: i64,
        found: usize = 0,

        fn read(self: *FilteredWindow, query: Statement, budget: usize) !enum { full, incomplete, exhausted } {
            for (0..budget) |_| {
                if (!try query.next()) return .exhausted;
                const id = query.columnInt(0) orelse continue;
                if (self.skip > 0) {
                    self.skip -= 1;
                    continue;
                }
                self.ids[self.found] = id;
                self.found += 1;
                if (self.found == self.ids.len) return .full;
            }
            return .incomplete;
        }
    };

    // Both the filename and extension can be common on their own but
    // rare together. Intersect required trigrams from both ends, then verify the
    // complete name and classified extension on the candidate rows.
    fn shortlistExtension(self: *SearchRows, term: []const u8, extension: []const u8) !bool {
        const probe = try self.parents.store.prepare(
            \\SELECT rowid FROM filename_search WHERE filename_search MATCH
            \\ '"' || replace(lower(substr(?1, 1, 3)), '"', '""') || '" AND "' ||
            \\ replace(lower(substr(?1, -3)), '"', '""') || '" AND ".' ||
            \\ replace(lower(substr(?2, 1, 2)), '"', '""') || '" AND "' ||
            \\ replace(lower(substr('.' || ?2, -3)), '"', '""') || '"' LIMIT ?3;
        );
        defer probe.close();
        try probe.bindText(1, term);
        try probe.bindText(2, extension);
        try probe.bindInt(3, combined_cutoff);
        return self.collect(probe, combined_cutoff);
    }

    // Every match must contain both trigrams. Probe the interior of long
    // names to avoid common prefixes and extensions. When the intersection
    // fits, verify the full substring on those IDs in the same read snapshot.
    // Overflow abandons this plan before applying any filters or page limits.
    fn shortlist(self: *SearchRows, term: []const u8) !bool {
        if (term.len < 6) return false;
        const chars = std.unicode.utf8CountCodepoints(term) catch return false;
        if (chars < 6) return false;
        // Use the two ends of a six-character term, moving both samples
        // inwards for longer terms. SQLite substr() counts codepoints from 1.
        const inset = (chars - 4) / 4;
        const probe = try self.parents.store.prepare(
            \\SELECT rowid FROM filename_search WHERE filename_search MATCH
            \\ '"' || replace(lower(substr(?1, ?2, 3)), '"', '""') || '" AND "' ||
            \\ replace(lower(substr(?1, ?3, 3)), '"', '""') || '"' LIMIT ?4;
        );
        defer probe.close();
        try probe.bindText(1, term);
        try probe.bindInt(2, @intCast(inset + 1));
        try probe.bindInt(3, @intCast(chars - inset - 2));
        try probe.bindInt(4, scoped_cutoff);
        return self.collect(probe, scoped_cutoff);
    }

    fn collect(self: *SearchRows, probe: Statement, limit: usize) !bool {
        for (self.ids[0..limit], 0..) |*id, i| {
            if (!try probe.next()) {
                self.id_count = i;
                return true;
            }
            id.* = probe.columnInt(0).?;
        }
        return false;
    }

    fn close(self: *SearchRows) void {
        self.parents.close();
        self.candidates.deinit();
        self.arena.deinit();
    }

    fn tracePath(self: *SearchRows, parent: ?i64, scope: ?i64) !bool {
        if (self.cache.count() >= 4096) {
            _ = self.arena.reset(.retain_capacity);
            self.cache = .empty;
            self.path = .empty;
        }
        const allocator = self.arena.allocator();
        self.path.clearRetainingCapacity();
        var current = parent;
        var found = scope == null;
        while (current) |id| {
            if (id == scope) found = true;
            const cached = try self.cache.getOrPut(allocator, id);
            if (!cached.found_existing) {
                try self.parents.bindInt(1, id);
                if (!try self.parents.next()) return error.FolderNotFound;
                cached.value_ptr.* = .{
                    .parent = self.parents.columnInt(0),
                    .folder = .{ .id = id, .name = try allocator.dupe(u8, self.parents.columnBytes(1).?) },
                };
                try self.parents.store.check(sqlite.sqlite3_reset(self.parents.handle));
            }
            // A valid path cannot contain more nodes than unique IDs visited.
            if (self.path.items.len >= self.cache.count()) return error.CyclicPath;
            try self.path.append(allocator, cached.value_ptr.folder);
            current = cached.value_ptr.parent;
        }
        return found;
    }

    fn writeTrail(self: *SearchRows, json: *std.json.Stringify) !void {
        std.mem.reverse(Folder, self.path.items);
        try json.objectField("trail");
        try json.write(self.path.items);
    }

    // A deep page in a scoped prefix search must skip only names under
    // the chosen folder. Memoize that decision without copying thousands
    // of unused ancestor names or constructing trails for discarded rows.
    const Membership = struct {
        known: std.AutoHashMapUnmanaged(i64, enum { checking, inside, outside }) = .empty,
        path: std.ArrayList(i64) = .empty,

        fn contains(self: *Membership, allocator: std.mem.Allocator, parents: Statement, parent: ?i64, scope: i64) !bool {
            if (self.known.count() >= 8192) self.known.clearRetainingCapacity();
            self.path.clearRetainingCapacity();
            var current = parent;
            const inside = while (current) |id| {
                if (id == scope) break true;
                const cached = try self.known.getOrPut(allocator, id);
                if (cached.found_existing) {
                    if (cached.value_ptr.* == .checking) return error.CyclicPath;
                    break cached.value_ptr.* == .inside;
                }
                cached.value_ptr.* = .checking;
                try self.path.append(allocator, id);
                try parents.bindInt(1, id);
                if (!try parents.next()) return error.FolderNotFound;
                current = parents.columnInt(0);
                try parents.store.check(sqlite.sqlite3_reset(parents.handle));
            } else false;
            for (self.path.items) |id| self.known.getPtr(id).?.* = if (inside) .inside else .outside;
            return inside;
        }
    };

    fn fetch(self: *SearchRows, criteria: Search, page: Page, online_only: bool, strategy: SearchStrategy, upper: ?[]const u8, infix_only: bool) !i64 {
        var source = criteria;
        var candidates = page;
        const check_scope = criteria.needsScopeCheck(strategy);
        if (check_scope) {
            // Sparse posting lists fit within the threshold used by the
            // planner. Common prefixes can fall back to the local walk.
            source.parent = null;
            candidates.offset = 0;
            candidates.limit = switch (strategy) {
                .prefix => self.scope.prefixLimit(criteria.term, page),
                .category => category_cutoff,
                else => scoped_cutoff,
            };
            if (strategy == .prefix and page.offset >= candidates.limit) return 0;
        }
        trace.log("search", "query strategy={s} offset={d} limit={d}", .{ @tagName(strategy), page.offset, page.limit });
        const ids = self.postings orelse self.ids[0..self.id_count];
        if (strategy == .candidates and ids.len == 0) return 0;
        const query = try self.parents.store.searchQuery(source, candidates, online_only, strategy, infix_only, .fields);
        defer query.close();
        if (strategy == .candidates) try query.bindIds(14, ids);
        if (upper) |value| try query.bindText(6, value);
        var skip = if (check_scope) page.offset else 0;
        var membership: Membership = .{};
        var inspected: usize = 0;
        var emitted: i64 = 0;
        while (emitted < page.limit and try query.next()) {
            if (skip > 0) {
                if (try membership.contains(self.arena.allocator(), self.parents, query.columnInt(2), criteria.parent.?)) skip -= 1;
                inspected += 1;
                // Only extend the probe when enough of the first window
                // belongs to this subtree. No results have been sent yet,
                // so a sparse scope can still use the full ordered query.
                if (inspected == dense_cutoff and candidates.limit > dense_cutoff and
                    page.offset - skip < dense_cutoff / prefix_probe_ratio) return 0;
                continue;
            }
            if (!try self.tracePath(query.columnInt(2), if (check_scope) criteria.parent else null)) continue;
            try self.json.beginObject();
            try query.writeEntryFields(self.json);
            try self.writeTrail(self.json);
            try self.json.endObject();
            emitted += 1;
        }
        return emitted;
    }
};

pub fn exec(self: Store, sql: [:0]const u8) Error!void {
    try self.check(sqlite.sqlite3_exec(self.db, sql.ptr, null, null, null));
}

pub fn rollback(self: Store) void {
    self.exec("ROLLBACK;") catch {};
}

fn check(self: Store, code: c_int) Error!void {
    if (code != sqlite.SQLITE_OK) return self.failure(code);
}

fn failure(self: Store, code: c_int) Error {
    std.log.err("SQLite ({d}): {s}", .{ code, sqlite.sqlite3_errmsg(self.db) });
    if (code == sqlite.SQLITE_BUSY or code == sqlite.SQLITE_LOCKED) return error.IndexBusy;
    return error.Sqlite;
}

fn prepare(self: Store, sql: [:0]const u8) Error!Statement {
    var handle: ?*sqlite.sqlite3_stmt = null;
    try self.check(sqlite.sqlite3_prepare_v2(self.db, sql.ptr, -1, &handle, null));
    return .{ .store = self, .handle = handle orelse return error.Sqlite };
}

const Statement = struct {
    store: Store,
    handle: *sqlite.sqlite3_stmt,

    fn close(self: Statement) void {
        _ = sqlite.sqlite3_finalize(self.handle);
    }

    fn bindInt(self: Statement, position: c_int, value: ?i64) Error!void {
        try self.store.check(if (value) |number| sqlite.sqlite3_bind_int64(self.handle, position, number) else sqlite.sqlite3_bind_null(self.handle, position));
    }

    fn bindBlob(self: Statement, position: c_int, value: []const u8) Error!void {
        try self.store.check(sqlite.jffi_bind_blob(self.handle, position, value.ptr, value.len));
    }

    fn bindOptionalBlob(self: Statement, position: c_int, value: ?[]const u8) Error!void {
        if (value) |bytes| return self.bindBlob(position, bytes);
        try self.store.check(sqlite.sqlite3_bind_null(self.handle, position));
    }

    fn bindText(self: Statement, position: c_int, value: ?[]const u8) Error!void {
        try self.store.check(if (value) |string| sqlite.jffi_bind_text(self.handle, position, string.ptr, string.len) else sqlite.sqlite3_bind_null(self.handle, position));
    }

    // Enum names have static storage. SQLite can safely retain the pointer
    // until the next binding, unlike a filename from the directory reader.
    fn bindTag(self: Statement, position: c_int, tag: anytype) Error!void {
        const value = @tagName(tag);
        try self.store.check(sqlite.sqlite3_bind_text64(self.handle, position, value.ptr, value.len, null, sqlite.SQLITE_UTF8));
    }

    // The statement is finalized before the request's ID storage expires.
    fn bindIds(self: Statement, position: c_int, ids: []const i64) !void {
        try self.store.check(sqlite.sqlite3_carray_bind(self.handle, position, @constCast(ids.ptr), @intCast(ids.len), sqlite.SQLITE_CARRAY_INT64, null));
    }

    fn bindFilters(self: Statement, start: c_int, page: Page) Error!void {
        try self.bindText(start, if (page.category) |category| @tagName(category) else null);
        try self.bindText(start + 1, page.file_type);
    }

    fn bindPage(self: Statement, start: c_int, page: Page) Error!void {
        try self.bindFilters(start, page);
        try self.bindInt(start + 2, page.limit);
        try self.bindInt(start + 3, page.offset);
    }

    fn next(self: Statement) Error!bool {
        return switch (sqlite.sqlite3_step(self.handle)) {
            sqlite.SQLITE_ROW => true,
            sqlite.SQLITE_DONE => false,
            else => |code| self.store.failure(code),
        };
    }

    fn finish(self: Statement) Error!void {
        if (try self.next()) return error.Sqlite;
        try self.store.check(sqlite.sqlite3_reset(self.handle));
    }

    fn columnBytes(self: Statement, column: c_int) ?[]const u8 {
        if (sqlite.sqlite3_column_type(self.handle, column) == sqlite.SQLITE_NULL) return null;
        return self.requiredBytes(column);
    }

    fn requiredBytes(self: Statement, column: c_int) []const u8 {
        const bytes: ?[*]const u8 = @ptrCast(sqlite.sqlite3_column_blob(self.handle, column));
        return if (bytes) |value| value[0..@intCast(sqlite.sqlite3_column_bytes(self.handle, column))] else "";
    }

    fn columnInt(self: Statement, column: c_int) ?i64 {
        if (sqlite.sqlite3_column_type(self.handle, column) == sqlite.SQLITE_NULL) return null;
        return sqlite.sqlite3_column_int64(self.handle, column);
    }

    fn writeEntries(self: Statement, output: *std.Io.Writer) !void {
        var json: std.json.Stringify = .{ .writer = output };
        try json.beginArray();
        while (try self.next()) {
            try json.beginObject();
            try self.writeEntryFields(&json);
            try json.endObject();
        }
        try json.endArray();
    }

    fn writeEntryFields(self: Statement, json: *std.json.Stringify) !void {
        const fields = .{
            .id = self.columnInt(0).?,
            .rootId = self.columnInt(1).?,
            .parentId = self.columnInt(2),
            .name = self.columnBytes(3).?,
            .kind = self.columnBytes(4).?,
            .size = self.columnInt(5),
            .modifiedMs = self.columnInt(6),
            .extension = self.columnBytes(7),
            .fileType = self.columnBytes(8),
            .category = self.columnBytes(9).?,
        };
        inline for (@typeInfo(@TypeOf(fields)).@"struct".field_names) |name| {
            try json.objectField(name);
            try json.write(@field(fields, name));
        }
    }
};
