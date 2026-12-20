const std = @import("std");
const builtin = @import("builtin");

const Callback = *const fn (?*anyopaque, [*:0]const u8, bool, bool, ?[*:0]const u8) callconv(.c) void;
extern fn jffi_mounts(Callback, ?*anyopaque) bool;
extern fn jffi_startup_name([*]u8, usize) bool;
extern "kernel32" fn GetLongPathNameW([*:0]const u16, [*]u16, u32) callconv(.winapi) u32;

/// Windows can report the spelling used to open a handle, including DOS
/// aliases. Expand just the affected prefix, preserving missing or stale
/// descendants and the spelling of junctions. Ordinary paths need no I/O.
pub fn expandShortPath(allocator: std.mem.Allocator, path: []const u8) !?[:0]const u8 {
    if (builtin.os.tag != .windows or std.mem.findScalar(u8, path, '~') == null) return null;
    if (std.mem.findScalar(u8, path, 0) != null) return null;
    const drive = path.len >= 3 and std.ascii.isAlphabetic(path[0]) and path[1] == ':' and (path[2] == '\\' or path[2] == '/');
    const prefix = if (drive) "\\\\?\\" else "";
    var limit = path.len;
    while (std.mem.findScalarLast(u8, path[0..limit], '~')) |tilde| {
        const end = std.mem.findAnyPos(u8, path, tilde, "\\/") orelse path.len;
        const input = try std.mem.concat(allocator, u8, &.{ prefix, path[0..end] });
        defer allocator.free(input);
        if (drive) std.mem.replaceScalar(u8, input, '/', '\\');
        const wide = std.unicode.wtf8ToWtf16LeAllocZ(allocator, input) catch |err| switch (err) {
            error.InvalidWtf8 => return null,
            error.OutOfMemory => return err,
        };
        defer allocator.free(wide);
        var small: [512]u16 = undefined;
        var output: []u16 = &small;
        var count = GetLongPathNameW(wide, output.ptr, @intCast(output.len));
        if (count > output.len) {
            output = try allocator.alloc(u16, count);
            count = GetLongPathNameW(wide, output.ptr, @intCast(output.len));
        }
        defer if (output.ptr != &small) allocator.free(output);
        if (count > prefix.len and count < output.len) {
            const expanded = try std.unicode.wtf16LeToWtf8Alloc(allocator, output[prefix.len..count]);
            defer allocator.free(expanded);
            if (std.mem.eql(u8, expanded, path[0..end])) return null;
            return try std.mem.concatWithSentinel(allocator, u8, &.{ expanded, path[end..] }, 0);
        }
        limit = std.mem.findLastAny(u8, path[0..tilde], "\\/") orelse break;
    }
    return null;
}

pub fn longPath(allocator: std.mem.Allocator, path: []const u8) ![]const u8 {
    return try expandShortPath(allocator, path) orelse path;
}

pub const Mount = struct { path: [:0]const u8, selectable: bool, startup: bool, identity: ?[]const u8 };

const Collector = struct {
    allocator: std.mem.Allocator,
    mounts: std.ArrayList(Mount) = .empty,
    exhausted: bool = false,

    fn add(context: ?*anyopaque, path: [*:0]const u8, selectable: bool, startup: bool, identifier: ?[*:0]const u8) callconv(.c) void {
        const self: *Collector = @ptrCast(@alignCast(context.?));
        if (self.exhausted) return;
        self.mounts.ensureUnusedCapacity(self.allocator, 1) catch {
            self.exhausted = true;
            return;
        };
        const name = self.allocator.dupeSentinel(u8, std.mem.span(path), 0) catch {
            self.exhausted = true;
            return;
        };
        const identity = if (identifier) |id| self.allocator.dupe(u8, std.mem.span(id)) catch {
            self.exhausted = true;
            return;
        } else null;
        self.mounts.appendAssumeCapacity(.{ .path = name, .selectable = selectable, .startup = startup, .identity = identity });
    }
};

/// The returned paths use the supplied allocator, which is an arena per scan or query.
pub fn load(allocator: std.mem.Allocator) ![]Mount {
    var collector: Collector = .{ .allocator = allocator };
    if (!jffi_mounts(Collector.add, &collector)) return error.VolumeDiscoveryFailed;
    if (collector.exhausted) return error.OutOfMemory;
    return collector.mounts.items;
}

pub fn autoIndexable(mount: Mount) bool {
    return mount.selectable and !mount.startup and std.unicode.utf8ValidateSlice(mount.path);
}

pub fn displayName(mount: Mount) []const u8 {
    if (mount.startup and builtin.os.tag == .macos) return "Startup disk";
    return if (builtin.os.tag == .windows) mount.path else std.fs.path.basename(mount.path);
}

pub fn sameDrivePath(a: []const u8, b: []const u8) bool {
    if (builtin.os.tag == .windows) {
        return std.ascii.eqlIgnoreCase(std.mem.trimEnd(u8, a, "\\"), std.mem.trimEnd(u8, b, "\\"));
    }
    return std.mem.eql(u8, a, b);
}

pub fn driveAt(mounts: []const Mount, path: []const u8) ?Mount {
    for (mounts) |mount| if (mount.selectable and sameDrivePath(mount.path, path)) return mount;
    return null;
}

pub fn matchingDrive(mounts: []const Mount, identity: []const u8, preferred_path: []const u8) ?Mount {
    var match: ?Mount = null;
    for (mounts) |mount| {
        if (mount.identity) |id| {
            if (!std.mem.eql(u8, id, identity)) continue;
            if (sameDrivePath(mount.path, preferred_path)) return mount;
            match = mount;
        }
    }
    return match;
}

pub fn looksLikeDrive(path: []const u8) bool {
    return switch (builtin.os.tag) {
        .windows => path.len >= 2 and path[1] == ':' and std.mem.trimEnd(u8, path[2..], "\\").len == 0,
        .macos => std.mem.startsWith(u8, path, "/Volumes/") and path.len > 9 and std.mem.indexOfScalar(u8, path[9..], '/') == null,
        else => false,
    };
}

pub fn writeSelectable(allocator: std.mem.Allocator, output: *std.Io.Writer) !void {
    var json: std.json.Stringify = .{ .writer = output };
    try json.beginArray();
    for (try load(allocator)) |mount| {
        if (!mount.selectable or !std.unicode.utf8ValidateSlice(mount.path)) continue;
        var label: [1024]u8 = undefined;
        const name = if (builtin.os.tag == .macos and mount.startup and jffi_startup_name(&label, label.len))
            std.mem.sliceTo(&label, 0)
        else
            displayName(mount);
        try json.write(.{ .path = mount.path, .name = name, .startup = mount.startup, .identity = mount.identity });
    }
    try json.endArray();
}

pub fn containsPath(parent: []const u8, child: []const u8) bool {
    if (builtin.os.tag == .windows) return false; // Nested volume mounts are reparse points.
    return std.mem.eql(u8, parent, child) or (child.len > parent.len and
        std.mem.startsWith(u8, child, parent) and (parent[parent.len - 1] == '/' or child[parent.len] == '/'));
}

pub fn mountedInside(mounts: []const Mount, root: []const u8, candidate: []const u8) bool {
    if (builtin.os.tag == .windows) return false;
    // macOS may attach another volume here after the scan's mount snapshot.
    if (std.mem.eql(u8, root, "/") and std.mem.startsWith(u8, candidate, "/Volumes/")) return true;
    for (mounts) |mount| {
        if (mount.path.len > root.len and containsPath(root, mount.path) and containsPath(mount.path, candidate)) return true;
    }
    return false;
}
