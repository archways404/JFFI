const trace = @import("../trace.zig");
const Directory = @import("directory.zig");
const std = @import("std");
const windows = @import("builtin").os.tag == .windows;
const macos = @import("builtin").os.tag == .macos;
pub var disable_mft = false;
pub var disable_pipeline = false;
pub var reader_count: usize = 0;
pub var diagnostics = false;
extern fn jffi_local_apfs(fd: std.posix.fd_t) bool;
const Store = @import("store.zig");
const file_types = @import("file_types.zig");
const volumes = @import("../volumes/mounts.zig");
const revision = @import("revision.zig");
const trash_locations = @import("trash_locations.zig");
const Checkpoint = @import("checkpoint.zig").Checkpoint;
const access = @import("access.zig");

pub const ChangeMode = enum { entry, file_name, created, moved_directory, listing, subtree };
pub const Change = struct { path: []const u8, mode: ChangeMode };

const Update = struct {
    path: []const u8,
    mode: ChangeMode,
    children: []const Change = &.{},
    hint: Hint = .single,
};

const Hint = union(enum) {
    single,
    missing,
    found: ?Directory.Metadata,

    fn metadata(self: Hint, io: std.Io, parent: std.Io.Dir, name: []const u8) !?Directory.Metadata {
        return switch (self) {
            .single => Directory.windowsNamedMetadata(io, parent, name),
            .missing => error.NameMissing,
            .found => |info| info,
        };
    }
};

const Summary = struct {
    rootId: i64,
    entries: usize = 0,
    skipped: usize = 0,
};

pub const Progress = struct {
    output: union(enum) {
        stream: *std.Io.Writer,
        recovery: struct { file: ?std.Io.File, pause: []const u8, access: bool = false },
    },
    last: i96 = 0,
    previous_entries: ?u64 = null,
    finishing: bool = false,

    fn report(self: *Progress, io: std.Io, summary: Summary, force: bool) !void {
        if (!force and (summary.entries + summary.skipped) % 128 != 0) return;
        const now = std.Io.Clock.awake.now(io).toNanoseconds();
        if (!force and now - self.last < std.time.ns_per_s / 4) return;
        self.last = now;
        switch (self.output) {
            .stream => |writer| {
                try std.json.Stringify.value(.{
                    .entries = summary.entries,
                    .skipped = summary.skipped,
                    .previousEntries = self.previous_entries,
                    .finishing = if (self.finishing) @as(?bool, true) else null,
                }, .{ .emit_null_optional_fields = false }, writer);
                try writer.writeByte('\n');
                try writer.flush();
            },
            .recovery => |recovery| {
                if (std.Io.Dir.cwd().access(io, recovery.pause, .{})) |_| {
                    // Closing the unfinished scan rolls back its transaction.
                    return error.SyncPaused;
                } else |_| {}
                if (recovery.file) |file| {
                    // Keep the length fixed. A reader reaching EOF while the
                    // count gains a digit could append that digit to its old
                    // sample and briefly show a much larger number.
                    var buffer: [32]u8 = undefined;
                    const count = try std.fmt.bufPrint(&buffer, "{s}{d:0>20}", .{ if (recovery.access) "access:" else "", summary.entries });
                    file.writePositionalAll(io, count, 0) catch {};
                }
            },
        }
    }
};

/// A first scan publishes batches. Updates to a saved root stay transactional.
pub fn run(store: Store, io: std.Io, path: []const u8, database_path: []const u8, progress: ?*Progress) !Summary {
    return (try scanRoot(store, io, path, database_path, progress, .upsert, null)).?;
}

/// A queued choice must still be the same selectable volume at scan time.
pub fn runDrive(store: Store, io: std.Io, path: []const u8, id: []const u8, database_path: []const u8, progress: ?*Progress) !Summary {
    var arena = std.heap.ArenaAllocator.init(std.heap.page_allocator);
    defer arena.deinit();
    const mount = volumes.driveAt(try volumes.load(arena.allocator()), path) orelse return error.DriveUnavailable;
    if (!std.mem.eql(u8, id, mount.identity orelse "")) return error.DriveUnavailable;
    return (try scanRoot(store, io, mount.path, database_path, progress, .new_only, mount.identity)) orelse error.AlreadyIndexed;
}

pub fn indexNewRoot(store: Store, io: std.Io, path: []const u8, database_path: []const u8) !?Summary {
    var arena = std.heap.ArenaAllocator.init(std.heap.page_allocator);
    defer arena.deinit();
    for (try volumes.load(arena.allocator())) |mount| {
        if (volumes.autoIndexable(mount) and std.mem.eql(u8, path, mount.path)) {
            return scanRoot(store, io, path, database_path, null, .new_only, mount.identity);
        }
    }
    return error.DriveUnavailable;
}

pub fn reindex(store: Store, io: std.Io, indexed: Store.Root, path: []const u8, database_path: []const u8, progress: ?*Progress) !Summary {
    const summary = scanRoot(store, io, path, database_path, progress, .{ .existing = indexed.id }, indexed.identity) catch |err| switch (err) {
        error.FileNotFound, error.NotDir, error.NoDevice, error.NetworkNotFound => return error.LocationUnavailable,
        else => return err,
    };
    return summary orelse error.RootNotFound;
}

pub fn availablePath(allocator: std.mem.Allocator, indexed: Store.Root) ![:0]const u8 {
    if (indexed.identity) |identity| {
        const mount = volumes.matchingDrive(try volumes.load(allocator), identity, indexed.path) orelse return error.LocationUnavailable;
        return mount.path;
    }
    if (volumes.looksLikeDrive(indexed.path)) {
        if (volumes.driveAt(try volumes.load(allocator), indexed.path) == null) return error.LocationUnavailable;
    }
    return indexed.path;
}

fn scanRoot(store: Store, io: std.Io, path: []const u8, database_path: []const u8, progress: ?*Progress, mode: Store.ScanMode, expected: ?[]const u8) !?Summary {
    const lock = (try lockScan(io, database_path)) orelse return error.IndexBusy;
    defer lock.close(io);
    try discardWhileLocked(store, io, database_path);
    errdefer discardWhileLocked(store, io, database_path) catch |err| {
        std.log.warn("Could not discard the interrupted first scan: {s}", .{@errorName(err)});
    };

    const root = try std.Io.Dir.cwd().openDir(io, path, .{ .iterate = true, .follow_symlinks = false });
    defer root.close(io);
    if ((try root.stat(io)).kind != .directory) return error.NotDir;

    var buffer: [std.Io.Dir.max_path_bytes + 1]u8 = undefined;
    const path_length = try root.realPath(io, buffer[0..std.Io.Dir.max_path_bytes]);
    buffer[path_length] = 0;
    const root_path = buffer[0..path_length :0];
    const summary = try reconcile(store, io, root_path, root, database_path, progress, mode, expected, null, Checkpoint.capture(root_path));
    if (summary != null) revision.publish(io, database_path);
    return summary;
}

pub fn lockScan(io: std.Io, database_path: []const u8) !?std.Io.File {
    var buffer: [std.Io.Dir.max_path_bytes + ".scan-lock".len]u8 = undefined;
    const lock_path = try std.fmt.bufPrint(&buffer, "{s}.scan-lock", .{database_path});
    const file = try std.Io.Dir.cwd().createFile(io, lock_path, .{ .truncate = false, .read = true });
    errdefer file.close(io);
    if (try file.tryLock(io, .exclusive)) return file;
    file.close(io);
    return null;
}

pub fn discardInterrupted(store: Store, io: std.Io, database_path: []const u8) !void {
    const lock = (try lockScan(io, database_path)) orelse return;
    defer lock.close(io);
    try discardWhileLocked(store, io, database_path);
}

pub fn cleanupInterruptedAtStartup(io: std.Io, database_path: [:0]const u8) !void {
    const lock = (try lockScan(io, database_path)) orelse return error.IndexBusy;
    defer lock.close(io);
    {
        const reader = try Store.openWithBusyTimeout(database_path, false, 0);
        defer reader.close();
        if (!try reader.needsStartupWrite()) return;
    }

    const writer = try Store.openWithBusyTimeout(database_path, true, 0);
    defer writer.close();
    _ = try writer.discardInterrupted();
    revision.publish(io, database_path);
}

fn discardWhileLocked(store: Store, io: std.Io, database_path: []const u8) !void {
    if (try store.discardInterrupted()) revision.publish(io, database_path);
}

pub fn reconcileChanges(store: Store, io: std.Io, indexed: Store.Root, database_path: []const u8, changes: ?[]const Change, checkpoint: ?Checkpoint, progress: ?*Progress) !Summary {
    const root = try std.Io.Dir.cwd().openDir(io, indexed.path, .{ .iterate = true, .follow_symlinks = false });
    defer root.close(io);
    if ((try root.stat(io)).kind != .directory) return error.NotDir;
    return (try reconcile(store, io, indexed.path, root, database_path, progress, .{ .existing = indexed.id }, indexed.identity, changes, checkpoint)) orelse error.RootNotFound;
}

// A manual rescan can supply the long spelling of a root saved by an older
// engine. Match only a proven expansion, never a case-folded guess or a drive.
fn previousAlias(store: Store, allocator: std.mem.Allocator, path: []const u8) !?[]const u8 {
    for (try store.loadRoots(allocator)) |saved| {
        if (saved.identity != null or saved.path.len < 2 or path.len < 2 or
            !std.mem.eql(u8, saved.path[0..2], path[0..2])) continue;
        const expanded = try volumes.expandShortPath(allocator, saved.path) orelse continue;
        if (std.mem.eql(u8, path, expanded)) return saved.path;
    }
    return null;
}

fn reconcile(store: Store, io: std.Io, original_path: []const u8, root: std.Io.Dir, database_path: []const u8, progress: ?*Progress, mode: Store.ScanMode, expected: ?[]const u8, changes: ?[]const Change, checkpoint: ?Checkpoint) !?Summary {
    var allocator = std.heap.ArenaAllocator.init(std.heap.page_allocator);
    defer allocator.deinit();
    const root_path = try volumes.longPath(allocator.allocator(), original_path);
    var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    var database_directory_buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    const database_directory = try std.Io.Dir.cwd().openDir(io, std.fs.path.dirname(database_path) orelse ".", .{});
    defer database_directory.close(io);
    const database_directory_length = try database_directory.realPath(io, &database_directory_buffer);
    const database: DatabaseFiles = .{
        .directory = try volumes.longPath(allocator.allocator(), database_directory_buffer[0..database_directory_length]),
        .name = std.fs.path.basename(database_path),
    };
    var misses: access.Misses = .{};
    defer misses.deinit();
    var walk: ScanPath = .{
        .allocator = allocator.allocator(),
        .misses = &misses,
        .root = root_path,
        .mounts = if (@import("builtin").os.tag == .macos or expected != null or volumes.looksLikeDrive(root_path)) try volumes.load(allocator.allocator()) else &.{},
        .progress = progress,
        .database_path = database_path,
    };
    if (trash_locations.contains(root_path, walk.mounts)) return error.TrashLocation;
    try walk.path.appendSlice(walk.allocator, root_path);
    const mount = volumes.driveAt(walk.mounts, root_path);
    const identity = if (mount) |drive| drive.identity else null;
    if ((mode == .new_only or (mode == .existing and volumes.looksLikeDrive(root_path))) and mount == null) return error.LocationUnavailable;
    if (expected) |id| {
        if (identity == null or !std.mem.eql(u8, identity.?, id)) return error.LocationUnavailable;
    }
    const saved_identity = if (mode == .existing) expected else identity;
    const drive_scan = windows and changes == null and root_path.len == 3 and volumes.looksLikeDrive(root_path);
    const retry_access = if (progress) |p| p.output == .recovery and p.output.recovery.access else false;
    // Permission retries are disjoint subtree walks. As on a reindex, keep
    // unchanged rows in place instead of rewriting their generations.
    const walk_once = changes == null or retry_access;
    // Reuse index pages across batches. Sync keeps this connection open
    // after recovery, so release the scan cache once its statements close.
    const scan_settings: ?[:0]const u8 = if (drive_scan)
        "PRAGMA cache_size=-196608; PRAGMA wal_autocheckpoint=65536;"
    else if (macos and walk_once)
        "PRAGMA cache_size=-49152; PRAGMA wal_autocheckpoint=16384;"
    else if (windows and changes == null and mode == .upsert)
        "PRAGMA cache_size=-8192; PRAGMA wal_autocheckpoint=16384;"
    else
        null;
    defer if (scan_settings != null) store.exec("PRAGMA cache_size=-2000; PRAGMA wal_autocheckpoint=1000; PRAGMA shrink_memory;") catch {};
    if (scan_settings) |settings| try store.exec(settings);
    const alias = if (windows and mode == .upsert and saved_identity == null)
        try previousAlias(store, walk.allocator, root_path)
    else
        null;
    const key = if (mode == .existing) original_path else root_path;
    var scan = (try store.beginScan(key, saved_identity, mode, walk_once, alias)) orelse return null;
    defer scan.close();
    var stats: Store.ScanStats = undefined;
    if (diagnostics) {
        stats = .init(io, store);
        scan.stats = &stats;
    }

    var summary: Summary = .{ .rootId = scan.root_id };
    if (progress) |reporter| {
        if (reporter.output == .stream and !scan.initializing and changes == null)
            reporter.previous_entries = try store.previousEntries(scan.root_id);
        try reporter.report(io, summary, true);
    }
    if (changes) |batch| {
        var remaining = batch;
        while (remaining.len != 0) {
            const first = remaining[0];
            const parent = std.fs.path.dirname(first.path) orelse "";
            var count: usize = 1;
            // A root listing is a separate operation, never a named child.
            if (first.path.len > 0) {
                while (count < remaining.len and remaining[count].path.len > 0 and
                    std.mem.eql(u8, parent, std.fs.path.dirname(remaining[count].path) orelse "")) count += 1;
            }
            const update: Update = if (count == 1)
                .{ .path = first.path, .mode = first.mode }
            else
                .{ .path = parent, .mode = .entry, .children = remaining[0..count] };
            try applyChange(&scan, io, root, null, update, &summary, 0, database, pathEqual(root_path, database.directory), &walk);
            remaining = remaining[count..];
        }
    } else {
        trace.log("scan", "walk root={d} scope=\"\"", .{scan.root_id});
        const current_path_length = try root.realPath(io, &buffer);
        const start = std.Io.Clock.awake.now(io);
        if (windows and drive_scan and scan.initializing and !disable_mft)
            walk.snapshot = Directory.jffi_mft_open(root.handle, root_path[0]);
        defer if (windows) {
            if (walk.snapshot) |snapshot| Directory.jffi_mft_close(snapshot);
        };
        const folder = if (windows and walk.snapshot != null) Directory.jffi_mft_root(walk.snapshot.?) else null;
        if (diagnostics) std.debug.print("scanner={s} prepare_ms={d}\n", .{ if (folder != null) "mft" else "directory", @divTrunc(std.Io.Clock.awake.now(io).toNanoseconds() - start.toNanoseconds(), std.time.ns_per_ms) });
        const includes_db = pathEqual(try volumes.longPath(walk.allocator, buffer[0..current_path_length]), database.directory);
        const parallel = folder == null and !disable_pipeline and !trace.files and
            try Pipeline.run(&scan, io, root, &summary, database, includes_db, &walk);
        if (!parallel) try visitFolder(&scan, io, root, null, &summary, 0, database, includes_db, &walk, true, folder);
        if (diagnostics) std.debug.print("pipeline={}\n", .{parallel});
        if (diagnostics) std.debug.print("mft_entries={d} directory_entries={d}\n", .{ walk.cached_entries, summary.entries - walk.cached_entries });
    }
    if (saved_identity) |id| {
        const current_mount = volumes.driveAt(try volumes.load(allocator.allocator()), root_path) orelse return error.LocationUnavailable;
        if (current_mount.identity == null or !std.mem.eql(u8, current_mount.identity.?, id)) return error.LocationUnavailable;
    }
    if (progress) |reporter| {
        reporter.finishing = true;
        try reporter.report(io, summary, true);
    }
    if (macos) {
        // A pause, failed walk or lost permission rolls back the queue and
        // the search results together. A partial retry must never advance
        // the journal past unrelated changes that arrived during the walk.
        if (retry_access and access.check() != .available) return error.AccessChanged;
        try store.saveAccessRetries(scan.root_id, &misses, walk_once);
    }
    if (checkpoint != null or changes == null) try store.saveCheckpoint(scan.root_id, key, checkpoint);
    try scan.commit();
    if (scan.stats) |totals| totals.report(store);
    trace.log("scan", "metadata entries from bulk reads={d}", .{walk.bulk_entries});
    trace.log("sqlite", "commit root={d} entries={d} skipped={d}", .{ summary.rootId, summary.entries, summary.skipped });
    return summary;
}

const ScanPath = struct {
    allocator: std.mem.Allocator,
    misses: *access.Misses,
    root: []const u8,
    mounts: []const volumes.Mount,
    progress: ?*Progress,
    database_path: []const u8,
    bulk_entries: usize = 0,
    snapshot: ?*Directory.Snapshot = null,
    cached_entries: usize = 0,
    published: usize = 0,
    last_batch: i96 = 0,
    path: std.ArrayList(u8) = .empty,
    refreshed: std.AutoHashMapUnmanaged(i64, void) = .empty,

    fn append(self: *ScanPath, name: []const u8) !void {
        if (self.path.items[self.path.items.len - 1] != std.fs.path.sep) try self.path.append(self.allocator, std.fs.path.sep);
        try self.path.appendSlice(self.allocator, name);
    }

    fn crossesMount(self: *const ScanPath) bool {
        return volumes.mountedInside(self.mounts, self.root, self.path.items);
    }

    fn denied(self: *const ScanPath, io: std.Io, name: ?[]const u8) !void {
        if (!macos) return;
        const relative = std.mem.trimStart(u8, self.path.items[self.root.len..], "/");
        try self.misses.record(io, relative, name);
    }

    fn publishBatch(self: *ScanPath, io: std.Io, scan: *Store.Scan, summary: Summary) !void {
        if (!scan.initializing) return;
        const buffered = summary.entries - self.published;
        if (buffered < 128 or buffered % 128 != 0) return;
        const now = std.Io.Clock.awake.now(io).toNanoseconds();
        const first_batch = self.published == 0;
        const drive = windows and self.root.len == 3 and volumes.looksLikeDrive(self.root);
        const large_scan = drive and self.published >= 2048;
        const folder = macos or (windows and !drive);
        // Publish the first 128 entries immediately. On a fast drive, group
        // more inserts before rewriting the same filename and extension
        // index pages. Keep the collection deadline for slower volumes.
        const limit: usize = if (large_scan) 131072 else if (folder) 16384 else 2048;
        const interval: i96 = if (large_scan) 2 * std.time.ns_per_s else if (macos) std.time.ns_per_s / 2 else std.time.ns_per_s / 4;
        if (!first_batch and buffered < limit and now - self.last_batch < interval) return;
        try scan.checkpoint();
        trace.log("sqlite", "checkpoint root={d} published={d} batch={d}", .{ summary.rootId, summary.entries, buffered });
        self.published = summary.entries;
        self.last_batch = std.Io.Clock.awake.now(io).toNanoseconds();
        revision.publish(io, self.database_path);
        if (first_batch) {
            if (self.progress) |reporter| try reporter.report(io, summary, true);
        }
    }
};

pub const DatabaseFiles = struct {
    directory: []const u8,
    name: []const u8,

    fn contains(self: DatabaseFiles, name: []const u8) bool {
        if (pathEqual(self.name, "index.sqlite") and (pathEqual(name, "config.json") or
            pathEqual(name, "gpui-layout.json") or pathEqual(name, "gpui-session.json") or
            std.mem.startsWith(u8, name, ".jffi-config-") or std.mem.startsWith(u8, name, ".phlr-config-"))) return true;
        if (name.len < self.name.len or !pathEqual(name[0..self.name.len], self.name)) return false;
        const suffix = name[self.name.len..];
        return suffix.len == 0 or std.mem.eql(u8, suffix, "-wal") or
            std.mem.eql(u8, suffix, "-shm") or std.mem.eql(u8, suffix, "-journal") or
            std.mem.eql(u8, suffix, ".sync-lock") or std.mem.eql(u8, suffix, ".sync-paused") or
            std.mem.eql(u8, suffix, ".sync-checking") or std.mem.eql(u8, suffix, ".sync-limited") or
            std.mem.eql(u8, suffix, ".sync-revision") or std.mem.eql(u8, suffix, ".sync-log") or
            std.mem.eql(u8, suffix, ".auto-index-drives") or std.mem.eql(u8, suffix, ".manual-index-drives") or
            std.mem.eql(u8, suffix, ".scan-lock");
    }

    pub fn containsPath(self: DatabaseFiles, path: []const u8) bool {
        return pathEqual(std.fs.path.dirname(path) orelse return false, self.directory) and self.contains(std.fs.path.basename(path));
    }

    fn isDirectory(self: DatabaseFiles, io: std.Io, allocator: std.mem.Allocator, dir: std.Io.Dir, basename: []const u8) !bool {
        if (!pathEqual(basename, std.fs.path.basename(self.directory))) return false;
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        const length = try dir.realPath(io, &buffer);
        return pathEqual(try volumes.longPath(allocator, buffer[0..length]), self.directory);
    }
};

fn pathEqual(a: []const u8, b: []const u8) bool {
    return if (@import("builtin").os.tag == .windows) std.ascii.eqlIgnoreCase(a, b) else std.mem.eql(u8, a, b);
}

fn visit(scan: *Store.Scan, io: std.Io, directory: std.Io.Dir, parent: ?i64, summary: *Summary, depth: usize, database: DatabaseFiles, is_database_directory: bool, walk: *ScanPath, recurse: bool) anyerror!void {
    try Directory.rewind(directory);
    return visitFolder(scan, io, directory, parent, summary, depth, database, is_database_directory, walk, recurse, null);
}

// Cached recursion retains the root handle. Reopen a missing subtree one
// component at a time so a concurrent junction replacement cannot redirect it.
fn openRelative(io: std.Io, root: std.Io.Dir, relative: []const u8) !std.Io.Dir {
    var parts = std.mem.tokenizeScalar(u8, relative, '\\');
    var current: ?std.Io.Dir = null;
    errdefer if (current) |dir| dir.close(io);
    while (parts.next()) |name| {
        const next = try (current orelse root).openDir(io, name, .{ .iterate = true, .follow_symlinks = false });
        if (current) |dir| dir.close(io);
        current = next;
    }
    return current orelse error.NotDir;
}

// Readers claim distinct root entries, then walk each subtree depth-first.
// Only the consumer touches SQLite. Each reader has its own parent stack
// since batches from different subtrees can arrive in any order.
const Pipeline = struct {
    const max_readers = if (windows) 8 else 4;
    const max_slots = 512;
    const Queue = std.Io.Queue(*Batch);
    const Shared = struct {
        free: Queue,
        ready: std.Io.Queue(?*Batch),
        root: Directory,
        mutex: std.Io.Mutex = .init,
        status: enum { reading, complete, failed } = .reading,
        reindex: bool,
    };
    // Keep names in one contiguous buffer. Only the file type (a string
    // literal) survives by reference. In particular, never queue a slice
    // into the reader's directory buffer, which is reused on the next read.
    const Row = struct {
        size: ?i64 = null,
        modified_ms: ?i64 = null,
        file_type: ?[]const u8 = null,
        category: file_types.Category = .other,
        start: u16 = 0,
        len: u16 = 0,
        extension_len: u16 = 0,
        depth: u8,
        // A null kind closes a fully enumerated directory on this reader.
        kind: ?std.Io.File.Kind = null,

        fn unpack(self: *const Row, names: []const u8) ?Store.Entry {
            const kind = self.kind orelse return null;
            const name = names[self.start..][0..self.len];
            return .{
                .name = name,
                .kind = kind,
                .size = self.size,
                .modified_ms = self.modified_ms,
                .classification = .{
                    .extension = if (self.extension_len == 0) null else name[name.len - self.extension_len ..],
                    .file_type = self.file_type,
                    .category = self.category,
                },
            };
        }
    };
    const Batch = struct {
        rows: [512]Row,
        names: [32768]u8,
        count: usize,
        used: usize,
        skipped: usize,
        reader: usize,
    };

    shared: *Shared,
    reader: usize,
    buffers: Directory.Pool = .empty,
    root_name: [std.Io.Dir.max_name_bytes]u8 = undefined,
    bulk_entries: usize = 0,
    reported_skips: usize = 0,
    current: ?*Batch = null,
    failure: ?anyerror = null,
    totals: Summary,

    fn nextRoot(self: *Pipeline, io: std.Io) !?Directory.Entry {
        const shared = self.shared;
        shared.mutex.lockUncancelable(io);
        defer shared.mutex.unlock(io);
        if (shared.status != .reading) return null;
        errdefer shared.status = .failed;
        var entry = try shared.root.next(io) orelse {
            shared.status = .complete;
            return null;
        };
        // The next reader can immediately overwrite the iterator buffer.
        if (entry.name.len > self.root_name.len) return error.NameTooLong;
        const name = self.root_name[0..entry.name.len];
        @memcpy(name, entry.name);
        entry.name = name;
        return entry;
    }

    fn send(self: *Pipeline, io: std.Io) !void {
        const batch = self.current orelse return;
        batch.reader = self.reader;
        batch.skipped = self.totals.skipped - self.reported_skips;
        self.reported_skips = self.totals.skipped;
        try self.shared.ready.putOneUncancelable(io, batch);
        self.current = null;
    }

    fn append(self: *Pipeline, io: std.Io, depth: usize, item: ?Store.Entry) !void {
        if (self.current) |batch| {
            const len = if (item) |entry| entry.name.len else 0;
            if (batch.count == batch.rows.len or batch.used + len > batch.names.len)
                try self.send(io);
        }
        if (self.current == null) {
            const batch = try self.shared.free.getOneUncancelable(io);
            batch.count = 0;
            batch.used = 0;
            self.current = batch;
        }
        const batch = self.current.?;
        const row = &batch.rows[batch.count];
        batch.count += 1;
        const entry = item orelse {
            row.* = .{ .depth = @intCast(depth) };
            return;
        };
        const info: file_types.Classification = if (entry.kind == .file) file_types.classify(entry.name) else .{};
        row.* = .{
            .depth = @intCast(depth),
            .start = @intCast(batch.used),
            .len = @intCast(entry.name.len),
            .kind = entry.kind,
            .size = entry.size,
            .modified_ms = entry.modified_ms,
            .category = info.category,
            .file_type = info.file_type,
            .extension_len = if (info.extension) |ext| @intCast(ext.len) else 0,
        };
        const name = batch.names[batch.used..][0..entry.name.len];
        @memcpy(name, entry.name);
        batch.used += name.len;
        self.totals.entries += 1;
        if (self.totals.entries == 128) try self.send(io);
    }

    fn produce(self: *Pipeline, io: std.Io, root: std.Io.Dir, database: DatabaseFiles, includes_db: bool, base: ScanPath) void {
        defer self.shared.ready.putOneUncancelable(io, null) catch {};
        defer self.buffers.deinit(std.heap.c_allocator);
        var arena = std.heap.ArenaAllocator.init(std.heap.page_allocator);
        defer arena.deinit();
        var walk = base;
        walk.progress = null;
        walk.allocator = arena.allocator();
        walk.path = .empty;
        walk.path.appendSlice(walk.allocator, walk.root) catch |err| {
            self.failure = err;
            return;
        };
        visitFolder(self, io, root, null, &self.totals, 0, database, includes_db, &walk, true, null) catch |err| {
            self.failure = err;
            return;
        };
        self.bulk_entries = walk.bulk_entries;
        self.send(io) catch |err| {
            self.failure = err;
        };
    }

    fn run(scan: *Store.Scan, io: std.Io, root: std.Io.Dir, summary: *Summary, database: DatabaseFiles, includes_db: bool, walk: *ScanPath) !bool {
        const drive = windows and volumes.looksLikeDrive(walk.root);
        const slots: usize = if (!drive) 16 else if (scan.initializing) max_slots else 64;
        const batches = std.heap.page_allocator.alloc(Batch, slots) catch return false;
        defer std.heap.page_allocator.free(batches);
        var empty: [max_slots]*Batch = undefined;
        var full: [max_slots]?*Batch = undefined;
        var shared: Shared = .{
            .free = .init(empty[0..slots]),
            .ready = .init(full[0..slots]),
            .root = Directory.init(root),
            .reindex = !scan.initializing,
        };
        defer shared.root.deinit();
        for (batches) |*batch| try shared.free.putOneUncancelable(io, batch);
        var pipes: [max_readers]Pipeline = undefined;
        var threads: [max_readers]std.Thread = undefined;
        // A Windows reindex of a broad tree spends most of its time opening
        // directories. Flat folders and first scans are writer-bound.
        // On local APFS two readers cover directory-open latency while the
        // writer commits the previous batch. Keep single-owner SQLite writes.
        const wanted: usize = if (reader_count > 0)
            @min(reader_count, max_readers)
        else if (drive)
            4
        else if (windows and shared.reindex and Directory.localDisk(root))
            try scan.subtreeReaders(max_readers)
        else if (macos and jffi_local_apfs(root.handle))
            2
        else
            1;
        var count: usize = 0;
        while (count < wanted) : (count += 1) {
            pipes[count] = .{ .shared = &shared, .reader = count, .totals = summary.* };
            threads[count] = std.Thread.spawn(.{}, produce, .{ &pipes[count], io, root, database, includes_db, walk.* }) catch break;
        }
        if (count == 0) return false;
        var wait_ns: i96 = 0;
        {
            // Wake the producer on writer failure before releasing its buffers.
            defer for (threads[0..count]) |thread| thread.join();
            defer shared.free.close(io);
            defer shared.ready.close(io);
            var stacks: [max_readers][256]i64 = undefined;
            var remaining = count;
            while (remaining > 0) {
                const start = if (diagnostics) std.Io.Clock.awake.now(io).toNanoseconds() else 0;
                const batch = try shared.ready.getOneUncancelable(io) orelse {
                    remaining -= 1;
                    continue;
                };
                if (diagnostics) wait_ns += std.Io.Clock.awake.now(io).toNanoseconds() - start;
                summary.skipped += batch.skipped;
                const parents = &stacks[batch.reader];
                for (batch.rows[0..batch.count]) |*row| {
                    const parent = if (row.depth == 0) null else parents[row.depth - 1];
                    const entry = row.unpack(batch.names[0..batch.used]) orelse {
                        try scan.pruneChildren(parent);
                        continue;
                    };
                    parents[row.depth] = try scan.record(parent, entry);
                    summary.entries += 1;
                    try walk.publishBatch(io, scan, summary.*);
                    if (walk.progress) |reporter| try reporter.report(io, summary.*, false);
                }
                try shared.free.putOneUncancelable(io, batch);
            }
        }
        for (pipes[0..count]) |pipe| {
            if (pipe.failure) |err| return err;
            summary.skipped += pipe.totals.skipped - pipe.reported_skips;
            walk.bulk_entries += pipe.bulk_entries;
        }
        // All readers contribute to the root. Prune it only after joining them
        // and only if its shared iterator actually reached the end.
        if (shared.reindex and shared.status == .complete) try scan.pruneChildren(null);
        if (diagnostics) std.debug.print("writer_wait_ms={d} queue_bytes={d} readers={d}\n", .{ @divTrunc(wait_ns, std.time.ns_per_ms), slots * @sizeOf(Batch), count });
        return true;
    }
};

fn visitFolder(scan: anytype, io: std.Io, directory: std.Io.Dir, parent: ?i64, summary: *Summary, depth: usize, database: DatabaseFiles, is_database_directory: bool, walk: *ScanPath, recurse: bool, folder: ?*Directory.Folder) anyerror!void {
    const queued = @TypeOf(scan) == *Pipeline;
    // Each level holds an open directory handle and an iterator buffer.
    if (depth >= 256) {
        summary.skipped += 1;
        return;
    }

    var iterator = Directory.initPooled(directory, if (queued) &scan.buffers else null);
    defer iterator.deinit();
    var cached: Directory.Cached = undefined;
    if (windows and folder != null) cached = .{ .snapshot = walk.snapshot.?, .folder = folder.? };
    while (true) {
        if (walk.progress) |reporter| try reporter.report(io, summary.*, false);
        const entry = (if (windows and folder != null) cached.next() else (if (queued and depth == 0) scan.nextRoot(io) else iterator.next(io)) catch |err| switch (err) {
            error.AccessDenied, error.PermissionDenied => {
                try walk.denied(io, null);
                summary.skipped += 1;
                return;
            },
            else => return err,
        }) orelse break;
        if (std.mem.eql(u8, entry.name, ".") or std.mem.eql(u8, entry.name, "..")) continue;
        if (is_database_directory and database.contains(entry.name)) continue;
        if (trash_locations.isTrash(walk.path.items, entry.name, walk.mounts)) continue;

        if (entry.metadata != null) walk.bulk_entries += 1;
        if (folder != null) walk.cached_entries += 1;
        // NTFS parent listings can have stale directory timestamps. Use the
        // handle needed for recursion to read the current timestamp as well.
        // A non-listable directory may still permit the usual metadata probe.
        var opened: ?std.Io.Dir = null;
        defer if (opened) |dir| dir.close(io);
        if (windows and recurse and entry.kind == .directory and entry.metadata == null) {
            opened = directory.openDir(io, entry.name, .{ .iterate = true, .follow_symlinks = false }) catch |err| switch (err) {
                error.AccessDenied, error.PermissionDenied, error.FileNotFound, error.NotDir, error.SymLinkLoop => null,
                else => return err,
            };
        }
        const metadata: ?Directory.Metadata = entry.metadata orelse metadataFor(io, directory, entry.name, opened) catch |err| switch (err) {
            error.FileNotFound => {
                summary.skipped += 1;
                continue;
            },
            error.AccessDenied, error.PermissionDenied => denied: {
                try walk.denied(io, entry.name);
                break :denied null;
            },
            error.FileBusy => null,
            else => return err,
        };
        if (metadata == null) summary.skipped += 1;
        const kind = if (metadata) |value| value.kind else entry.kind;
        const path_length = walk.path.items.len;
        defer walk.path.shrinkRetainingCapacity(path_length);
        if (kind == .directory) {
            try walk.append(entry.name);
            if (walk.crossesMount()) continue;
        }
        const visit_children = kind == .directory and (queued or recurse or (try scan.findDirectory(parent, entry.name)) == null);
        const record: Store.Entry = .{
            .name = entry.name,
            .kind = kind,
            .size = if (metadata) |value| value.size else null,
            .modified_ms = if (metadata) |value| value.modified_ms else null,
            .classification = if (!queued and kind == .file) file_types.classify(entry.name) else .{},
        };
        const id = if (queued) blk: {
            try scan.append(io, depth, record);
            break :blk null;
        } else try scan.record(parent, record);
        if (!queued and trace.files) trace.log("scan.file", "record root={d} id={d} kind={s} parent={f} name={f}", .{
            summary.rootId, id, @tagName(kind), std.json.fmt(walk.path.items[0..path_length], .{}), std.json.fmt(entry.name, .{}),
        });
        if (!queued) {
            summary.entries += 1;
            try walk.publishBatch(io, scan, summary.*);
        }

        if (visit_children) {
            if (windows and entry.child != null) {
                try visitFolder(scan, io, directory, id, summary, depth + 1, database, pathEqual(walk.path.items, database.directory), walk, true, entry.child);
                continue;
            }
            const child = opened orelse (if (windows and folder != null)
                openRelative(io, directory, walk.path.items[walk.root.len..])
            else
                directory.openDir(io, entry.name, .{ .iterate = true, .follow_symlinks = false })) catch |err| switch (err) {
                error.AccessDenied, error.PermissionDenied, error.FileNotFound, error.NotDir, error.SymLinkLoop => {
                    if (err == error.AccessDenied or err == error.PermissionDenied) try walk.denied(io, null);
                    summary.skipped += 1;
                    continue;
                },
                else => return err,
            };
            defer if (opened == null) child.close(io);
            try visitFolder(scan, io, child, id, summary, depth + 1, database, try database.isDirectory(io, walk.allocator, child, entry.name), walk, true, null);
        }
    }
    // Early returns for inaccessible or over-depth directories deliberately
    // preserve their previous contents during a full reindex.
    if (queued) {
        if (depth != 0 and scan.shared.reindex) try scan.append(io, depth, null);
    } else if (!scan.initializing) try scan.pruneChildren(parent);
}

// A burst in one folder can share a directory handle and read metadata in
// bulk. Keep only the requested names. Stop early in very wide folders and
// use ordinary targeted lookups for names we haven't reached.
fn prefetch(io: std.Io, directory: std.Io.Dir, changes: []const Change, allocator: std.mem.Allocator) ![]Hint {
    const hints = try allocator.alloc(Hint, changes.len);
    @memset(hints, .single);
    var pending: std.StringHashMapUnmanaged(usize) = .empty;
    try pending.ensureTotalCapacity(allocator, @intCast(changes.len));
    for (changes, 0..) |change, i| pending.putAssumeCapacity(std.fs.path.basename(change.path), i);
    try Directory.rewind(directory);
    var listing = Directory.init(directory);
    defer listing.deinit();
    for (0..changes.len * 64) |_| {
        const entry = (try listing.next(io)) orelse {
            var missing = pending.valueIterator();
            // A removal can drop the exact stored name. Added and modified
            // names may be short aliases, so resolve any misses individually.
            while (missing.next()) |i| {
                if (changes[i.*].mode == .file_name) hints[i.*] = .missing;
            }
            break;
        };
        if (pending.fetchRemove(entry.name)) |item| {
            hints[item.value] = .{ .found = entry.metadata };
            if (pending.count() == 0) break;
        }
    }
    return hints;
}

fn applyChange(scan: *Store.Scan, io: std.Io, directory: std.Io.Dir, parent: ?i64, change: Update, summary: *Summary, depth: usize, database: DatabaseFiles, is_database_directory: bool, walk: *ScanPath) anyerror!void {
    if (depth >= 256) {
        summary.skipped += 1;
        return;
    }
    if (change.path.len == 0) {
        if (change.children.len != 0) {
            const hints = if (change.children.len >= 32)
                prefetch(io, directory, change.children, walk.allocator) catch null
            else
                null;
            for (change.children, 0..) |child, i| {
                try applyChange(scan, io, directory, parent, .{
                    .path = std.fs.path.basename(child.path),
                    .mode = child.mode,
                    .hint = if (hints) |entries| entries[i] else .single,
                }, summary, depth, database, is_database_directory, walk);
            }
            return;
        }
        if (change.mode == .listing or change.mode == .subtree) {
            try visit(scan, io, directory, parent, summary, depth, database, is_database_directory, walk, change.mode == .subtree);
        }
        return;
    }

    const name, const tail = std.mem.cutScalar(u8, change.path, std.fs.path.sep) orelse .{ change.path, "" };
    if (name.len == 0 or std.mem.eql(u8, name, ".") or std.mem.eql(u8, name, "..")) return error.InvalidScope;
    if (is_database_directory and database.contains(name)) return;
    if (trash_locations.isTrash(walk.path.items, name, walk.mounts)) {
        if (try scan.removeEntry(parent, name)) summary.entries += 1;
        return;
    }
    const previous_length = walk.path.items.len;
    defer walk.path.shrinkRetainingCapacity(previous_length);
    try walk.append(name);
    if (walk.crossesMount()) return;

    // A descendant notification may still use the old spelling after a
    // case-only directory rename. Never recreate a missing ancestor from
    // a case-insensitive stat. Existing ancestors just need their saved ID.
    const descend = tail.len != 0 or change.children.len != 0;
    const ancestor = if (windows and descend) try scan.findDirectory(parent, name) else null;
    const named = windows and ancestor == null;
    const from_listing = if (named) change.hint.metadata(io, directory, name) catch |err| {
        if (err == error.NameMissing) {
            if (try scan.removeEntry(parent, name)) {
                summary.entries += 1;
                return;
            }
            // If the batch itself introduced the missing name (e.g. a
            // temporary file immediately renamed over its target), a short
            // alias for a previously indexed file isn't being removed.
            if (descend or change.mode == .entry or change.mode == .created) return;
            // An 8.3 alias is at most twelve characters including the dot.
            if (name.len > 12 and (std.unicode.utf8CountCodepoints(name) catch 0) > 12) return;
        }
        // A short alias, case-only rename, unknown deletion or unsupported
        // filter needs the actual directory spelling. List at most once per
        // parent in this batch, including bursts of short-lived temp files.
        if ((try walk.refreshed.getOrPut(walk.allocator, parent orelse 0)).found_existing) return;
        walk.path.shrinkRetainingCapacity(previous_length);
        return visit(scan, io, directory, parent, summary, depth, database, is_database_directory, walk, false);
    } else if (macos and change.hint == .found) change.hint.found else null;
    const metadata = from_listing orelse metadataFor(io, directory, name, null) catch |err| switch (err) {
        error.FileNotFound, error.NotDir => {
            if (try scan.removeEntry(parent, name)) summary.entries += 1;
            return;
        },
        error.AccessDenied, error.PermissionDenied, error.FileBusy => {
            if (err != error.FileBusy) try walk.denied(io, null);
            summary.skipped += 1;
            return;
        },
        else => return err,
    };
    if (tail.len == 0 and change.mode == .file_name and from_listing == null and !Directory.matchesName(directory, name)) {
        // A case-only rename can leave both event paths resolving to the
        // same file. Use the actual directory spelling and prune stale names.
        walk.path.shrinkRetainingCapacity(previous_length);
        return visit(scan, io, directory, parent, summary, depth, database, is_database_directory, walk, false);
    }
    const saved_dir = if (metadata.kind != .directory) null else if (windows and descend)
        ancestor
    else
        try scan.findDirectory(parent, name);
    if (change.mode == .moved_directory and saved_dir == null) return;

    // Directory events also queue a parent listing. Existing ancestors only
    // need a lookup when walking down to the changed entry.
    const id = if (descend and saved_dir != null) saved_dir.? else record: {
        const id = try scan.record(parent, .{
            .name = name,
            .kind = metadata.kind,
            .size = metadata.size,
            .modified_ms = metadata.modified_ms,
            .classification = if (metadata.kind == .file) file_types.classify(name) else .{},
        });
        summary.entries += 1;
        break :record id;
    };
    if (metadata.kind != .directory) return;
    if (!descend and saved_dir != null and change.mode == .entry) return;

    const child = directory.openDir(io, name, .{ .iterate = true, .follow_symlinks = false }) catch |err| switch (err) {
        error.FileNotFound, error.NotDir, error.SymLinkLoop, error.AccessDenied, error.PermissionDenied => {
            if (err == error.AccessDenied or err == error.PermissionDenied) try walk.denied(io, null);
            summary.skipped += 1;
            return;
        },
        else => return err,
    };
    defer child.close(io);
    const child_is_database = try database.isDirectory(io, walk.allocator, child, name);
    if (saved_dir == null or !descend) {
        try visit(scan, io, child, id, summary, depth + 1, database, child_is_database, walk, saved_dir == null or change.mode != .listing);
    } else {
        try applyChange(scan, io, child, id, .{ .path = tail, .mode = change.mode, .children = change.children }, summary, depth + 1, database, child_is_database, walk);
    }
}

fn metadataFor(io: std.Io, directory: std.Io.Dir, name: []const u8, opened: ?std.Io.Dir) !Directory.Metadata {
    const stat = if (opened) |dir| try dir.stat(io) else try directory.statFile(io, name, .{ .follow_symlinks = false });
    return .{
        .kind = stat.kind,
        .size = if (stat.kind == .file) std.math.cast(i64, stat.size) else null,
        .modified_ms = std.math.cast(i64, @divFloor(stat.mtime.toNanoseconds(), std.time.ns_per_ms)),
    };
}

// The pane can decode each row while the next directory batch is read.
// See gpui/src/search/packed.rs. The extension is a suffix of the name.
// A negative length and the minimum i64 timestamp are outside the file
// metadata range. Both represent missing fields, distinct from zero.
fn writePacked(writer: *std.Io.Writer, row: anytype) !void {
    const file_type: []const u8 = row.fileType orelse "";
    const header = try writer.writableArray(32);
    header[0] = 1;
    header[1] = @intCast(row.kind.len);
    header[2] = @intCast(file_type.len);
    header[3] = @intCast(row.category.len);
    std.mem.writeInt(u16, header[4..6], @intCast(row.name.len), .little);
    std.mem.writeInt(u16, header[6..8], if (row.extension) |ext| @intCast(ext.len) else 0, .little);
    std.mem.writeInt(u64, header[8..16], row.id, .little);
    std.mem.writeInt(i64, header[16..24], row.size orelse -1, .little);
    std.mem.writeInt(i64, header[24..32], row.modifiedMs orelse std.math.minInt(i64), .little);
    try writer.writeAll(row.kind);
    try writer.writeAll(file_type);
    try writer.writeAll(row.category);
    try writer.writeAll(row.name);
}

const LiveEntries = struct {
    const capacity = if (windows) 128 else 1;
    iterator: Directory,
    done: bool = false,
    local: ?bool = null,
    names: [capacity][std.Io.Dir.max_name_bytes]u8 = undefined,
    rows: [capacity]Directory.Entry = undefined,
    start: usize = 0,
    end: usize = 0,

    fn read(self: *LiveEntries, io: std.Io) !?Directory.Entry {
        if (self.done) return null;
        while (try self.iterator.next(io)) |entry| {
            if (std.mem.eql(u8, entry.name, ".") or std.mem.eql(u8, entry.name, "..")) continue;
            // Live file operations require lossless path components.
            if (std.unicode.utf8ValidateSlice(entry.name)) return entry;
        }
        self.done = true;
        return null;
    }

    fn fill(io: std.Io, dir: std.Io.Dir, pending: []const *Directory.Entry) void {
        for (pending) |row| row.metadata = metadataFor(io, dir, row.name, null) catch null;
    }

    inline fn next(self: *LiveEntries, io: std.Io, dir: std.Io.Dir) !?Directory.Entry {
        if (self.start < self.end) {
            defer self.start += 1;
            return self.rows[self.start];
        }
        var entry = try self.read(io) orelse return null;
        // Files already have metadata from the directory listing. NTFS
        // directory timestamps need a separate lookup even on a warm read.
        if (entry.metadata != null) return entry;
        if (windows) {
            if (self.local == null) self.local = Directory.localDisk(dir);
            if (self.local.?) return try self.batch(io, dir, entry);
        }
        entry.metadata = metadataFor(io, dir, entry.name, null) catch null;
        return entry;
    }

    // Only the caller advances the iterator. Copy each borrowed name
    // before the next read, then resolve disjoint rows in parallel.
    fn batch(self: *LiveEntries, io: std.Io, dir: std.Io.Dir, first: Directory.Entry) !Directory.Entry {
        var pending: [capacity]*Directory.Entry = undefined;
        var count: usize = 0;
        var entry = first;
        self.end = 0;
        while (true) {
            const name = self.names[self.end][0..entry.name.len];
            @memcpy(name, entry.name);
            entry.name = name;
            self.rows[self.end] = entry;
            if (entry.metadata == null) {
                pending[count] = &self.rows[self.end];
                count += 1;
            }
            self.end += 1;
            if (self.end == capacity) break;
            entry = try self.read(io) orelse break;
        }
        // Avoid starting workers for small lists. Group.async also runs
        // inline when the I/O pool has no spare threads.
        const readers: usize = if (count >= 64) 8 else if (count >= 16) 4 else 1;
        const chunk = std.math.divCeil(usize, count, readers) catch unreachable;
        var rest = pending[0..count];
        var group: std.Io.Group = .init;
        while (rest.len > chunk) {
            group.async(io, fill, .{ io, dir, rest[0..chunk] });
            rest = rest[chunk..];
        }
        fill(io, dir, rest);
        try group.await(io);
        self.start = 1;
        return self.rows[0];
    }
};

// A single directory snapshot. No store, descendant walks or persistent IDs.
pub fn browse(io: std.Io, path: []const u8, writer: *std.Io.Writer, comptime mode: enum { stream, buffered, packed_rows }) !void {
    const dir = try std.Io.Dir.cwd().openDir(io, path, .{ .iterate = true });
    defer dir.close(io);
    var entries: LiveEntries = .{ .iterator = Directory.init(dir) };
    defer entries.iterator.deinit();
    const seed = std.hash.Wyhash.hash(0, path);
    if (mode != .packed_rows) try writer.writeByte('[');
    var comma = false;
    while (try entries.next(io, dir)) |entry| {
        // The worker must return one complete JSON value or a single error.
        // Leave exceptionally large listings to the streaming CLI.
        if (mode == .buffered and writer.buffered().len >= 16 * 1024 * 1024)
            return error.ListingTooLarge;
        const meta = entry.metadata;
        const kind = if (meta) |m| m.kind else entry.kind;
        const info: file_types.Classification = if (kind == .file) file_types.classify(entry.name) else .{};
        const row = .{
            .rootId = 0,
            .id = std.hash.Wyhash.hash(seed, entry.name) >> 11,
            .name = entry.name,
            .kind = @tagName(kind),
            .fileType = info.file_type,
            .extension = info.extension,
            .category = @tagName(info.category),
            .size = if (meta) |m| m.size else null,
            .modifiedMs = if (meta) |m| m.modified_ms else null,
        };
        if (mode == .packed_rows) {
            try writePacked(writer, row);
        } else {
            if (comma) try writer.writeByte(',');
            comma = true;
            try std.json.Stringify.value(row, .{}, writer);
        }
    }
    try writer.writeAll(if (mode == .packed_rows) "[]" else "]");
}
