//! Copy ordinary local Windows paths into a folder identified by its index IDs.
const std = @import("std");
const Store = @import("store.zig");
const rename = @import("rename.zig");
const scan = @import("scan.zig");
const revision = @import("revision.zig");
const volumes = @import("../volumes/mounts.zig");

pub const Mode = enum { copy, check, checked };
const Source = struct { path: []const u8, expected: ?[16]u8 = null };
const Check = struct { expected: ?[16]u8 = null, @"error": ?[]const u8 = null };

// The generic []u8 JSON decoder also accepts arrays of arbitrary bytes. Only
// accept strings here, so all input paths are valid UTF-8 before OS conversion.
const String = struct {
    value: []const u8,

    pub fn jsonParse(allocator: std.mem.Allocator, scanner: anytype, options: std.json.ParseOptions) !String {
        if (try scanner.peekNextTokenType() != .string) return error.UnexpectedToken;
        return .{ .value = try std.json.innerParse([]const u8, allocator, scanner, options) };
    }
};

pub fn parse(allocator: std.mem.Allocator, raw: []const u8, mode: Mode) ![]const Source {
    var scanner = std.json.Scanner.initCompleteInput(allocator, raw);
    defer scanner.deinit();
    const options: std.json.ParseOptions = .{ .allocate = .alloc_if_needed, .max_value_len = std.Io.Dir.max_path_bytes };
    if (try scanner.next() != .array_begin) return error.InvalidArguments;
    const items = try allocator.alloc(Source, 64);
    var count: usize = 0;
    while (try scanner.peekNextTokenType() != .array_end) : (count += 1) {
        if (count == items.len) return error.InvalidArguments;
        if (mode == .checked) {
            const checked = try std.json.innerParse(struct { path: String, expected: String }, allocator, &scanner, options);
            const mark = checked.expected.value;
            if (mark.len != 16) return error.InvalidArguments;
            for (mark) |c| if (!std.ascii.isHex(c)) return error.InvalidArguments;
            items[count] = .{ .path = checked.path.value, .expected = mark[0..16].* };
        } else {
            const path = try std.json.innerParse(String, allocator, &scanner, options);
            items[count] = .{ .path = path.value };
        }
    }
    if (count == 0 or try scanner.next() != .array_end or try scanner.next() != .end_of_document) return error.InvalidArguments;
    return items[0..count];
}

pub fn run(store: Store, io: std.Io, database: []const u8, sources: []const Source, folder: rename.Folder, mode: Mode, keep_both: bool, record: bool, output: *std.Io.Writer) !void {
    const lock = if (mode == .check) null else (try scan.lockScan(io, database)) orelse return error.IndexBusy;
    defer if (lock) |file| file.close(io);
    if (mode == .check) try store.exec("BEGIN;");
    defer if (mode == .check) store.rollback();

    var arena = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
    defer arena.deinit();
    const allocator = arena.allocator();
    const data = try std.Io.Dir.cwd().openDir(io, std.fs.path.dirname(database) orelse ".", .{});
    defer data.close(io);
    const batch = Batch{
        .store = store,
        .io = io,
        .database = database,
        .data_path = try volumes.longPath(allocator, try realPath(io, allocator, data)),
        .mounts = try volumes.load(allocator),
        .roots = try rename.comparisonRoots(store, allocator),
        .folder = folder,
        .keep_both = keep_both,
    };

    var changed = false;
    defer if (changed) revision.publish(io, database);
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (sources) |source| {
        var scratch = std.heap.ArenaAllocator.init(std.heap.smp_allocator);
        defer scratch.deinit();
        var item: ?rename.ItemReceipt = null;
        const result = batch.process(scratch.allocator(), source, mode, if (record) &item else null) catch |err| Check{ .@"error" = @errorName(err) };
        if (mode == .check) {
            try json.write(result);
        } else {
            const copied = result.@"error" == null;
            changed = changed or copied;
            try (rename.MoveResult{ .moved = copied, .@"error" = result.@"error" }).write(&json, item);
        }
    }
    try json.endArray();
}

const Batch = struct {
    store: Store,
    io: std.Io,
    database: []const u8,
    data_path: []const u8,
    mounts: []const volumes.Mount,
    roots: []const Store.Root,
    folder: rename.Folder,
    keep_both: bool,

    fn process(self: Batch, allocator: std.mem.Allocator, item: Source, mode: Mode, record: ?*?rename.ItemReceipt) !Check {
        const io = self.io;
        const input = try allocator.dupe(u8, item.path);
        std.mem.replaceScalar(u8, input, '/', '\\');
        if (input.len <= 3 or input[input.len - 1] == '\\') return error.InvalidPath;
        try self.validatePath(input);
        const path = try volumes.longPath(allocator, input);
        if (path.ptr != input.ptr) try self.validatePath(path);
        const name = std.fs.path.basename(path);
        const parent_path = std.fs.path.dirname(path) orelse return error.InvalidPath;
        const dest_path = try rename.importDestination(self.store, allocator, self.folder);
        try self.validatePath(dest_path);
        const target = try std.fs.path.join(allocator, &.{ dest_path, name });
        if (within(path, dest_path)) return error.DestinationInsideSource;
        if (within(self.data_path, path) or within(path, self.data_path) or
            within(self.data_path, target) or within(target, self.data_path)) return error.EntryUnavailable;
        for (self.roots) |root| {
            if (within(path, root.path) or within(target, root.path)) return error.ContainsIndexedRoot;
            if (within(root.path, path)) return error.OverlappingRoots;
        }

        const parent = try openDirectory(io, allocator, parent_path);
        defer parent.close(io);
        const source = try parent.openFile(io, name, .{ .follow_symlinks = false });
        defer source.close(io);
        const metadata = try source.stat(io);
        try rename.validateImportEntry(name, metadata);
        if (!Store.sameName(path, try realPath(io, allocator, source))) return error.EntryChanged;
        const dest = try openDirectory(io, allocator, dest_path);
        defer dest.close(io);

        // A queue can be paused for an arbitrary time. Bind the mark to the
        // selection and destination identity, not to the folder's mtime, which
        // changes after each successful item in the same batch.
        var hash = std.hash.Wyhash.init(0);
        hash.update(&rename.fingerprint(path, metadata));
        hash.update(&.{@backingInt(metadata.kind)});
        if (volumes.driveAt(self.mounts, path[0..3]).?.identity) |id| hash.update(id);
        hash.update(std.mem.asBytes(&self.folder.rootId));
        hash.update(std.mem.asBytes(&(self.folder.folderId orelse @as(i64, 0))));
        hash.update(dest_path);
        if (volumes.driveAt(self.mounts, dest_path[0..3]).?.identity) |id| hash.update(id);
        hash.update(std.mem.asBytes(&(try dest.stat(io)).inode));
        const mark = std.fmt.hex(hash.final());
        if (item.expected) |expected| if (!std.mem.eql(u8, &expected, &mark)) return error.EntryChanged;
        if (mode == .check) {
            rename.requireNewName(io, dest, name) catch |err| {
                if (err == error.PathAlreadyExists) return .{ .expected = mark, .@"error" = @errorName(err) };
                return err;
            };
            return .{ .expected = mark };
        }
        const output_name = if (self.keep_both) try rename.copyName(self.store, io, allocator, dest, self.folder, name, metadata.kind == .directory) else name;
        if (self.keep_both) {
            try rename.validateImportName(output_name);
            const output = try std.fs.path.join(allocator, &.{ dest_path, output_name });
            try self.validatePath(output);
            if (within(self.data_path, output) or within(output, self.data_path)) return error.EntryUnavailable;
            for (self.roots) |root| if (within(output, root.path)) return error.ContainsIndexedRoot;
        }
        try rename.copyLocked(self.store, io, self.database, parent, name, metadata, .{
            .dir = dest,
            .name = output_name,
            .folder = self.folder,
            .import_path = dest_path,
            .record = record,
            .parent_name = if (self.folder.folderId != null) std.fs.path.basename(dest_path) else null,
        });
        return .{};
    }

    fn validatePath(self: Batch, path: []const u8) !void {
        if (path.len < 3 or !std.ascii.isAlphabetic(path[0]) or path[1] != ':' or path[2] != '\\' or
            (std.unicode.calcUtf16LeLen(path) catch return error.InvalidPath) > std.os.windows.PATH_MAX_WIDE - 4) return error.InvalidPath;
        if (volumes.driveAt(self.mounts, path[0..3]) == null) return error.LocationUnavailable;
        if (path.len == 3) return;
        var parts = std.mem.splitScalar(u8, path[3..], '\\');
        while (parts.next()) |part| try rename.validateImportName(part);
    }
};

// OPEN_REPARSE_POINT only applies to the last component. Walk from the
// drive one handle at a time and inspect every opened directory before use.
fn openDirectory(io: std.Io, allocator: std.mem.Allocator, path: []const u8) !std.Io.Dir {
    var dir = try std.Io.Dir.cwd().openDir(io, path[0..3], .{ .follow_symlinks = false });
    errdefer dir.close(io);
    if ((try dir.stat(io)).kind != .directory) return error.UnsupportedCopyEntry;
    var parts = std.mem.tokenizeScalar(u8, path[3..], '\\');
    while (parts.next()) |part| {
        const next = try dir.openDir(io, part, .{ .follow_symlinks = false });
        dir.close(io);
        dir = next;
        if ((try dir.stat(io)).kind != .directory) return error.UnsupportedCopyEntry;
    }
    if (!Store.sameName(path, try realPath(io, allocator, dir))) return error.EntryChanged;
    return dir;
}

fn realPath(io: std.Io, allocator: std.mem.Allocator, handle: anytype) ![]const u8 {
    var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    return allocator.dupe(u8, buffer[0..try handle.realPath(io, &buffer)]);
}

fn within(parent: []const u8, child: []const u8) bool {
    var prefix = std.mem.tokenizeScalar(u8, parent, '\\');
    var target = std.mem.tokenizeScalar(u8, child, '\\');
    while (prefix.next()) |part| {
        if (!Store.sameName(part, target.next() orelse return false)) return false;
    }
    return true;
}
