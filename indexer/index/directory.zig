const std = @import("std");
const builtin = @import("builtin");

const Directory = @This();
const Kind = std.Io.File.Kind;
const windows = std.os.windows;

// Set once at startup for comparisons and provider troubleshooting.
pub var legacy_directory_info = false;

pub fn localDisk(directory: std.Io.Dir) bool {
    var status: windows.IO_STATUS_BLOCK = undefined;
    var device: windows.FILE.FS_DEVICE_INFORMATION = undefined;
    if (windows.ntdll.NtQueryVolumeInformationFile(
        directory.handle,
        &status,
        &device,
        @sizeOf(windows.FILE.FS_DEVICE_INFORMATION),
        .Device,
    ) != .SUCCESS) return false;
    const remote_device = 0x10; // FILE_REMOTE_DEVICE
    return device.DeviceType.FileDevice == .DISK and device.Characteristics & remote_device == 0;
}

// Keep the directory data alive while visit() recurses into a child. Opening
// each file again for a stat is expensive and fails on exclusively held files.
const WindowsBatch = struct {
    data: [32 * 1024]u8 align(8) = undefined,
    name: [std.Io.Dir.max_name_bytes]u8 = undefined,
    offset: usize = 0,
    end: usize = 0,
    legacy: bool,

    fn next(self: *WindowsBatch, dir: std.Io.Dir, filter: ?*windows.UNICODE_STRING) !?Entry {
        while (self.offset == self.end) {
            var iosb: windows.IO_STATUS_BLOCK = undefined;
            switch (windows.ntdll.NtQueryDirectoryFile(
                dir.handle,
                null,
                null,
                null,
                &iosb,
                &self.data,
                self.data.len,
                // Directory has every field we use. BothDirectory can also
                // fetch 8.3 aliases and extended attribute sizes per file.
                if (self.legacy) .BothDirectory else .Directory,
                .fromBool(filter != null),
                filter,
                .fromBool(self.end == 0),
            )) {
                .NO_MORE_FILES, .NO_SUCH_FILE => return null,
                .ACCESS_DENIED => return error.AccessDenied,
                .PRIVILEGE_NOT_HELD => return error.PermissionDenied,
                .INVALID_INFO_CLASS, .NOT_SUPPORTED, .NOT_IMPLEMENTED, .INVALID_DEVICE_REQUEST, .INVALID_PARAMETER => |status| {
                    // A provider can support only the older request. Never
                    // restart after any rows have been delivered.
                    if (self.legacy or self.end != 0) return windows.unexpectedStatus(status);
                    self.legacy = true;
                    continue;
                },
                .SUCCESS => {},
                else => |status| return windows.unexpectedStatus(status),
            }
            self.offset = 0;
            self.end = iosb.Information;
            if (self.end == 0 or self.end > self.data.len) return error.DirectoryReadFailed;
        }

        return if (self.legacy)
            try self.decode(windows.FILE_BOTH_DIR_INFORMATION)
        else
            try self.decode(windows.FILE_DIRECTORY_INFORMATION);
    }

    fn decode(self: *WindowsBatch, comptime Info: type) !Entry {
        const bytes = self.data[self.offset..self.end];
        const header = @offsetOf(Info, "FileName");
        if (bytes.len < header) return error.DirectoryReadFailed;
        const info: *align(2) const Info = @ptrCast(@alignCast(bytes.ptr));
        const length = if (info.NextEntryOffset == 0) bytes.len else info.NextEntryOffset;
        if (length > bytes.len or length < header or length % 2 != 0 or
            info.FileNameLength > length - header or info.FileNameLength % 2 != 0 or
            info.FileNameLength / 2 > windows.NAME_MAX) return error.DirectoryReadFailed;
        self.offset += length;
        const wide = @as([*]const u16, @ptrCast(&info.FileName))[0 .. info.FileNameLength / 2];
        const n = std.unicode.wtf16LeToWtf8(&self.name, wide);
        const attrs = info.FileAttributes;
        const kind: Kind = if (attrs.REPARSE_POINT) .sym_link else if (attrs.DIRECTORY) .directory else .file;
        return .{
            .name = self.name[0..n],
            .kind = kind,
            // NTFS can cache an old child-directory timestamp in the parent
            // listing until the child is opened. Query folders directly.
            .metadata = if (kind == .directory) null else .{
                .kind = kind,
                .size = if (kind == .file) info.EndOfFile else null,
                // FILETIME counts 100 ns ticks since 1601.
                .modified_ms = @divFloor(info.LastWriteTime, 10_000) - 11_644_473_600_000,
            },
        };
    }
};

/// Read one changed name with the same metadata and reparse-point rules as
/// the scanner, even if another program holds the file exclusively. A directory
/// still needs a stat for its timestamp. A missing name is a distinct result.
pub noinline fn windowsNamedMetadata(io: std.Io, parent: std.Io.Dir, name: []const u8) !?Metadata {
    var wide: [std.Io.Dir.max_name_bytes]u16 = undefined;
    if (name.len > wide.len or std.mem.findAny(u8, name, "*?<>\"") != null) return error.InvalidName;
    var filter = windows.UNICODE_STRING.init(wide[0..try std.unicode.wtf8ToWtf16Le(&wide, name)]);
    // The kernel retains the filter for the lifetime of the directory handle.
    // Never narrow the caller's iterator, which may need to list the parent.
    const dir = try parent.openDir(io, ".", .{ .iterate = true, .follow_symlinks = false });
    defer dir.close(io);
    var batch: WindowsBatch = .{ .legacy = legacy_directory_info };
    const entry = (try batch.next(dir, &filter)) orelse return error.NameMissing;
    if (!std.mem.eql(u8, entry.name, name)) return error.AmbiguousName;
    return entry.metadata;
}

pub const Metadata = struct {
    kind: Kind,
    size: ?i64,
    modified_ms: ?i64,
};

pub const Snapshot = opaque {};
pub const Folder = opaque {};
pub extern fn jffi_mft_open(root: windows.HANDLE, drive: u8) ?*Snapshot;
pub extern fn jffi_mft_close(snapshot: *Snapshot) void;
pub extern fn jffi_mft_root(snapshot: *Snapshot) *Folder;
extern fn jffi_mft_next(snapshot: *Snapshot, folder: *Folder, offset: *usize, units: *u32, attrs: *u32, size: *i64, modified: *i64, child: *?*Folder) ?[*]const u16;

pub const Cached = struct {
    snapshot: *Snapshot,
    folder: *Folder,
    offset: usize = 0,
    name: [std.Io.Dir.max_name_bytes]u8 = undefined,

    pub fn next(self: *Cached) ?Entry {
        var units: u32 = undefined;
        var attrs: u32 = undefined;
        var size: i64 = undefined;
        var modified: i64 = undefined;
        var child: ?*Folder = null;
        const wide = jffi_mft_next(self.snapshot, self.folder, &self.offset, &units, &attrs, &size, &modified, &child) orelse return null;
        const n = std.unicode.wtf16LeToWtf8(&self.name, wide[0..units]);
        const kind: Kind = if (attrs & 0x400 != 0) .sym_link else if (attrs & 0x10 != 0) .directory else .file;
        return .{
            .name = self.name[0..n],
            .kind = kind,
            .child = child,
            .metadata = .{ .kind = kind, .size = if (kind == .file) size else null, .modified_ms = @divFloor(modified, 10_000) - 11_644_473_600_000 },
        };
    }
};

pub const Entry = struct {
    name: []const u8,
    child: ?*Folder = null,
    kind: Kind,
    metadata: ?Metadata = null,
};

const Cursor = extern struct { offset: usize = 0, remaining: c_int = 0 };

// Reader-local storage. A deep walk keeps one buffer per open level,
// then reuses it for siblings without sharing an iterator or its cursor.
const ReadBuffer = if (builtin.os.tag == .windows) WindowsBatch else [32 * 1024]u8;
pub const Pool = std.heap.MemoryPool(ReadBuffer);

const Bulk = struct {
    cursor: Cursor = .{},
    buffer: *ReadBuffer,
    started: bool = false,
};

// The numeric values are Darwin's enum vtype.
const VnodeKind = enum(u32) {
    file = 1,
    directory = 2,
    block_device = 3,
    character_device = 4,
    sym_link = 5,
    unix_domain_socket = 6,
    named_pipe = 7,
    _,
};

const NativeEntry = extern struct {
    name: [*]const u8,
    name_length: usize,
    size: i64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    kind: VnodeKind,
    complete: bool,
    has_size: bool,
};

extern fn jffi_directory_next(
    fd: std.posix.fd_t,
    buffer: [*]u8,
    buffer_length: usize,
    cursor: *Cursor,
    entry: *NativeEntry,
) c_int;

extern fn jffi_matches_name(fd: std.posix.fd_t, name: [*]const u8, length: usize) bool;

pub fn matchesName(directory: std.Io.Dir, name: []const u8) bool {
    if (builtin.os.tag != .macos) return true;
    return jffi_matches_name(directory.handle, name.ptr, name.len);
}

portable: std.Io.Dir.Iterator,
pool: ?*Pool,
batch: if (builtin.os.tag == .windows) ?*WindowsBatch else void,
bulk: if (builtin.os.tag == .macos) ?Bulk else void,

/// A macOS bulk read advances the underlying directory descriptor, even
/// when a caller stops partway through the returned buffer. Reconciliation
/// can enumerate the same parent more than once. Start each pass at zero or
/// fail the transaction before an incomplete listing can prune other entries.
pub fn rewind(directory: std.Io.Dir) !void {
    if (builtin.os.tag == .macos and std.c.lseek(directory.handle, 0, std.c.SEEK.SET) != 0)
        return error.DirectoryReadFailed;
}

pub fn init(directory: std.Io.Dir) Directory {
    return initPooled(directory, null);
}

fn acquire(pool: ?*Pool) !*ReadBuffer {
    if (pool) |buffers| return buffers.create(std.heap.c_allocator);
    return std.heap.c_allocator.create(ReadBuffer);
}

fn release(self: *Directory, buffer: *ReadBuffer) void {
    if (self.pool) |buffers| buffers.destroy(@alignCast(buffer)) else std.heap.c_allocator.destroy(buffer);
}

pub fn initPooled(directory: std.Io.Dir, pool: ?*Pool) Directory {
    return .{
        .portable = directory.iterate(),
        .pool = pool,
        .batch = if (builtin.os.tag == .windows) null else {},
        .bulk = if (builtin.os.tag == .macos)
            if (acquire(pool)) |buffer| .{ .buffer = buffer } else |_| null
        else {},
    };
}

pub fn deinit(self: *Directory) void {
    if (builtin.os.tag == .windows) {
        if (self.batch) |batch| self.release(batch);
    }
    if (builtin.os.tag == .macos) {
        if (self.bulk) |bulk| self.release(bulk.buffer);
    }
}

pub fn next(self: *Directory, io: std.Io) !?Entry {
    if (builtin.os.tag == .windows) {
        if (self.batch == null) {
            self.batch = try acquire(self.pool);
            self.batch.?.* = .{ .legacy = legacy_directory_info };
        }
        return self.batch.?.next(self.portable.reader.dir, null);
    }
    if (builtin.os.tag == .macos) {
        if (self.bulk) |*bulk| {
            var entry: NativeEntry = undefined;
            const status = jffi_directory_next(self.portable.reader.dir.handle, bulk.buffer, bulk.buffer.len, &bulk.cursor, &entry);
            switch (status) {
                1 => {
                    bulk.started = true;
                    const kind: Kind = switch (entry.kind) {
                        .file => .file,
                        .directory => .directory,
                        .block_device => .block_device,
                        .character_device => .character_device,
                        .sym_link => .sym_link,
                        .unix_domain_socket => .unix_domain_socket,
                        .named_pipe => .named_pipe,
                        else => .unknown,
                    };
                    const modified: i128 = @as(i128, entry.modified_seconds) * std.time.ms_per_s +
                        @divFloor(entry.modified_nanoseconds, std.time.ns_per_ms);
                    return .{
                        .name = entry.name[0..entry.name_length],
                        .kind = kind,
                        .metadata = if (entry.complete and kind != .unknown and (kind != .file or entry.has_size)) .{
                            .kind = kind,
                            .size = if (kind == .file) entry.size else null,
                            .modified_ms = std.math.cast(i64, modified),
                        } else null,
                    };
                },
                0 => return null,
                else => {
                    // A reset portable iterator can retry from the beginning until we
                    // have emitted an entry. Later failures must preserve partial data.
                    if (bulk.started) return if (status == -2) error.AccessDenied else error.DirectoryReadFailed;
                    self.deinit();
                    self.bulk = null;
                },
            }
        }
    }

    const entry = try self.portable.next(io) orelse return null;
    return .{ .name = entry.name, .kind = entry.kind };
}
