const std = @import("std");

fn digits(rest: *[]const u8) []const u8 {
    var end: usize = 1;
    while (end < rest.len and std.ascii.isDigit(rest.*[end])) end += 1;
    const run = rest.*[0..end];
    rest.* = rest.*[end..];
    return run;
}

// Keep in sync with the live folder comparator in gpui/src/browse/sort.rs.
// Compare magnitudes without parsing integers, even for very long digit runs.
pub fn order(left: []const u8, right: []const u8) std.math.Order {
    var a = left;
    var b = right;
    var padding: std.math.Order = .eq;
    while (a.len != 0 and b.len != 0) {
        if (std.ascii.isDigit(a[0]) and std.ascii.isDigit(b[0])) {
            const x = digits(&a);
            const y = digits(&b);
            const nx = std.mem.trimStart(u8, x, "0");
            const ny = std.mem.trimStart(u8, y, "0");
            if (std.math.order(nx.len, ny.len).differ()) |result| return result;
            if (std.mem.order(u8, nx, ny).differ()) |result| return result;
            // Prefer fewer leading zeros only after comparing the rest of the name.
            if (padding == .eq) padding = std.math.order(x.len, y.len);
        } else {
            if (a[0] != b[0]) {
                if (std.math.order(std.ascii.toLower(a[0]), std.ascii.toLower(b[0])).differ()) |result| return result;
            }
            a = a[1..];
            b = b[1..];
        }
    }
    return std.math.order(a.len, b.len).differ() orelse padding.differ() orelse std.mem.order(u8, left, right);
}

fn bytes(data: ?*const anyopaque, len: c_int) []const u8 {
    const ptr: ?[*]const u8 = @ptrCast(data);
    return if (ptr) |p| p[0..@intCast(len)] else "";
}

pub fn collate(_: ?*anyopaque, a_len: c_int, a: ?*const anyopaque, b_len: c_int, b: ?*const anyopaque) callconv(.c) c_int {
    return switch (order(bytes(a, a_len), bytes(b, b_len))) {
        .lt => -1,
        .eq => 0,
        .gt => 1,
    };
}

// Match SQLite lower(CAST(name AS TEXT)) without folding every sibling
// when the primary sort key already decides the order.
pub fn tie(_: ?*anyopaque, a_len: c_int, a: ?*const anyopaque, b_len: c_int, b: ?*const anyopaque) callconv(.c) c_int {
    return switch (std.ascii.orderIgnoreCase(bytes(a, a_len), bytes(b, b_len))) {
        .lt => -1,
        .eq => 0,
        .gt => 1,
    };
}
