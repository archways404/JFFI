const std = @import("std");
const builtin = @import("builtin");

var clock: ?std.Io = null;
var worker = false;
pub var files: bool = false;

pub fn init(process: std.process.Init, command: []const u8) void {
    if (builtin.mode != .debug) return;
    const level = process.environ_map.get("JFFI_TRACE") orelse return;
    worker = std.mem.eql(u8, command, "sync");
    files = std.mem.eql(u8, level, "files");
    if (files or std.mem.eql(u8, level, "events")) clock = process.io;
}

pub fn log(comptime scope: []const u8, comptime format: []const u8, args: anytype) void {
    const io = clock orelse return;
    const ms = @divFloor(std.Io.Clock.real.now(io).toNanoseconds(), std.time.ns_per_ms);
    std.debug.print("@{d} " ++ scope ++ " " ++ format ++ "\n", .{ms} ++ args);
}

pub fn standardLog(comptime level: std.log.Level, comptime scope: @EnumLiteral(), comptime format: []const u8, args: anytype) void {
    if (worker and clock != null) {
        log("worker", level.asText() ++ ": " ++ format, args);
    } else {
        std.log.defaultLog(level, scope, format, args);
    }
}
