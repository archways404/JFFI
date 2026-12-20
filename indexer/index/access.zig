//! A protected folder can become readable without any change to its files.
//! Keep just the denied paths, relative to their indexed root.
const std = @import("std");
const macos = @import("builtin").os.tag == .macos;

extern fn jffi_check_disk_access() [*:0]const u8;

pub const Status = enum { limited, available, unknown };

pub fn check() Status {
    if (!macos) return .unknown;
    return std.meta.stringToEnum(Status, std.mem.span(jffi_check_disk_access())) orelse .unknown;
}

pub const max_paths = 2048;

pub const Misses = struct {
    // The scan's readers share this collection. Only the writer persists it
    // after all readers finish, in the same transaction as the checkpoint.
    mutex: std.Io.Mutex = .init,
    arena: std.heap.ArenaAllocator = .init(std.heap.page_allocator),
    paths: std.StringHashMapUnmanaged(void) = .empty,
    status: ?Status = null,

    pub fn deinit(self: *Misses) void {
        self.arena.deinit();
    }

    pub fn record(self: *Misses, io: std.Io, path: []const u8, name: ?[]const u8) !void {
        if (!macos) return;
        self.mutex.lockUncancelable(io);
        defer self.mutex.unlock(io);
        // Full Disk Access cannot override every filesystem restriction.
        // Never keep scheduling the same permanently inaccessible entries.
        if (self.status == null) self.status = check();
        if (self.status == .available or self.paths.contains("")) return;

        const allocator = self.arena.allocator();
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        const relative = if (name) |leaf|
            std.fmt.bufPrint(&buffer, "{s}{s}{s}", .{ path, if (path.len == 0) "" else "/", leaf }) catch ""
        else
            path;
        if (relative.len == 0 or relative.len > buffer.len or self.paths.count() >= max_paths) {
            self.paths.clearRetainingCapacity();
            try self.paths.put(allocator, "", {});
        } else if (!self.paths.contains(relative)) {
            try self.paths.put(allocator, try allocator.dupe(u8, relative), {});
        }
    }
};
