const std = @import("std");
const builtin = @import("builtin");
const volumes = @import("../volumes/mounts.zig");

pub fn contains(path: []const u8, mounts: []const volumes.Mount) bool {
    var child = path;
    while (std.fs.path.dirname(child)) |parent| {
        if (isTrash(parent, std.fs.path.basename(child), mounts)) return true;
        child = parent;
    }
    return false;
}

pub fn isTrash(parent: []const u8, name: []const u8, mounts: []const volumes.Mount) bool {
    switch (builtin.os.tag) {
        .macos => {
            const data = "/System/Volumes/Data";
            if (std.ascii.eqlIgnoreCase(name, ".Trash")) {
                const logical_parent = if (std.mem.startsWith(u8, parent, data ++ "/")) parent[data.len..] else parent;
                if (std.c.getenv("HOME")) |home| {
                    if (std.mem.eql(u8, logical_parent, std.mem.span(home)) or std.mem.eql(u8, parent, std.mem.span(home))) return true;
                }
                return std.mem.eql(u8, std.fs.path.dirname(logical_parent) orelse "", "/Users");
            }
            if (!std.ascii.eqlIgnoreCase(name, ".Trashes")) return false;
            if (std.mem.eql(u8, parent, "/") or std.mem.eql(u8, parent, data)) return true;
            for (mounts) |mount| if (std.mem.eql(u8, parent, mount.path)) return true;
            return false;
        },
        .windows => {
            if (!std.ascii.eqlIgnoreCase(name, "$Recycle.Bin")) return false;
            const drive = std.mem.trimEnd(u8, parent, "\\");
            return drive.len == 2 and std.ascii.isAlphabetic(drive[0]) and drive[1] == ':';
        },
        else => return false,
    }
}
