//! File lengths live in SQLite. Allocation is an explicit, read-only snapshot
//! of the regular files in one indexed scope. Never open a data stream or
//! follow a symbolic link to measure the target.
const std = @import("std");
const builtin = @import("builtin");
const names = @import("rename.zig");
const w = std.os.windows;

pub const Identity = struct { device: u64, file: u64 };
pub const Allocation = struct {
    bytes: u64,
    // Retain identities only for files with multiple directory entries.
    shared: ?Identity,
};

pub fn measure(io: std.Io, parent: std.Io.Dir, name: []const u8) ?Allocation {
    if (!names.singleComponent(name) or name.len > std.Io.Dir.max_name_bytes) return null;
    if (builtin.os.tag == .windows) return windowsFile(io, parent, name);
    var component: [std.Io.Dir.max_name_bytes + 1]u8 = undefined;
    @memcpy(component[0..name.len], name);
    component[name.len] = 0;
    var stat: std.c.Stat = undefined;
    if (std.c.fstatat(parent.handle, component[0..name.len :0].ptr, &stat, std.c.AT.SYMLINK_NOFOLLOW) != 0 or
        stat.mode & std.c.S.IFMT != std.c.S.IFREG or stat.blocks < 0) return null;
    return .{
        // st_blocks is counted in 512-byte units, independent of st_blksize.
        .bytes = std.math.mul(u64, @intCast(stat.blocks), 512) catch return null,
        .shared = if (stat.nlink > 1) .{ .device = @as(u32, @bitCast(stat.dev)), .file = stat.ino } else null,
    };
}

fn windowsFile(io: std.Io, parent: std.Io.Dir, name: []const u8) ?Allocation {
    var wide: [std.Io.Dir.max_name_bytes]u16 = undefined;
    var child = w.UNICODE_STRING.init(wide[0 .. std.unicode.wtf8ToWtf16Le(&wide, name) catch return null]);
    var handle: w.HANDLE = undefined;
    var status: w.IO_STATUS_BLOCK = undefined;
    if (w.ntdll.NtOpenFile(
        &handle,
        .{ .STANDARD = .{ .SYNCHRONIZE = true }, .SPECIFIC = .{ .FILE = .{ .READ_ATTRIBUTES = true } } },
        &.{ .RootDirectory = parent.handle, .ObjectName = &child },
        &status,
        .{ .READ = true, .WRITE = true, .DELETE = true },
        .{ .IO = .SYNCHRONOUS_NONALERT, .OPEN_REPARSE_POINT = true },
    ) != .SUCCESS) return null;
    const file = std.Io.File{ .handle = handle, .flags = .{ .nonblocking = false } };
    defer file.close(io);
    var basic: w.FILE.BASIC_INFORMATION = undefined;
    if (w.ntdll.NtQueryInformationFile(handle, &status, &basic, @sizeOf(@TypeOf(basic)), .Basic) != .SUCCESS) return null;
    const attrs = basic.FileAttributes;
    if (attrs.DIRECTORY or attrs.REPARSE_POINT or attrs.OFFLINE) return null;
    var info: w.FILE.STANDARD_INFORMATION = undefined;
    if (w.ntdll.NtQueryInformationFile(handle, &status, &info, @sizeOf(@TypeOf(info)), .Standard) != .SUCCESS) return null;
    var bytes = info.AllocationSize;
    if (attrs.COMPRESSED or attrs.SPARSE_FILE) {
        var compressed: extern struct { size: i64, format: u16, shifts: [3]u8, reserved: [3]u8 } = undefined;
        if (w.ntdll.NtQueryInformationFile(handle, &status, &compressed, @sizeOf(@TypeOf(compressed)), .Compression) != .SUCCESS) return null;
        bytes = compressed.size;
    }
    if (bytes < 0) return null;
    var key: ?Identity = null;
    if (info.NumberOfLinks > 1) {
        var id: w.FILE.INTERNAL_INFORMATION = undefined;
        if (w.ntdll.NtQueryInformationFile(handle, &status, &id, @sizeOf(@TypeOf(id)), .Internal) != .SUCCESS) return null;
        // A scope has one Windows volume. Junctions and other reparse points
        // are never traversed by the directory walk.
        key = .{ .device = 0, .file = @bitCast(id.IndexNumber) };
    }
    return .{ .bytes = @intCast(bytes), .shared = key };
}
