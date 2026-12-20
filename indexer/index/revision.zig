const std = @import("std");

pub fn publish(io: std.Io, database_path: []const u8) void {
    var path: [std.Io.Dir.max_path_bytes + ".sync-revision".len]u8 = undefined;
    const revision_path = std.fmt.bufPrint(&path, "{s}.sync-revision", .{database_path}) catch return;
    write(io, revision_path) catch |err| {
        std.log.warn("Could not publish the index revision: {s}", .{@errorName(err)});
    };
}

pub fn write(io: std.Io, path: []const u8) !void {
    const revision = try std.Io.Dir.cwd().createFile(io, path, .{});
    defer revision.close(io);
    var buffer: [64]u8 = undefined;
    const stamp = try std.fmt.bufPrint(&buffer, "{d}\n", .{std.Io.Clock.real.now(io).toNanoseconds()});
    try revision.writeStreamingAll(io, stamp);
}
