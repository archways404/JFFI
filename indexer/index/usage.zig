//! Logical sizes use only the saved index. The explicit --allocated check
//! reads current allocation metadata for the same set of indexed paths.
const allocation = @import("allocation.zig");
const names = @import("rename.zig");
const std = @import("std");
const sqlite = @import("sqlite");
const Store = @import("store.zig");
const Allocator = std.mem.Allocator;

const limit = 12;
pub const Mode = enum { bounded, complete, folders, allocated };
// Keep a separate allowance for siblings so a huge first subtree cannot hide
// the other folders the user could narrow the scope to.
const max_children = 100_000;
const max_descendants = 2_000_000;

const Item = struct {
    id: i64,
    size: u64,
    count: usize = 1,
    missing: usize = 0,
    partial: bool = false,
};

const Ranking = struct {
    rows: [limit]Item = undefined,
    len: usize = 0,

    fn add(self: *Ranking, item: Item) void {
        var pos = self.len;
        while (pos > 0) : (pos -= 1) {
            const prev = self.rows[pos - 1];
            if (prev.size > item.size or (prev.size == item.size and prev.id < item.id)) break;
            if (pos < limit) self.rows[pos] = prev;
        }
        if (pos == limit) return;
        self.rows[pos] = item;
        self.len = @min(limit, self.len + 1);
    }
};

const Query = struct {
    stmt: *sqlite.sqlite3_stmt,

    fn init(store: Store, root: i64, sql: [:0]const u8) !Query {
        var stmt: ?*sqlite.sqlite3_stmt = null;
        if (sqlite.sqlite3_prepare_v2(store.db, sql.ptr, -1, &stmt, null) != sqlite.SQLITE_OK)
            return error.Sqlite;
        const q = Query{ .stmt = stmt orelse return error.Sqlite };
        errdefer q.close();
        if (sqlite.sqlite3_bind_int64(q.stmt, 1, root) != sqlite.SQLITE_OK) return error.Sqlite;
        return q;
    }

    fn close(self: Query) void {
        _ = sqlite.sqlite3_finalize(self.stmt);
    }

    fn start(self: Query, id: ?i64) !void {
        if (sqlite.sqlite3_reset(self.stmt) != sqlite.SQLITE_OK) return error.Sqlite;
        const result = if (id) |n| sqlite.sqlite3_bind_int64(self.stmt, 2, n) else sqlite.sqlite3_bind_null(self.stmt, 2);
        if (result != sqlite.SQLITE_OK) return error.Sqlite;
    }

    fn next(self: Query) !bool {
        return switch (sqlite.sqlite3_step(self.stmt)) {
            sqlite.SQLITE_ROW => true,
            sqlite.SQLITE_DONE => false,
            else => error.Sqlite,
        };
    }

    fn int(self: Query, column: c_int) i64 {
        return sqlite.sqlite3_column_int64(self.stmt, column);
    }

    fn bytes(self: Query, allocator: Allocator, column: c_int) ![]const u8 {
        const data: [*]const u8 = @ptrCast(sqlite.sqlite3_column_blob(self.stmt, column) orelse return error.Sqlite);
        return allocator.dupe(u8, data[0..@intCast(sqlite.sqlite3_column_bytes(self.stmt, column))]);
    }
};

// Only fetch the names and ancestor chains of the winners. Keep all lookups
// in the same read transaction, including the breadcrumb for the current scope.
const Node = struct { id: i64, name: []const u8 };

fn trail(lookup: Query, allocator: Allocator, parent: ?i64) ![]const Node {
    var path: std.ArrayList(Node) = .empty;
    var current = parent;
    while (current) |id| {
        if (path.items.len == 512) return error.FolderTooDeep;
        try lookup.start(id);
        if (!try lookup.next() or lookup.int(2) == 0) return error.FolderNotFound;
        try path.append(allocator, .{ .id = id, .name = try lookup.bytes(allocator, 0) });
        current = if (sqlite.sqlite3_column_type(lookup.stmt, 1) == sqlite.SQLITE_NULL) null else lookup.int(1);
    }
    std.mem.reverse(Node, path.items);
    return path.items;
}

const Result = struct {
    entry: Node,
    size: u64,
    count: ?usize,
    missing: usize,
    partial: bool,
    category: []const u8,
    trail: []const Node,
};

fn results(lookup: Query, allocator: Allocator, ranking: *const Ranking, folders: bool, mode: Mode) ![]const Result {
    const items = try allocator.alloc(Result, ranking.len);
    for (ranking.rows[0..ranking.len], items) |item, *result| {
        try lookup.start(item.id);
        if (!try lookup.next()) return error.EntryNotFound;
        const parent = if (sqlite.sqlite3_column_type(lookup.stmt, 1) == sqlite.SQLITE_NULL) null else lookup.int(1);
        result.* = .{
            .entry = .{ .id = item.id, .name = try lookup.bytes(allocator, 0) },
            .size = item.size,
            .count = if (mode == .folders) null else item.count,
            .missing = item.missing,
            .partial = item.partial,
            .category = if (folders) "" else try lookup.bytes(allocator, 3),
            .trail = if (folders) &.{} else try trail(lookup, allocator, parent),
        };
    }
    return items;
}

const Totals = struct {
    size: u64 = 0,
    count: usize = 0,
    missing: usize = 0,
    partial: bool = false,
    files: Ranking = .{},
    folders: Ranking = .{},

    fn record(self: *Totals, query: Query) !void {
        if (query.int(2) == 0) return; // Links and special entries have no file contribution.
        if (sqlite.sqlite3_column_type(query.stmt, 3) != sqlite.SQLITE_INTEGER or query.int(3) < 0) {
            self.missing += 1;
            return;
        }
        try self.add(query.int(0), @intCast(query.int(3)));
    }

    fn add(self: *Totals, id: i64, size: u64) !void {
        self.size = try std.math.add(u64, self.size, size);
        self.count += 1;
        self.files.add(.{ .id = id, .size = size });
    }
};

const children_sql =
    \\SELECT id, kind = 'directory', kind = 'file', size FROM entries INDEXED BY entries_parent
    \\WHERE root_id = ?1 AND parent_id IS ?2;
;

// Reuse a prepared statement per depth. Directory-relative lookups keep us
// inside the indexed tree even if a stale directory is replaced by a link.
// A missing directory still contributes its indexed file count to "unknown".
const Measurement = struct {
    io: std.Io,
    allocator: Allocator,
    store: Store,
    root: i64,
    levels: [512]?Query = @splat(null),
    links: std.AutoHashMapUnmanaged(allocation.Identity, void) = .empty,
    duplicates: usize = 0,

    fn close(self: *Measurement) void {
        for (self.levels) |q| if (q) |level| level.close();
        self.links.deinit(self.allocator);
    }

    fn walk(self: *Measurement, totals: *Totals, parent: ?i64, dir: ?std.Io.Dir, depth: usize) anyerror!void {
        if (depth >= self.levels.len) return error.FolderTooDeep;
        if (self.levels[depth] == null) {
            self.levels[depth] = try Query.init(self.store, self.root, "SELECT id, kind='directory', kind='file', name FROM entries INDEXED BY entries_parent " ++
                "WHERE root_id=?1 AND parent_id IS ?2 ORDER BY id;");
        }
        const query = self.levels[depth].?;
        try query.start(parent);
        while (try query.next()) {
            const id = query.int(0);
            const name_ptr: [*]const u8 = @ptrCast(sqlite.sqlite3_column_blob(query.stmt, 3) orelse return error.InvalidName);
            const name = name_ptr[0..@intCast(sqlite.sqlite3_column_bytes(query.stmt, 3))];
            if (query.int(1) != 0) {
                const child = if (dir != null and names.singleComponent(name))
                    dir.?.openDir(self.io, name, .{ .follow_symlinks = false }) catch null
                else
                    null;
                defer if (child) |directory| directory.close(self.io);
                const size = totals.size;
                const count = totals.count;
                const missing = totals.missing;
                try self.walk(totals, id, child, depth + 1);
                if (depth == 0) totals.folders.add(.{
                    .id = id,
                    .size = totals.size - size,
                    .count = totals.count - count,
                    .missing = totals.missing - missing,
                });
            } else if (query.int(2) != 0) {
                const disk = (if (dir) |folder| allocation.measure(self.io, folder, name) else null) orelse {
                    totals.missing += 1;
                    continue;
                };
                if (disk.shared) |key| {
                    if ((try self.links.getOrPut(self.allocator, key)).found_existing) {
                        self.duplicates += 1;
                        continue;
                    }
                }
                try totals.add(id, disk.bytes);
            }
        }
    }
};

fn indexedTotals(store: Store, allocator: Allocator, root: i64, parent: ?i64, mode: Mode) !Totals {
    const children = try Query.init(store, root, children_sql);
    defer children.close();
    const nested = try Query.init(store, root, children_sql);
    defer nested.close();

    // Visit each entry at most once. Only pending directory IDs are retained,
    // and only direct children compete in the folder ranking (disjoint trees).
    var pending: std.ArrayList(i64) = .empty;
    var totals: Totals = .{};
    // The default CLI snapshot has a short read budget. Storage requests
    // all entries and can cancel the reader when the user changes scope.
    // Every reachable ID has one parent, and trail() validated the start.
    var remaining: usize = if (mode == .complete) std.math.maxInt(usize) else max_descendants;
    var direct: usize = 0;
    try children.start(parent);
    while (try children.next()) : (direct += 1) {
        if (mode == .bounded and direct == max_children) {
            totals.partial = true;
            break;
        }
        // The first Storage frame needs only direct children. Descendants
        // are already included in their parents' saved byte totals.
        if (mode == .folders) {
            const directory = children.int(1) != 0;
            if (!directory and children.int(2) == 0) continue;
            if (sqlite.sqlite3_column_type(children.stmt, 3) != sqlite.SQLITE_INTEGER or children.int(3) < 0) {
                if (directory) return error.UnsupportedSchema;
                totals.missing += 1;
                continue;
            }
            const size: u64 = @intCast(children.int(3));
            totals.size = try std.math.add(u64, totals.size, size);
            if (directory) totals.folders.add(.{ .id = children.int(0), .size = size });
            continue;
        }
        if (children.int(1) == 0) {
            try totals.record(children);
            continue;
        }
        const id = children.int(0);
        const start = totals.size;
        const count = totals.count;
        const missing = totals.missing;
        var partial = remaining == 0;
        if (!partial) try pending.append(allocator, id);
        while (pending.pop()) |folder| {
            try nested.start(folder);
            while (try nested.next()) {
                if (remaining == 0) {
                    partial = true;
                    pending.clearRetainingCapacity();
                    break;
                }
                remaining -= 1;
                if (nested.int(1) != 0) {
                    try pending.append(allocator, nested.int(0));
                } else {
                    try totals.record(nested);
                }
            }
        }
        totals.partial = totals.partial or partial;
        totals.folders.add(.{
            .id = id,
            .size = totals.size - start,
            .count = totals.count - count,
            .missing = totals.missing - missing,
            .partial = partial,
        });
    }
    return totals;
}

pub fn run(store: Store, io: std.Io, allocator: Allocator, root: i64, parent: ?i64, mode: Mode, writer: *std.Io.Writer) !void {
    try store.exec("BEGIN;");
    defer store.rollback();
    const location = try store.findRoot(allocator, root) orelse return error.RootNotFound;
    if (location.initializing) return error.IndexBusy;
    const lookup = try Query.init(store, root, "SELECT name, parent_id, kind = 'directory', category FROM entries WHERE root_id = ?1 AND id = ?2;");
    defer lookup.close();
    const path = try trail(lookup, allocator, parent);
    var totals: Totals = .{};
    var duplicates: usize = 0;
    if (mode == .allocated) {
        if (!location.online) return error.LocationUnavailable;
        const root_path = try @import("scan.zig").availablePath(allocator, location);
        const components = try allocator.alloc([]const u8, path.len);
        for (path, components) |node, *component| component.* = node.name;
        const scope = try names.openDirectory(io, root_path, components);
        defer scope.close(io);
        var measure = Measurement{ .io = io, .allocator = allocator, .store = store, .root = root };
        defer measure.close();
        try measure.walk(&totals, parent, scope, 0);
        duplicates = measure.duplicates;
    } else {
        totals = try indexedTotals(store, allocator, root, parent, mode);
    }
    try std.json.Stringify.value(.{
        .trail = path,
        .allocated = mode == .allocated,
        .duplicateLinks = duplicates,
        .size = totals.size,
        .count = if (mode == .folders) null else totals.count,
        .missing = totals.missing,
        .partial = totals.partial,
        .files = try results(lookup, allocator, &totals.files, false, mode),
        .folders = try results(lookup, allocator, &totals.folders, true, mode),
    }, .{}, writer);
}
