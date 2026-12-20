//! A small per-reader history of indexed folder openings. Exact wire
//! requests include the location, filters, order and requested row count.
//! A different spelling of the same request is simply a cache miss.
const std = @import("std");
const Cache = @This();
const allocator = std.heap.smp_allocator;
const max_bytes = 96 * 1024;

const Entry = struct {
    bytes: []u8 = &.{},
    split: usize = 0,
};

version: ?i64 = null,
recent: [6]Entry = @splat(.{}),

pub fn clear(self: *Cache) void {
    for (self.recent) |entry| allocator.free(entry.bytes);
    self.* = .{};
}

fn promote(self: *Cache, index: usize) void {
    const entry = self.recent[index];
    std.mem.copyBackwards(Entry, self.recent[1..][0..index], self.recent[0..index]);
    self.recent[0] = entry;
}

pub fn lookup(self: *Cache, version: i64, request: []const u8) ?[]const u8 {
    if (self.version != version) {
        self.clear();
        self.version = version;
        return null;
    }
    for (self.recent, 0..) |entry, i| {
        if (entry.split == 0) break;
        if (std.mem.eql(u8, entry.bytes[0..entry.split], request)) {
            self.promote(i);
            return entry.bytes[entry.split..];
        }
    }
    return null;
}

// A wide response or allocation failure must not prevent navigation.
pub fn remember(self: *Cache, request: []const u8, reply: []const u8) void {
    if (request.len + reply.len > max_bytes) return;
    const bytes = allocator.alloc(u8, request.len + reply.len) catch return;
    @memcpy(bytes[0..request.len], request);
    @memcpy(bytes[request.len..], reply);
    self.promote(self.recent.len - 1);
    allocator.free(self.recent[0].bytes);
    self.recent[0] = .{ .bytes = bytes, .split = request.len };
}

test "revisiting a folder retains its reply until a write or eviction" {
    var cache: Cache = .{};
    defer cache.clear();
    try std.testing.expect(cache.lookup(1, "a") == null);
    for ("abcdef") |letter| {
        var request = [1]u8{letter};
        var reply = [1]u8{std.ascii.toUpper(letter)};
        cache.remember(&request, &reply);
        request[0] = 0;
        reply[0] = 0;
    }
    try std.testing.expectEqualStrings("A", cache.lookup(1, "a").?);
    cache.remember("g", "G");
    try std.testing.expect(cache.lookup(1, "b") == null);
    try std.testing.expectEqualStrings("A", cache.lookup(1, "a").?);
    try std.testing.expectEqualStrings("G", cache.lookup(1, "g").?);
    try std.testing.expect(cache.lookup(2, "g") == null);
    try std.testing.expect(cache.lookup(2, "a") == null);
}

test "oversized folder replies do not evict working entries" {
    var cache: Cache = .{};
    defer cache.clear();
    try std.testing.expect(cache.lookup(5, "a") == null);
    const wide = try std.testing.allocator.alloc(u8, max_bytes);
    defer std.testing.allocator.free(wide);
    @memset(wide, 'x');
    cache.remember("a", wide[1..]);
    for (0..10) |_| cache.remember("b", wide);
    try std.testing.expect(cache.lookup(5, "b") == null);
    try std.testing.expectEqualStrings(wide[1..], cache.lookup(5, "a").?);
}
