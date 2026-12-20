//! Session receipts for reversible indexed changes. They describe a specific
//! entry in one parent (or the precise URL returned by the system Trash).
//! They never contain file contents and are not written to the index.
const builtin = @import("builtin");
const std = @import("std");
const rename = @import("rename.zig");
const trash = @import("trash_locations.zig");
const volumes = @import("../volumes/mounts.zig");
const Allocator = std.mem.Allocator;

pub const Item = struct {
    entryId: i64,
    folder: rename.Folder,
    name: []const u8,
    directory: bool,
    folderInode: [16]u8,
    fingerprint: [16]u8,
    contents: [16]u8,
    trashPath: ?[]const u8 = null,
    priorFingerprint: ?[16]u8 = null,
    parentChange: ?rename.FolderChange = null,
    descendants: ?@import("store.zig").Descendants = null,

    pub fn checkParent(self: Item, parent: std.Io.File.Stat) !void {
        if (!std.mem.eql(u8, &rename.identityHex(@bitCast(parent.inode)), &self.folderInode))
            return error.UndoFolderChanged;
    }

    pub fn check(self: Item, physical_name: []const u8, tree: Tree) !void {
        if (tree.stat.kind != (if (self.directory) std.Io.File.Kind.directory else .file) or
            !std.mem.eql(u8, &self.fingerprint, &rename.fingerprint(physical_name, tree.stat)) or
            !std.mem.eql(u8, &self.contents, &rename.identityHex(tree.children))) return error.UndoFileChanged;
    }
};

// The top-level ctime changes when an entry is renamed, so guard children
// separately. A directory mtime alone misses edits to nested files. Fold
// child fingerprints independently of directory enumeration order.
pub const Tree = struct {
    id: i64,
    stat: std.Io.File.Stat,
    children: u64 = 0,

    pub fn add(self: *Tree, name: []const u8, child: Tree) void {
        const mark = rename.fingerprint(name, child.stat);
        self.children +%= std.hash.Wyhash.hash(child.children, &mark);
    }

    pub fn sameEntry(self: Tree, after: std.Io.File.Stat) bool {
        return self.stat.kind == after.kind and self.stat.inode == after.inode and
            self.stat.size == after.size and self.stat.mtime.nanoseconds == after.mtime.nanoseconds;
    }

    pub fn receipt(self: Tree, folder: rename.Folder, parent: std.Io.File.Stat, name: []const u8, after: std.Io.File.Stat) ?Item {
        if (!self.sameEntry(after) or !std.unicode.utf8ValidateSlice(name)) return null;
        return .{
            .entryId = self.id,
            .folder = folder,
            .name = name,
            .directory = after.kind == .directory,
            .folderInode = rename.identityHex(@bitCast(parent.inode)),
            .fingerprint = rename.fingerprint(name, after),
            .contents = rename.identityHex(self.children),
        };
    }
};

extern fn jffi_trash_macos(path: [*:0]const u8, is_directory: bool, result: ?[*]u8, capacity: usize) bool;
extern fn jffi_trash_windows(path: [*:0]const u16, result: ?[*]u16, capacity: usize) bool;
extern fn jffi_restore_windows(path: [*:0]const u16, directory: [*:0]const u16, name: [*:0]const u16) bool;

// A provider may recycle an entry without supplying a usable filesystem
// location. Report the successful operation but never synthesize an inverse.
pub fn recycle(allocator: Allocator, path: []const u8, directory: bool, record: bool) !?[]const u8 {
    if (builtin.os.tag == .macos) {
        const result = if (record) try allocator.alloc(u8, std.Io.Dir.max_path_bytes + 1) else null;
        if (result) |buf| buf[0] = 0;
        if (!jffi_trash_macos(try allocator.dupeSentinel(u8, path, 0), directory, if (result) |buf| buf.ptr else null, if (result) |buf| buf.len else 0))
            return error.TrashUnavailable;
        if (result) |buf| return if (buf[0] != 0) std.mem.sliceTo(buf, 0) else null;
    } else if (builtin.os.tag == .windows) {
        const result = if (record) try allocator.alloc(u16, std.os.windows.PATH_MAX_WIDE) else null;
        if (result) |buf| buf[0] = 0;
        if (!jffi_trash_windows(try std.unicode.wtf8ToWtf16LeAllocZ(allocator, path), if (result) |buf| buf.ptr else null, if (result) |buf| buf.len else 0))
            return error.TrashUnavailable;
        if (result) |buf| {
            if (buf[0] != 0) return std.unicode.wtf16LeToWtf8Alloc(allocator, std.mem.sliceTo(buf, 0)) catch null;
        }
    } else return error.TrashUnavailable;
    return null;
}

pub const Recycled = struct {
    path: []const u8,
    dir: std.Io.Dir,
    name: []const u8,

    pub fn open(io: std.Io, allocator: Allocator, path: []const u8) !Recycled {
        if (!std.fs.path.isAbsolute(path) or !std.unicode.utf8ValidateSlice(path) or
            std.mem.indexOfScalar(u8, path, 0) != null) return error.InvalidTrashLocation;
        const name = std.fs.path.basename(path);
        if (!rename.singleComponent(name)) return error.InvalidTrashLocation;
        const parent = std.fs.path.dirname(path) orelse return error.InvalidTrashLocation;
        // macOS may allow access to our exact URL while denying an open of
        // the Trash directory. Avoid enumerating or opening the bin itself.
        const dir = if (builtin.os.tag == .macos) std.Io.Dir.cwd() else try std.Io.Dir.cwd().openDir(io, parent, .{ .follow_symlinks = false });
        errdefer if (builtin.os.tag != .macos) dir.close(io);
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        const real = buffer[0..if (builtin.os.tag == .macos) try dir.realPathFile(io, parent, &buffer) else try dir.realPath(io, &buffer)];
        const mounts = if (builtin.os.tag == .macos) try volumes.load(allocator) else &.{};
        // Check the resolved parent, not a string prefix. A path containing
        // "../" or a redirected intermediate directory cannot escape the bin.
        if (!@import("store.zig").sameName(real, parent) or !trash.contains(real, mounts)) return error.InvalidTrashLocation;
        return .{ .path = path, .dir = dir, .name = if (builtin.os.tag == .macos) path else name };
    }

    pub fn close(self: Recycled, io: std.Io) void {
        if (builtin.os.tag != .macos) self.dir.close(io);
    }

    pub fn restore(self: Recycled, io: std.Io, allocator: Allocator, parent: std.Io.Dir, name: []const u8) !void {
        if (builtin.os.tag == .windows) {
            var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
            const dest = buffer[0..try parent.realPath(io, &buffer)];
            if (!jffi_restore_windows(try std.unicode.wtf8ToWtf16LeAllocZ(allocator, self.path), try std.unicode.wtf8ToWtf16LeAllocZ(allocator, dest), try std.unicode.wtf8ToWtf16LeAllocZ(allocator, name))) return error.TrashUnavailable;
        } else {
            try self.dir.renamePreserve(self.name, parent, name, io);
        }
    }
};
