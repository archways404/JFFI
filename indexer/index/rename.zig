const std = @import("std");
const builtin = @import("builtin");
const Store = @import("store.zig");
const scan = @import("scan.zig");
const history = @import("item_history.zig");
pub const ItemReceipt = history.Item;
const revision = @import("revision.zig");
const trash_locations = @import("trash_locations.zig");
const volumes = @import("../volumes/mounts.zig");

pub const Change = struct {
    entryId: i64,
    oldName: []const u8,
    newName: []const u8,
    isDirectory: bool,
    size: ?u64 = null,
    modifiedMs: ?i64 = null,
    expected: ?[16]u8 = null,
};

// All changes belong to one directory. A check only reads the index and disk.
// Applying requires the check's fingerprints, and returns new ones for undo.
pub fn renameBatch(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, root_id: i64, parent_id: ?i64, changes: []const Change, check: bool, record: ?*?FolderChange) ![][16]u8 {
    if (changes.len == 0 or changes.len > 2000) return error.InvalidArguments;
    const lock = if (check) null else (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer if (lock) |file| file.close(io);
    try store.exec(if (check) "BEGIN;" else "BEGIN IMMEDIATE;");
    errdefer store.rollback();

    const root = try writableRootPath(store, allocator, root_id);
    const components = try folderComponents(store, allocator, root_id, parent_id);
    const parent = try openDirectory(io, root, components);
    defer parent.close(io);
    const roots = try comparisonRoots(store, allocator);
    const fingerprints = try allocator.alloc([16]u8, changes.len);
    var destinations: std.StringHashMapUnmanaged(void) = .empty;
    var seen: std.AutoHashMapUnmanaged(i64, void) = .empty;
    for (changes, fingerprints) |change, *mark| {
        if (change.entryId <= 0 or (!check and change.expected == null) or
            std.mem.eql(u8, change.oldName, change.newName) or
            (try seen.getOrPut(allocator, change.entryId)).found_existing) return error.InvalidArguments;
        if (!singleComponent(change.oldName) or !validComponent(change.newName) or
            std.mem.trim(u8, change.newName, " \t\r\n").len == 0) return error.InvalidName;
        const key = if (builtin.os.tag == .windows) try std.ascii.allocLowerString(allocator, change.newName) else change.newName;
        if ((try destinations.getOrPut(allocator, key)).found_existing) return error.NameInUse;

        var scratch = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer scratch.deinit();
        const temp = scratch.allocator();
        const target = try store.renameTarget(temp, root_id, change.entryId);
        if (target.parent_id != parent_id or target.is_directory != change.isDirectory or
            !std.mem.eql(u8, target.components[target.components.len - 1], change.oldName)) return error.EntryChanged;
        const stat = try parent.statFile(io, change.oldName, .{ .follow_symlinks = false });
        if (stat.kind != (if (change.isDirectory) std.Io.File.Kind.directory else .file)) return error.EntryChanged;
        if (!change.isDirectory) {
            if (change.size) |size| if (stat.size != size) return error.EntryChanged;
        }
        if (change.modifiedMs) |ms| if (@divFloor(stat.mtime.toNanoseconds(), std.time.ns_per_ms) != ms) return error.EntryChanged;
        mark.* = fingerprint(change.oldName, stat);
        if (change.expected) |expected| if (!std.mem.eql(u8, mark, &expected)) return error.EntryChanged;
        const from = EntryPath{ .root = root, .dir = parent, .name = change.oldName };
        try checkPaths(io, temp, database, from, .{ .root = root, .dir = parent, .name = change.newName }, change.isDirectory);
        try checkRenameDestination(io, parent, change, stat);
        const path = try from.fullPath(io, temp);
        for (roots) |other| {
            if (other.id == root_id) continue;
            if (change.isDirectory and within(path, other.path)) return error.ContainsIndexedRoot;
            if (!check and other.online and within(other.path, path)) {
                if (try store.entryAtPath(other.id, path[other.path.len..])) |id| {
                    try store.updateEntryName(other.id, id, change.newName, change.isDirectory);
                }
            }
        }
        if (!check) try store.updateEntryName(root_id, change.entryId, change.newName, change.isDirectory);
    }

    // Validate the entire selection before renaming anything. Roll back only
    // entries that still match our post-rename identity, never replacing paths.
    if (check) {
        try store.exec("COMMIT;");
        return fingerprints;
    }

    var completed: usize = 0;
    var folder = Parent{ .dir = parent, .root = root_id, .id = parent_id };
    if (record) |out| {
        if (parent_id != null) _ = folder.observe(io, components, out);
    }
    applyRenames(store, io, folder, changes, fingerprints, &completed) catch |err| {
        var failed = err == error.RenameIndexOutOfSync;
        while (completed > 0) {
            completed -= 1;
            const change = changes[completed];
            const current = parent.statFile(io, change.newName, .{ .follow_symlinks = false }) catch {
                failed = true;
                continue;
            };
            if (!std.mem.eql(u8, &fingerprint(change.newName, current), &fingerprints[completed])) {
                failed = true;
                continue;
            }
            renameSibling(io, parent, change.newName, change.oldName, fingerprints[completed]) catch {
                failed = true;
            };
        }
        if (failed) {
            revision.publish(io, database);
            return error.RenameIndexOutOfSync;
        }
        return err;
    };
    revision.publish(io, database);
    return fingerprints;
}

fn applyRenames(store: Store, io: std.Io, folder: Parent, changes: []const Change, fingerprints: [][16]u8, completed: *usize) !void {
    const parent = folder.dir;
    for (changes, fingerprints) |change, *mark| {
        const current = try parent.statFile(io, change.oldName, .{ .follow_symlinks = false });
        if (!std.mem.eql(u8, &fingerprint(change.oldName, current), mark)) return error.EntryChanged;
        try renameSibling(io, parent, change.oldName, change.newName, mark.*);
        const after = parent.statFile(io, change.newName, .{ .follow_symlinks = false }) catch return error.RenameIndexOutOfSync;
        if (after.kind != current.kind or after.inode != current.inode) return error.RenameIndexOutOfSync;
        mark.* = fingerprint(change.newName, after);
        completed.* += 1;
    }
    try commitChanges(store, io, &.{folder});
}

pub fn run(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, root_id: i64, entry_id: i64, new_name: []const u8) !void {
    if (!validComponent(new_name) or std.mem.trim(u8, new_name, " \t\r\n").len == 0) return error.InvalidName;

    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);
    try store.exec("BEGIN IMMEDIATE;");
    errdefer store.rollback();

    const root_path = try writableRootPath(store, allocator, root_id);
    const target = try store.renameTarget(allocator, root_id, entry_id);
    const old_name = target.components[target.components.len - 1];
    if (std.mem.eql(u8, old_name, new_name)) {
        try store.exec("COMMIT;");
        return;
    }

    const parent = try openDirectory(io, root_path, target.components[0 .. target.components.len - 1]);
    defer parent.close(io);

    // Existing names can have native bytes that a newly typed name cannot use.
    if (!singleComponent(old_name)) return error.EntryChanged;
    const metadata = try parent.statFile(io, old_name, .{ .follow_symlinks = false });
    if (metadata.kind != (if (target.is_directory) std.Io.File.Kind.directory else .file)) return error.EntryChanged;
    try checkPaths(io, allocator, database, .{ .root = root_path, .dir = parent, .name = old_name }, .{
        .root = root_path,
        .dir = parent,
        .name = new_name,
    }, target.is_directory);

    // Check indexed collisions and update FTS inside the write transaction before
    // touching disk. The filesystem operation also rejects unindexed collisions.
    try store.updateEntryName(root_id, entry_id, new_name, target.is_directory);
    try parent.renamePreserve(old_name, parent, new_name, io);
    commitChanges(store, io, &.{.{ .dir = parent, .root = root_id, .id = target.parent_id }}) catch |err| {
        parent.renamePreserve(new_name, parent, old_name, io) catch {
            revision.publish(io, database);
            return error.RenameIndexOutOfSync;
        };
        return err;
    };
    revision.publish(io, database);
}

pub fn createEntry(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, root_id: i64, parent_id: ?i64, name: []const u8, kind: enum { file, directory }, record: ?*?ItemReceipt) !void {
    if (!validComponent(name) or std.mem.trim(u8, name, " \t\r\n").len == 0) return error.InvalidName;
    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);

    const root = try writableRootPath(store, allocator, root_id);
    const components = try folderComponents(store, allocator, root_id, parent_id);
    const dest = try openDirectory(io, root, components);
    defer dest.close(io);
    const path = EntryPath{ .root = root, .dir = dest, .name = name };
    try checkPaths(io, allocator, database, path, path, false);
    try requireNewName(io, dest, name);

    var change: ?FolderChange = null;
    var owner = Parent{ .dir = dest, .root = root_id, .id = parent_id };
    if (record != null) _ = owner.observe(io, components, &change);
    var stage = try FolderStage.open(io, dest);
    defer stage.close(io, dest);
    switch (kind) {
        .directory => try stage.directory.createDir(io, name, .default_dir),
        .file => {
            const file = try stage.directory.createFile(io, name, .{ .exclusive = true });
            file.close(io);
        },
    }
    errdefer if (!stage.closed) switch (kind) {
        .directory => stage.discard(io, name),
        .file => stage.directory.deleteFile(io, name) catch {},
    };
    try publishStaged(store, io, database, &stage, .{
        .dir = dest,
        .name = name,
        .folder = .{ .rootId = root_id, .folderId = parent_id },
        .record = record,
        .owner = owner,
    });
    if (record) |out| {
        if (out.*) |*item| item.parentChange = change;
    }
    revision.publish(io, database);
}

pub fn moveFile(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, root_id: i64, entry_id: i64, destination_root: i64, destination_parent: ?i64) !void {
    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);
    const result = try transferEntryLocked(store, io, allocator, database, .{
        .source = .{ .rootId = root_id, .entryId = entry_id },
        .destination = .{ .rootId = destination_root, .folderId = destination_parent },
        .file_only = true,
    });
    if (result.moved) revision.publish(io, database);
}

pub const MoveSource = struct {
    rootId: i64,
    entryId: i64,
    // Zero denotes an entry at the indexed root.
    expectedParentId: ?i64 = null,
    // Optional identity returned by an earlier copy conflict.
    expectedCopy: ?[16]u8 = null,
};
pub const Folder = struct { rootId: i64, folderId: ?i64 };

pub const MoveReceipt = struct {
    entryId: i64,
    from: Folder,
    to: Folder,
    originalFolderInode: [16]u8,
    fingerprint: [16]u8,
    // For linking consecutive actions on one entry in the client. Never
    // authorize an undo with this mark. Only the post-move mark is valid.
    priorFingerprint: ?[16]u8 = null,
    sourceParent: ?FolderChange = null,
    destinationParent: ?FolderChange = null,
};

const CopyConflict = struct { mark: [16]u8, name: []const u8 };

const MoveRequest = struct {
    source: MoveSource,
    destination: Folder,
    record_undo: bool = false,
    record_item: ?*?ItemReceipt = null,
    copy: bool = false,
    keep_both: bool = false,
    conflict: ?*?CopyConflict = null,
    file_only: bool = false,
    undo: ?MoveReceipt = null,
};

pub const MoveResult = struct {
    moved: bool = false,
    @"error": ?[]const u8 = null,
    receipt: ?MoveReceipt = null,

    pub fn write(self: MoveResult, json: *std.json.Stringify, item: ?ItemReceipt) !void {
        if (item) |receipt| {
            try json.write(.{ .moved = self.moved, .@"error" = self.@"error", .receipt = self.receipt, .item = receipt });
        } else try json.write(self);
    }
};

pub const BatchMode = enum { move, record_move, copy, report_conflicts, keep_both };

pub fn transferBatch(store: Store, io: std.Io, database: []const u8, sources: []const MoveSource, destination_root: i64, destination_parent: ?i64, mode: BatchMode, record_copy: bool, output: *std.Io.Writer) !void {
    for (sources) |source| {
        if (source.rootId <= 0 or source.entryId <= 0) return error.InvalidArguments;
    }

    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);
    var changed = false;
    defer if (changed) revision.publish(io, database);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (sources) |source| {
        // Keep the source name alive through conflict serialization.
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        var conflict: ?CopyConflict = null;
        var item: ?ItemReceipt = null;
        const result = attemptMove(store, io, arena.allocator(), database, .{
            .source = source,
            .destination = .{ .rootId = destination_root, .folderId = destination_parent },
            .record_undo = mode == .record_move,
            .record_item = if (record_copy) &item else null,
            .copy = mode == .copy or mode == .keep_both or mode == .report_conflicts,
            .keep_both = mode == .keep_both,
            .conflict = if (mode == .report_conflicts) &conflict else null,
        });
        changed = changed or result.moved;
        if (conflict) |collision| {
            try json.write(.{ .moved = false, .@"error" = result.@"error", .receipt = null, .expectedCopy = collision.mark, .conflictName = if (std.unicode.utf8ValidateSlice(collision.name)) collision.name else null });
        } else if (mode == .move) try json.write(result.@"error") else try result.write(&json, item);
    }
    try json.endArray();
}

pub fn trashBatch(store: Store, io: std.Io, database: []const u8, sources: []const MoveSource, record: bool, output: *std.Io.Writer) !void {
    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);

    var changed = false;
    defer if (changed) revision.publish(io, database);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (sources) |source| {
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        var item: ?ItemReceipt = null;
        const result = trashEntry(store, io, arena.allocator(), database, source, null, if (record) &item else null) catch |err|
            MoveResult{ .@"error" = @errorName(err) };
        changed = changed or result.moved;
        try result.write(&json, item);
    }
    try json.endArray();
}

fn trashEntry(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, source: MoveSource, guard: ?ItemReceipt, record: ?*?ItemReceipt) !MoveResult {
    const root = try writableRootPath(store, allocator, source.rootId);
    const target = try store.renameTarget(allocator, source.rootId, source.entryId);
    if (source.expectedParentId) |parent_id| {
        if ((target.parent_id orelse 0) != parent_id) return error.EntryChanged;
    }
    const parent = try openDirectory(io, root, target.components[0 .. target.components.len - 1]);
    defer parent.close(io);
    const name = target.components[target.components.len - 1];
    if (!singleComponent(name)) return error.EntryChanged;
    const metadata = try parent.statFile(io, name, .{ .follow_symlinks = false });
    if (metadata.kind != (if (target.is_directory) std.Io.File.Kind.directory else .file)) return error.EntryChanged;
    const source_path = EntryPath{ .root = root, .dir = parent, .name = name };
    try checkPaths(io, allocator, database, source_path, source_path, target.is_directory);
    const path = try source_path.fullPath(io, allocator);
    const mounts = if (builtin.os.tag == .macos) try volumes.load(allocator) else &.{};
    if (trash_locations.contains(path, mounts)) return error.TrashLocation;

    try store.exec("BEGIN IMMEDIATE;");
    errdefer store.rollback();
    // Extra indexed locations can refer to the same entry as an indexed drive.
    // Remove all its indexed representations together, keeping other roots intact.
    const descendants = if (record != null and target.is_directory)
        try store.historyDescendants(allocator, source.rootId, source.entryId)
    else
        null;
    try store.removeIndexedEntry(source.rootId, source.entryId);
    for (try comparisonRoots(store, allocator)) |other| {
        if (other.id == source.rootId or !other.online) continue;
        if (within(path, other.path)) return error.ContainsIndexedRoot;
        if (within(other.path, path)) {
            if (try store.entryAtPath(other.id, path[other.path.len..])) |id| {
                try store.removeIndexedEntry(other.id, id);
            }
        }
    }

    var owner = Parent{ .dir = parent, .root = source.rootId, .id = target.parent_id };
    var change: ?FolderChange = null;
    const before = if (record != null) owner.observe(io, target.components[0 .. target.components.len - 1], &change) else null;
    if (guard) |expected| {
        if (!std.mem.eql(u8, expected.name, name)) return error.UndoFileChanged;
        try expected.checkParent(try parent.stat(io));
        try expected.check(name, try inspectTree(io, parent, null, name, name, null, 0, false));
    }
    const current = try parent.statFile(io, name, .{ .follow_symlinks = false });
    if (current.kind != metadata.kind or !std.mem.eql(u8, &fingerprint(name, metadata), &fingerprint(name, current))) return error.EntryChanged;
    const recycled = try history.recycle(allocator, path, target.is_directory, record != null);
    commitChanges(store, io, &.{owner}) catch {
        store.rollback();
        return .{ .moved = true, .@"error" = "TrashIndexOutOfSync" };
    };
    if (record != null and recycled != null and before != null) {
        const folder = Folder{ .rootId = source.rootId, .folderId = target.parent_id };
        record.?.* = recycledReceipt(io, allocator, recycled.?, folder, before.?, .{ .id = source.entryId, .stat = metadata }, name, change) catch null;
        if (record.?.*) |*item| item.descendants = descendants;
    }
    return .{ .moved = true };
}

// The native provider may rename the item on collision. Only offer restore
// for the exact object it returned, never a guess based on its old name.
fn recycledReceipt(io: std.Io, allocator: std.mem.Allocator, path: []const u8, folder: Folder, parent: std.Io.File.Stat, original: history.Tree, name: []const u8, change: ?FolderChange) !?ItemReceipt {
    const bin = try history.Recycled.open(io, allocator, path);
    defer bin.close(io);
    var tree = try inspectTree(io, bin.dir, null, bin.name, bin.name, null, 0, false);
    if (!original.sameEntry(tree.stat)) return null;
    tree.id = original.id;
    var item = tree.receipt(folder, parent, name, tree.stat) orelse return null;
    item.trashPath = path;
    item.fingerprint = fingerprint(bin.name, tree.stat);
    item.priorFingerprint = fingerprint(name, original.stat);
    item.parentChange = change;
    return item;
}

pub fn replayItems(store: Store, io: std.Io, database: []const u8, items: []const ItemReceipt, output: *std.Io.Writer) !void {
    if (items.len == 0 or items.len > 64) return error.InvalidArguments;
    for (items) |item| {
        if (item.entryId <= 0 or item.folder.rootId <= 0 or (item.folder.folderId orelse 1) <= 0 or
            !validComponent(item.name) or !std.unicode.utf8ValidateSlice(item.name)) return error.InvalidArguments;
    }
    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);
    var changed = false;
    defer if (changed) revision.publish(io, database);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (items) |item| {
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        var inverse: ?ItemReceipt = null;
        const result = (if (item.trashPath) |path|
            restoreItem(store, io, arena.allocator(), database, item, path, &inverse)
        else
            trashEntry(store, io, arena.allocator(), database, .{
                .rootId = item.folder.rootId,
                .entryId = item.entryId,
                .expectedParentId = item.folder.folderId orelse 0,
            }, item, &inverse)) catch |err| MoveResult{ .@"error" = @errorName(err) };
        changed = changed or result.moved;
        try result.write(&json, inverse);
    }
    try json.endArray();
}

fn prepareRestore(store: Store, io: std.Io, bin: history.Recycled, item: ItemReceipt, folder: Folder) !history.Tree {
    if (try store.hasChild(folder.rootId, folder.folderId, item.name)) return error.NameInUse;
    var entries = try store.prepareCopy(folder.rootId);
    defer entries.close();
    const tree = try inspectTree(io, bin.dir, folder.folderId, bin.name, item.name, &entries, 0, false);
    try item.check(bin.name, tree);
    try entries.finish();
    return tree;
}

fn restoreItem(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, item: ItemReceipt, trash_path: []const u8, out: *?ItemReceipt) !MoveResult {
    const folder = item.folder;
    const root = try writableRootPath(store, allocator, folder.rootId);
    const components = try folderComponents(store, allocator, folder.rootId, folder.folderId);
    const dest = try openDirectory(io, root, components);
    defer dest.close(io);
    const entry = EntryPath{ .root = root, .dir = dest, .name = item.name };
    try checkPaths(io, allocator, database, entry, entry, item.directory);
    try item.checkParent(try dest.stat(io));
    try requireNewName(io, dest, item.name);
    const path = try entry.fullPath(io, allocator);
    const parent_path = std.fs.path.dirname(path) orelse return error.EntryUnavailable;
    const mounts = if (builtin.os.tag == .macos) try volumes.load(allocator) else &.{};
    if (trash_locations.contains(path, mounts)) return error.TrashLocation;
    const bin = try history.Recycled.open(io, allocator, trash_path);
    defer bin.close(io);
    // Build the rows while the original is still safely in the bin. Restored
    // entries have fresh IDs. A stale receipt cannot target the new rows.
    try store.exec("BEGIN IMMEDIATE;");
    errdefer store.rollback();
    const tree = try prepareRestore(store, io, bin, item, folder);
    const descendants = if (item.directory) try store.historyDescendants(allocator, folder.rootId, tree.id) else null;
    for (try comparisonRoots(store, allocator)) |other| {
        if (other.id == folder.rootId or !other.online) continue;
        if (within(path, other.path)) return error.ContainsIndexedRoot;
        if (!within(other.path, parent_path)) continue;
        const id: ?i64 = if (Store.sameName(other.path, parent_path)) null else (try store.entryAtPath(other.id, parent_path[other.path.len..])) orelse continue;
        _ = try prepareRestore(store, io, bin, item, .{ .rootId = other.id, .folderId = id });
    }
    var owner = Parent{ .dir = dest, .root = folder.rootId, .id = folder.folderId };
    var change: ?FolderChange = null;
    const before = owner.observe(io, components, &change) orelse return error.UndoFolderChanged;
    try item.checkParent(before);
    const current = try bin.dir.statFile(io, bin.name, .{ .follow_symlinks = false });
    if (!std.mem.eql(u8, &fingerprint(bin.name, current), &item.fingerprint)) return error.UndoFileChanged;
    try bin.restore(io, allocator, dest, item.name);
    commitChanges(store, io, &.{owner}) catch {
        store.rollback();
        return .{ .moved = true, .@"error" = "RestoreIndexOutOfSync" };
    };
    const after = dest.statFile(io, item.name, .{ .follow_symlinks = false }) catch return .{ .moved = true };
    if (tree.receipt(folder, before, item.name, after)) |next| {
        out.* = next;
        out.*.?.priorFingerprint = item.fingerprint;
        out.*.?.parentChange = change;
        out.*.?.descendants = descendants;
    }
    return .{ .moved = true };
}

pub fn undoBatch(store: Store, io: std.Io, database: []const u8, receipts: []const MoveReceipt, record: bool, output: *std.Io.Writer) !void {
    const lock = (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer lock.close(io);
    var changed = false;
    defer if (changed) revision.publish(io, database);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (receipts) |receipt| {
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        const result = attemptMove(store, io, arena.allocator(), database, .{
            .source = .{ .rootId = receipt.to.rootId, .entryId = receipt.entryId },
            .destination = receipt.from,
            .undo = receipt,
            .record_undo = record,
        });
        changed = changed or result.moved;
        try json.write(result);
    }
    try json.endArray();
}

fn attemptMove(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, request: MoveRequest) MoveResult {
    return transferEntryLocked(store, io, allocator, database, request) catch |err| .{ .@"error" = @errorName(err) };
}

fn transferEntryLocked(store: Store, io: std.Io, allocator: std.mem.Allocator, database: []const u8, request: MoveRequest) !MoveResult {
    if (!request.copy) try store.exec("BEGIN IMMEDIATE;");
    errdefer if (!request.copy) store.rollback();

    const root_id = request.source.rootId;
    const entry_id = request.source.entryId;
    const destination_root = request.destination.rootId;
    const destination_parent = request.destination.folderId;
    const source_root = try writableRootPath(store, allocator, root_id);
    const target = try store.renameTarget(allocator, root_id, entry_id);
    if (request.file_only and target.is_directory) return error.EntryChanged;
    if (request.source.expectedParentId) |parent| {
        if ((target.parent_id orelse 0) != parent) return error.EntryChanged;
    }
    if (request.undo) |receipt| {
        if (target.parent_id != receipt.to.folderId) return error.UndoFileChanged;
    }
    if (!request.copy and root_id == destination_root and target.parent_id == destination_parent) {
        try store.exec("COMMIT;");
        return .{};
    }

    const dest_root = if (root_id == destination_root) source_root else try writableRootPath(store, allocator, destination_root);
    if (root_id != destination_root and (within(source_root, dest_root) or within(dest_root, source_root))) return error.OverlappingRoots;
    const dest_components = try folderComponents(store, allocator, destination_root, destination_parent);

    if (target.is_directory and root_id == destination_root and dest_components.len >= target.components.len) {
        for (target.components, dest_components[0..target.components.len]) |left, right| {
            if (!std.mem.eql(u8, left, right)) break;
        } else return error.DestinationInsideSource;
    }

    const source = try openDirectory(io, source_root, target.components[0 .. target.components.len - 1]);
    defer source.close(io);
    const dest = try openDirectory(io, dest_root, dest_components);
    defer dest.close(io);
    const name = target.components[target.components.len - 1];
    if (!singleComponent(name)) return error.EntryChanged;
    const metadata = try source.statFile(io, name, .{ .follow_symlinks = false });
    if (metadata.kind != (if (target.is_directory) std.Io.File.Kind.directory else .file)) return error.EntryChanged;
    if (request.undo) |receipt| {
        if (!std.mem.eql(u8, &fingerprint(name, metadata), &receipt.fingerprint)) return error.UndoFileChanged;
        if (!std.mem.eql(u8, &identityHex(@bitCast((try dest.stat(io)).inode)), &receipt.originalFolderInode)) return error.UndoFolderChanged;
    }
    const from = EntryPath{ .root = source_root, .dir = source, .name = name };
    if (request.copy and request.source.expectedCopy != null) {
        const current = try copyIdentity(io, allocator, metadata, from, dest, request.destination);
        if (!std.mem.eql(u8, &current, &request.source.expectedCopy.?)) return error.EntryChanged;
    }
    const output_name = if (request.keep_both) try copyName(store, io, allocator, dest, request.destination, name, target.is_directory) else name;
    const to = EntryPath{ .root = dest_root, .dir = dest, .name = output_name };
    try checkPaths(io, allocator, database, from, to, target.is_directory);
    if (target.is_directory) {
        const path = try from.fullPath(io, allocator);
        const destination_path = try to.fullPath(io, allocator);
        for (try comparisonRoots(store, allocator)) |root| {
            if (within(path, root.path) or within(destination_path, root.path)) return error.OverlappingRoots;
        }
    }

    if (request.copy) {
        copyLocked(store, io, database, source, name, metadata, .{
            .dir = dest,
            .name = output_name,
            .folder = request.destination,
            .record = request.record_item,
            .parent_name = if (dest_components.len > 0) dest_components[dest_components.len - 1] else null,
        }) catch |err| {
            if (request.conflict) |mark| {
                if (err == error.PathAlreadyExists or err == error.NameInUse) {
                    mark.* = .{ .mark = try copyIdentity(io, allocator, metadata, from, dest, request.destination), .name = name };
                }
            }
            return err;
        };
        return .{ .moved = true };
    }

    try store.moveEntry(root_id, entry_id, destination_root, destination_parent, target.is_directory);
    var source_parent = Parent{ .dir = source, .root = root_id, .id = target.parent_id };
    var dest_parent = Parent{ .dir = dest, .root = destination_root, .id = destination_parent };
    var source_change: ?FolderChange = null;
    var dest_change: ?FolderChange = null;
    const original_folder = if (request.record_undo) source_parent.observe(io, target.components[0 .. target.components.len - 1], &source_change) else null;
    if (request.record_undo and destination_parent != null) _ = dest_parent.observe(io, dest_components, &dest_change);
    try source.renamePreserve(name, dest, name, io);
    commitChanges(store, io, &.{ source_parent, dest_parent }) catch |err| {
        dest.renamePreserve(name, source, name, io) catch {
            revision.publish(io, database);
            return error.MoveIndexOutOfSync;
        };
        return err;
    };
    const receipt: ?MoveReceipt = receipt: {
        const parent = original_folder orelse break :receipt null;
        const after_move = dest.statFile(io, name, .{ .follow_symlinks = false }) catch break :receipt null;
        if (after_move.kind != metadata.kind or after_move.inode != metadata.inode) break :receipt null;
        break :receipt .{
            .entryId = entry_id,
            .from = .{ .rootId = root_id, .folderId = target.parent_id },
            .to = request.destination,
            .originalFolderInode = identityHex(@bitCast(parent.inode)),
            .fingerprint = fingerprint(name, after_move),
            .priorFingerprint = fingerprint(name, metadata),
            .sourceParent = source_change,
            .destinationParent = dest_change,
        };
    };
    return .{ .moved = true, .receipt = receipt };
}

// A conflict can stay on screen while the user works in another folder.
// Bind the retry to the same source and destination, ignoring sibling writes.
fn copyIdentity(io: std.Io, allocator: std.mem.Allocator, metadata: std.Io.File.Stat, source: EntryPath, dest: std.Io.Dir, folder: Folder) ![16]u8 {
    var hash = std.hash.Wyhash.init(0);
    hash.update(&fingerprint(try source.fullPath(io, allocator), metadata));
    hash.update(std.mem.asBytes(&folder.rootId));
    hash.update(std.mem.asBytes(&(folder.folderId orelse @as(i64, 0))));
    hash.update(std.mem.asBytes(&(try dest.stat(io)).inode));
    var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    hash.update(buffer[0..try dest.realPath(io, &buffer)]);
    return identityHex(hash.final());
}

// Pick the first free numbered sibling. The caller still publishes with
// no-replace semantics so a new arrival cannot be overwritten.
pub fn copyName(store: Store, io: std.Io, allocator: std.mem.Allocator, dir: std.Io.Dir, folder: Folder, name: []const u8, directory: bool) ![]const u8 {
    const extension = if (directory) "" else std.fs.path.extension(name);
    const stem = name[0 .. name.len - extension.len];
    var scratch: [std.Io.Dir.max_name_bytes + 16]u8 = undefined;
    for (1..10_001) |n| {
        const candidate = if (n == 1) name else try numberedName(&scratch, stem, extension, n);
        requireNewName(io, dir, candidate) catch |err| {
            if (err == error.PathAlreadyExists) continue;
            return err;
        };
        if (try store.hasChild(folder.rootId, folder.folderId, candidate)) continue;
        return if (n == 1) name else allocator.dupe(u8, candidate);
    }
    return error.NoAvailableName;
}

fn numberedName(buffer: []u8, stem: []const u8, extension: []const u8, n: usize) ![]const u8 {
    var suffix_buffer: [16]u8 = undefined;
    const suffix = try std.fmt.bufPrint(&suffix_buffer, " ({d})", .{n});
    const ext_len = if (builtin.os.tag == .windows) try std.unicode.calcUtf16LeLen(extension) else extension.len;
    if (ext_len + suffix.len >= 255) return error.NameTooLong;
    const limit = 255 - ext_len - suffix.len;
    var end = @min(stem.len, limit);
    if (builtin.os.tag == .windows) {
        var it = (try std.unicode.Utf8View.init(stem)).iterator();
        var units: usize = 0;
        end = 0;
        while (it.nextCodepoint()) |cp| {
            units += if (cp > 0xffff) @as(usize, 2) else 1;
            if (units > limit) break;
            end = it.i;
        }
    } else if (std.unicode.utf8ValidateSlice(stem)) {
        while (end > 0 and end < stem.len and (stem[end] & 0xc0) == 0x80) end -= 1;
    }
    if (end == 0) return error.NameTooLong;
    const candidate = try std.fmt.bufPrint(buffer, "{s}{s}{s}", .{ stem[0..end], suffix, extension });
    if (!validComponent(candidate)) return error.InvalidName;
    return candidate;
}

// A case-only edit on a case-insensitive volume can resolve both spellings
// to the same entry. Keep ordinary collisions and ambiguous hard links out
// of the preview. The actual rename still uses the no-replace operation.
fn checkRenameDestination(io: std.Io, parent: std.Io.Dir, change: Change, source: std.Io.File.Stat) !void {
    const target = parent.statFile(io, change.newName, .{ .follow_symlinks = false }) catch |err| {
        if (err == error.FileNotFound) return;
        return err;
    };
    if (target.inode == source.inode and target.kind == source.kind and
        (source.kind == .directory or source.nlink == 1) and
        std.os.windows.eqlIgnoreCaseWtf8(change.oldName, change.newName)) return;
    return error.PathAlreadyExists;
}

fn renameSibling(io: std.Io, parent: std.Io.Dir, old: []const u8, new: []const u8, expected: [16]u8) !void {
    if (builtin.os.tag != .windows or !std.os.windows.eqlIgnoreCaseWtf8(old, new))
        return parent.renamePreserve(old, parent, new, io);

    // Zig's RenameEx with POSIX semantics reports a collision for the same
    // entry. Windows' ordinary rename supports changing just its spelling
    // without replacing anything. Check the opened object before renaming.
    const w = std.os.windows;
    var name: [1024]u16 = undefined;
    if (old.len > name.len or new.len > name.len) return error.InvalidName;
    var source = w.UNICODE_STRING.init(name[0..try std.unicode.wtf8ToWtf16Le(&name, old)]);
    var handle: w.HANDLE = undefined;
    var status: w.IO_STATUS_BLOCK = undefined;
    switch (w.ntdll.NtOpenFile(
        &handle,
        .{
            .STANDARD = .{ .SYNCHRONIZE = true, .RIGHTS = .{ .DELETE = true } },
            .SPECIFIC = .{ .FILE = .{ .READ_ATTRIBUTES = true } },
        },
        &.{ .RootDirectory = parent.handle, .ObjectName = &source },
        &status,
        .{ .READ = true },
        .{ .IO = .SYNCHRONOUS_NONALERT, .OPEN_REPARSE_POINT = true },
    )) {
        .SUCCESS => {},
        .ACCESS_DENIED => return error.AccessDenied,
        .SHARING_VIOLATION => return error.FileBusy,
        .OBJECT_NAME_NOT_FOUND => return error.FileNotFound,
        else => return error.Unexpected,
    }
    const file = std.Io.File{ .handle = handle, .flags = .{ .nonblocking = false } };
    defer file.close(io);
    if (!std.mem.eql(u8, &fingerprint(old, try file.stat(io)), &expected)) return error.EntryChanged;
    var info: w.FILE.RENAME_INFORMATION = .init(.{
        .Flags = .{ .REPLACE_IF_EXISTS = false },
        .RootDirectory = parent.handle,
        .FileName = name[0..try std.unicode.wtf8ToWtf16Le(&name, new)],
    });
    const data = info.toBuffer();
    switch (w.ntdll.NtSetInformationFile(handle, &status, data.ptr, @intCast(data.len), .Rename)) {
        .SUCCESS => {},
        .ACCESS_DENIED => return error.AccessDenied,
        .SHARING_VIOLATION => return error.FileBusy,
        .OBJECT_NAME_COLLISION => return error.PathAlreadyExists,
        else => return error.Unexpected,
    }
}

pub fn requireNewName(io: std.Io, dest: std.Io.Dir, name: []const u8) !void {
    if (dest.statFile(io, name, .{ .follow_symlinks = false })) |_| {
        return error.PathAlreadyExists;
    } else |err| {
        if (err != error.FileNotFound) return err;
    }
}

const StagedFile = struct {
    pending: std.Io.File.Atomic,
    guard: ?std.Io.File,

    fn deinit(self: *StagedFile, io: std.Io) void {
        if (self.guard) |guard| guard.close(io);
        self.pending.deinit(io);
    }

    fn stat(self: StagedFile, io: std.Io) !std.Io.File.Stat {
        if (self.guard) |guard| return guard.stat(io);
        if (builtin.os.tag != .windows) return self.pending.file.stat(io);
        const attributes = try windowsAttributes(self.pending.file.handle, .read);
        defer attributes.close(io);
        return attributes.stat(io);
    }

    fn link(self: *StagedFile, io: std.Io) !void {
        if (self.guard) |guard| {
            try validateImportEntry(self.pending.dest_sub_path, try guard.stat(io));
            guard.close(io);
            self.guard = null;
        }
        try self.pending.link(io);
    }
};

fn stageFile(io: std.Io, source: std.Io.Dir, dest: std.Io.Dir, name: []const u8, output_name: []const u8, expected: std.Io.File.Stat, external: bool) !StagedFile {
    const file = try source.openFile(io, name, .{ .follow_symlinks = false });
    defer file.close(io);
    const before = try file.stat(io);
    if (before.kind != .file) return error.EntryChanged;
    if (external and before.nlink != 1) return error.EntryChanged;
    if (!std.mem.eql(u8, &fingerprint(name, before), &fingerprint(name, expected))) return error.EntryChanged;

    const permissions = if (builtin.os.tag == .windows) before.permissions else std.Io.File.Permissions.fromMode(before.permissions.toMode() & 0o777);
    var pending = try dest.createFileAtomic(io, output_name, .{ .permissions = permissions, .replace = false });
    errdefer pending.deinit(io);
    // Keep the staging name from being replaced while streaming or waiting
    // for the SQLite writer. Release the guard just before the no-replace link.
    const guard = if (builtin.os.tag == .windows and external) try windowsAttributes(pending.file.handle, .guard) else null;
    errdefer if (guard) |held| held.close(io);
    var reader: std.Io.File.Reader = .initSize(file, io, &.{}, before.size);
    var buffer: [16 * 1024]u8 = undefined;
    var writer = pending.file.writer(io, &buffer);
    const bytes = writer.interface.sendFileAll(&reader, .unlimited) catch |err| switch (err) {
        error.ReadFailed => return reader.err.?,
        error.WriteFailed => return writer.err.?,
    };
    try writer.flush();
    const after = try file.stat(io);
    if (bytes != before.size or !std.mem.eql(u8, &fingerprint(name, before), &fingerprint(name, after))) return error.EntryChanged;
    try pending.file.setTimestamps(io, .{ .modify_timestamp = .init(before.mtime) });
    return .{ .pending = pending, .guard = guard };
}

// Zig's atomic file is write-only and its directory handle lacks WRITE_ATTRIBUTES.
// An empty relative name reopens the staged object without resolving its path again.
fn windowsAttributes(handle: std.os.windows.HANDLE, access: enum { read, write, guard }) !std.Io.File {
    const w = std.os.windows;
    var result: w.HANDLE = undefined;
    var status: w.IO_STATUS_BLOCK = undefined;
    var empty = w.UNICODE_STRING.init(&.{});
    switch (w.ntdll.NtOpenFile(
        &result,
        .{
            .STANDARD = .{ .SYNCHRONIZE = true },
            .SPECIFIC = .{ .FILE = .{ .READ_DATA = access == .guard, .READ_ATTRIBUTES = access != .write, .WRITE_ATTRIBUTES = access == .write } },
        },
        &.{ .RootDirectory = handle, .ObjectName = &empty },
        &status,
        if (access == .guard) .{ .READ = true, .WRITE = true } else .VALID_FLAGS,
        .{ .IO = .SYNCHRONOUS_NONALERT, .OPEN_REPARSE_POINT = true },
    )) {
        .SUCCESS => return .{ .handle = result, .flags = .{ .nonblocking = false } },
        .ACCESS_DENIED => return error.AccessDenied,
        .SHARING_VIOLATION => return error.FileBusy,
        else => return error.Unexpected,
    }
}

pub const CopyTarget = struct {
    dir: std.Io.Dir,
    name: []const u8,
    folder: Folder,
    // Path-based imports require stricter checks at every level of the tree.
    import_path: ?[]const u8 = null,
    record: ?*?ItemReceipt = null,
    parent_name: ?[]const u8 = null,
    owner: ?Parent = null,

    fn published(self: CopyTarget, io: std.Io, staged: history.Tree) void {
        const out = self.record orelse return;
        const parent = self.dir.stat(io) catch return;
        const stat = self.dir.statFile(io, self.name, .{ .follow_symlinks = false }) catch return;
        out.* = staged.receipt(self.folder, parent, self.name, stat);
    }

    fn verify(self: CopyTarget, store: Store, io: std.Io) !void {
        const expected = self.import_path orelse return;
        // Check the index and open handle again just before publication.
        var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer arena.deinit();
        const path = try importDestination(store, arena.allocator(), self.folder);
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        if (!Store.sameName(path, expected) or !Store.sameName(buffer[0..try self.dir.realPath(io, &buffer)], expected)) return error.EntryChanged;
    }
};

pub fn copyLocked(store: Store, io: std.Io, database: []const u8, source: std.Io.Dir, source_name: []const u8, metadata: std.Io.File.Stat, destination: CopyTarget) !void {
    var target = destination;
    var change: ?FolderChange = null;
    if (target.record != null and target.parent_name != null) {
        var owner = Parent{ .dir = target.dir, .root = target.folder.rootId, .id = target.folder.folderId };
        _ = owner.observe(io, &.{target.parent_name.?}, &change);
        target.owner = owner;
    }
    defer if (target.record) |out| {
        if (out.*) |*item| item.parentChange = change;
    };
    const external = target.import_path != null;
    try requireNewName(io, target.dir, target.name);
    if (metadata.kind == .directory) {
        var stage = try FolderStage.open(io, target.dir);
        defer stage.close(io, target.dir);
        errdefer stage.discard(io, target.name);
        try copyTree(io, source, stage.directory, source_name, target.name, metadata, 0, external);
        return publishStaged(store, io, database, &stage, target);
    }
    var pending = try stageFile(io, source, target.dir, source_name, target.name, metadata, external);
    defer pending.deinit(io);

    try store.exec("BEGIN IMMEDIATE;");
    errdefer store.rollback();
    var entries = try store.prepareCopy(target.folder.rootId);
    defer entries.close();
    const staged = try pending.stat(io);
    const id = try entries.record(target.folder.folderId, target.name, staged);
    try entries.finish();
    try target.verify(store, io);
    try pending.link(io);
    try commitCopy(store, io, database, target);
    target.published(io, .{ .id = id, .stat = staged });
}

const FolderStage = struct {
    const prefix = ".jffi-stage-";
    name: [prefix.len + 32:0]u8,
    directory: std.Io.Dir,
    closed: bool = false,

    fn open(io: std.Io, dest: std.Io.Dir) !FolderStage {
        var random: [16]u8 = undefined;
        io.random(&random);
        const temporary = prefix ++ std.fmt.bytesToHex(random, .lower);
        const permissions: std.Io.File.Permissions = if (builtin.os.tag == .windows) .default_dir else .fromMode(0o700);
        try dest.createDir(io, temporary, permissions);
        errdefer dest.deleteDir(io, temporary) catch {};
        const directory = try dest.openDir(io, temporary, .{ .follow_symlinks = false });
        errdefer directory.close(io);
        if ((try directory.stat(io)).kind != .directory) return error.EntryChanged;
        return .{ .name = temporary.*, .directory = directory };
    }

    fn discard(self: FolderStage, io: std.Io, name: []const u8) void {
        if (self.closed) return;
        self.directory.deleteTree(io, name) catch |err| std.log.warn("Could not clean up folder staging: {s}", .{@errorName(err)});
    }

    fn close(self: *FolderStage, io: std.Io, dest: std.Io.Dir) void {
        if (self.closed) return;
        self.closed = true;
        self.directory.close(io);
        dest.deleteDir(io, &self.name) catch |err| std.log.warn("Could not remove folder staging: {s}", .{@errorName(err)});
    }
};

pub fn importDestination(store: Store, allocator: std.mem.Allocator, folder: Folder) ![]const u8 {
    const root = try writableRootPath(store, allocator, folder.rootId);
    const components = try folderComponents(store, allocator, folder.rootId, folder.folderId);
    if (components.len == 0) return root;
    for (components) |component| try validateImportName(component);
    const relative = try std.fs.path.join(allocator, components);
    if (try store.entryAtPath(folder.rootId, relative) != folder.folderId) return error.EntryChanged;
    return std.fs.path.join(allocator, &.{ root, relative });
}

fn publishStaged(store: Store, io: std.Io, database: []const u8, stage: *FolderStage, target: CopyTarget) !void {
    // Publish the staged entry without replacing a collision, then commit the index update.
    try store.exec("BEGIN IMMEDIATE;");
    errdefer store.rollback();
    var entries = try store.prepareCopy(target.folder.rootId);
    defer entries.close();
    const staged = try inspectTree(io, stage.directory, target.folder.folderId, target.name, target.name, &entries, 0, target.import_path != null);
    try entries.finish();
    try target.verify(store, io);
    try stage.directory.renamePreserve(target.name, target.dir, target.name, io);
    // Removing the temporary directory changes the destination one last time.
    stage.close(io, target.dir);
    try commitCopy(store, io, database, target);
    target.published(io, staged);
}

fn copyTree(io: std.Io, source: std.Io.Dir, dest: std.Io.Dir, name: []const u8, output_name: []const u8, metadata: std.Io.File.Stat, depth: usize, external: bool) anyerror!void {
    if (!singleComponent(name)) return error.EntryChanged;
    if (external) try validateImportEntry(name, metadata);
    switch (metadata.kind) {
        .directory => {
            if (depth >= 256) return error.FolderTooDeep;
            const input = try source.openDir(io, name, .{ .iterate = true, .follow_symlinks = false });
            defer input.close(io);
            const before = try input.stat(io);
            if (before.kind != .directory or !std.mem.eql(u8, &fingerprint(name, before), &fingerprint(name, metadata))) return error.EntryChanged;
            // Preserve group and other access. Keep the staging owner able to clean up on failure.
            const permissions: std.Io.File.Permissions = if (builtin.os.tag == .windows) .default_dir else .fromMode((before.permissions.toMode() & 0o777) | 0o700);
            try dest.createDir(io, output_name, permissions);
            const output = try dest.openDir(io, output_name, .{ .follow_symlinks = false });
            defer output.close(io);
            if (external and (try output.stat(io)).kind != .directory) return error.EntryChanged;
            var iterator = input.iterate();
            while (try iterator.next(io)) |entry| {
                const child = try input.statFile(io, entry.name, .{ .follow_symlinks = false });
                try copyTree(io, input, output, entry.name, entry.name, child, depth + 1, external);
            }
            if (!std.mem.eql(u8, &fingerprint(name, before), &fingerprint(name, try input.stat(io)))) return error.EntryChanged;
            if (builtin.os.tag == .windows) {
                // Dir.setTimestamps panics on Windows in Zig 0.17.1.
                const attributes = try windowsAttributes(output.handle, .write);
                defer attributes.close(io);
                try attributes.setTimestamps(io, .{ .modify_timestamp = .init(before.mtime) });
            } else {
                try dest.setTimestamps(io, output_name, .{ .modify_timestamp = .init(before.mtime), .follow_symlinks = false });
            }
        },
        .file => {
            var pending = try stageFile(io, source, dest, name, output_name, metadata, external);
            defer pending.deinit(io);
            try pending.link(io);
        },
        .sym_link => try copyLink(io, source, dest, name, metadata),
        else => return error.UnsupportedCopyEntry,
    }
}

// Keep the Windows path buffer (~96 KiB) out of every recursive copy frame.
noinline fn copyLink(io: std.Io, source: std.Io.Dir, dest: std.Io.Dir, name: []const u8, metadata: std.Io.File.Stat) !void {
    var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    const size = try source.readLink(io, name, &buffer);
    const directory = builtin.os.tag == .windows and metadata.permissions.toAttributes().DIRECTORY;
    try dest.symLink(io, buffer[0..size], name, .{ .is_directory = directory });
}

// Inspect with no-follow handles. The same walk indexes staged copies,
// verifies a previous receipt and prepares the rows for a restore.
fn inspectTree(io: std.Io, directory: std.Io.Dir, parent: ?i64, name: []const u8, indexed_name: []const u8, entries: ?*Store.CopyEntries, depth: usize, external: bool) anyerror!history.Tree {
    const stat = try directory.statFile(io, name, .{ .follow_symlinks = false });
    if (external) try validateImportEntry(name, stat);
    const id = if (entries) |writer| try writer.record(parent, indexed_name, stat) else 0;
    var tree: history.Tree = .{ .id = id, .stat = stat };
    if (stat.kind != .directory) return tree;
    if (depth >= 256) return error.FolderTooDeep;
    const child = try directory.openDir(io, name, .{ .iterate = true, .follow_symlinks = false });
    defer child.close(io);
    const opened = try child.stat(io);
    if (opened.kind != .directory or opened.inode != stat.inode) return error.EntryChanged;
    var iterator = child.iterate();
    while (try iterator.next(io)) |entry| {
        const nested = try inspectTree(io, child, id, entry.name, entry.name, entries, depth + 1, external);
        tree.add(entry.name, nested);
    }
    const after = try child.stat(io);
    if (!std.mem.eql(u8, &fingerprint(name, after), &fingerprint(name, opened))) return error.EntryChanged;
    return tree;
}

// Output only. A client can carry an exact directory guard through
// changes made by its own history, including changes to child names.
pub const FolderChange = struct { before: [16]u8, after: [16]u8 };

const Parent = struct {
    dir: std.Io.Dir,
    root: i64,
    id: ?i64,
    observation: ?struct {
        name: []const u8,
        before: [16]u8,
        out: *?FolderChange,
    } = null,

    fn observe(self: *Parent, io: std.Io, components: []const []const u8, out: *?FolderChange) ?std.Io.File.Stat {
        const stat = self.dir.stat(io) catch return null;
        if (components.len > 0) {
            const name = components[components.len - 1];
            self.observation = .{ .name = name, .before = fingerprint(name, stat), .out = out };
        }
        return stat;
    }
};

// Capture directory metadata from the open handles after the final change.
// The next guarded rename must see our own writes even with sync paused.
fn commitChanges(store: Store, io: std.Io, parents: []const Parent) !void {
    for (parents) |parent| {
        const id = parent.id orelse continue;
        const stat = parent.dir.stat(io) catch continue;
        if (parent.observation) |item| {
            item.out.* = .{ .before = item.before, .after = fingerprint(item.name, stat) };
        }
        const ms = std.math.cast(i64, @divFloor(stat.mtime.toNanoseconds(), std.time.ns_per_ms)) orelse continue;
        try store.updateFolderTime(parent.root, id, ms);
    }
    try store.commitEntries();
}

fn commitCopy(store: Store, io: std.Io, database: []const u8, target: CopyTarget) !void {
    const owner = target.owner orelse Parent{ .dir = target.dir, .root = target.folder.rootId, .id = target.folder.folderId };
    commitChanges(store, io, &.{owner}) catch {
        revision.publish(io, database);
        return error.CopyIndexOutOfSync;
    };
}

pub fn identityHex(value: u64) [16]u8 {
    // Keep all 64 bits when the receipt passes through JSON.
    return std.fmt.bytesToHex(std.mem.toBytes(std.mem.nativeToBig(u64, value)), .lower);
}

pub fn fingerprint(name: []const u8, metadata: std.Io.File.Stat) [16]u8 {
    // Rename can alter ctime, so the receipt captures it at the destination.
    var hash = std.hash.Wyhash.init(0);
    hash.update(name);
    hash.update(std.mem.asBytes(&metadata.inode));
    hash.update(std.mem.asBytes(&metadata.size));
    hash.update(std.mem.asBytes(&@as(i128, metadata.ctime.nanoseconds)));
    hash.update(std.mem.asBytes(&@as(i128, metadata.mtime.nanoseconds)));
    return identityHex(hash.final());
}

/// Use the same spelling for overlap checks and relative entry lookups,
/// including roots that were indexed before short paths were expanded.
pub fn comparisonRoots(store: Store, allocator: std.mem.Allocator) ![]Store.Root {
    const roots = try store.loadRoots(allocator);
    if (builtin.os.tag == .windows) {
        for (roots) |*root| root.path = try volumes.expandShortPath(allocator, root.path) orelse root.path;
    }
    return roots;
}

fn writableRootPath(store: Store, allocator: std.mem.Allocator, id: i64) ![:0]const u8 {
    const indexed = (try store.findRoot(allocator, id)) orelse return error.RootNotFound;
    if (!indexed.online) return error.LocationUnavailable;
    if (indexed.initializing) return error.IndexBusy;
    const path = try scan.availablePath(allocator, indexed);
    return try volumes.expandShortPath(allocator, path) orelse path;
}

fn folderComponents(store: Store, allocator: std.mem.Allocator, root: i64, parent: ?i64) ![]const []const u8 {
    const entry = parent orelse return &.{};
    const target = store.renameTarget(allocator, root, entry) catch |err| switch (err) {
        error.EntryNotFound => return error.DestinationNotFolder,
        else => return err,
    };
    if (!target.is_directory) return error.DestinationNotFolder;
    return target.components;
}

pub fn openDirectory(io: std.Io, root: []const u8, components: []const []const u8) !std.Io.Dir {
    var directory = try std.Io.Dir.cwd().openDir(io, root, .{ .follow_symlinks = false });
    errdefer directory.close(io);
    for (components) |component| {
        if (!singleComponent(component)) return error.EntryChanged;
        const child = try directory.openDir(io, component, .{ .follow_symlinks = false });
        directory.close(io);
        directory = child;
    }
    return directory;
}

const EntryPath = struct {
    root: []const u8,
    dir: std.Io.Dir,
    name: []const u8,

    fn fullPath(self: EntryPath, io: std.Io, allocator: std.mem.Allocator) ![]const u8 {
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        const parent = buffer[0..try self.dir.realPath(io, &buffer)];
        return std.fs.path.join(allocator, &.{ parent, self.name });
    }
};

fn checkPaths(io: std.Io, allocator: std.mem.Allocator, database: []const u8, from: EntryPath, to: EntryPath, is_directory: bool) !void {
    const database_directory = try std.Io.Dir.cwd().openDir(io, std.fs.path.dirname(database) orelse ".", .{});
    defer database_directory.close(io);
    var db_buf: [std.Io.Dir.max_path_bytes]u8 = undefined;
    const db_parent = try volumes.longPath(allocator, db_buf[0..try database_directory.realPath(io, &db_buf)]);
    const db = scan.DatabaseFiles{ .directory = db_parent, .name = std.fs.path.basename(database) };
    const source = try from.fullPath(io, allocator);
    const destination = try to.fullPath(io, allocator);
    if (!within(from.root, source) or !within(to.root, destination)) return error.EntryUnavailable;
    if (db.containsPath(source) or db.containsPath(destination)) return error.EntryUnavailable;
    if (is_directory and (within(source, db_parent) or within(destination, db_parent))) return error.EntryUnavailable;
    if (is_directory and source.len < destination.len and within(source, destination)) return error.DestinationInsideSource;
    if (builtin.os.tag == .macos) {
        const mounts = try volumes.load(allocator);
        if (volumes.mountedInside(mounts, from.root, source) or volumes.mountedInside(mounts, to.root, destination)) return error.EntryUnavailable;
        if (is_directory) {
            for (mounts) |mount| {
                if (within(source, mount.path)) return error.EntryUnavailable;
            }
        }
    }
}

fn within(parent: []const u8, child: []const u8) bool {
    if (child.len < parent.len) return false;
    const matches = if (builtin.os.tag == .windows)
        std.ascii.eqlIgnoreCase(parent, child[0..parent.len])
    else
        std.mem.eql(u8, parent, child[0..parent.len]);
    return matches and (child.len == parent.len or parent[parent.len - 1] == std.fs.path.sep or child[parent.len] == std.fs.path.sep);
}

pub fn singleComponent(name: []const u8) bool {
    if (name.len == 0 or std.mem.eql(u8, name, ".") or std.mem.eql(u8, name, "..")) return false;
    const invalid = if (builtin.os.tag == .windows) "\x00/\\:" else "\x00/";
    return std.mem.indexOfAny(u8, name, invalid) == null;
}

fn validComponent(name: []const u8) bool {
    if (!singleComponent(name)) return false;
    if (builtin.os.tag != .windows) return true;
    if (std.mem.indexOfAny(u8, name, "<>\"|?*") != null or name[name.len - 1] == '.' or name[name.len - 1] == ' ') return false;
    for (name) |byte| if (byte < 32) return false;
    const stem = std.mem.trimEnd(u8, name[0 .. std.mem.indexOfScalar(u8, name, '.') orelse name.len], " ");
    for ([_][]const u8{ "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$" }) |reserved| {
        if (std.ascii.eqlIgnoreCase(stem, reserved)) return false;
    }
    if (stem.len > 3 and (std.ascii.eqlIgnoreCase(stem[0..3], "COM") or std.ascii.eqlIgnoreCase(stem[0..3], "LPT"))) {
        const suffix = stem[3..];
        if ((suffix.len == 1 and std.ascii.isDigit(suffix[0])) or std.mem.eql(u8, suffix, "¹") or std.mem.eql(u8, suffix, "²") or std.mem.eql(u8, suffix, "³")) return false;
    }
    return true;
}

pub fn validateImportName(name: []const u8) !void {
    if (!validComponent(name) or (std.unicode.calcUtf16LeLen(name) catch return error.InvalidName) > 255) return error.InvalidName;
    if (std.ascii.eqlIgnoreCase(name, "$Recycle.Bin") or std.ascii.eqlIgnoreCase(name, "System Volume Information") or
        std.ascii.startsWithIgnoreCase(name, FolderStage.prefix)) return error.EntryUnavailable;
}

pub fn validateImportEntry(name: []const u8, stat: std.Io.File.Stat) !void {
    try validateImportName(name);
    // Zig reports Windows reparse points as either sym_link or unknown.
    // Hard links could otherwise expose the database through another name.
    if (stat.kind != .directory and (stat.kind != .file or stat.nlink != 1)) return error.UnsupportedCopyEntry;
}
