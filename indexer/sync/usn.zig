//! Replay the finite interval missed while the Windows watcher was offline.
//! The caller arms ReadDirectoryChangesW first. Records written after the
//! upper bound belong to the live watch, even if they share the last page.
const std = @import("std");

const Journal = opaque {
    fn read(self: *Journal, cursor: i64, buffer: []u8) u32 {
        return jffi_usn_read(self, cursor, buffer.ptr, @intCast(buffer.len));
    }

    fn parent(self: *Journal, id: u64, buffer: []u8) c_int {
        return jffi_usn_parent(self, id, buffer.ptr, @intCast(buffer.len));
    }
};
extern fn jffi_usn_open([*:0]const u8, *const [16]u8, i64, *i64) ?*Journal;
extern fn jffi_usn_close(*Journal) void;
extern fn jffi_usn_read(*Journal, i64, [*]u8, u32) u32;
extern fn jffi_usn_parent(*Journal, u64, [*]u8, c_int) c_int;

pub const Mode = enum { entry, file_namespace, created };
const max_history = 32 * 1024 * 1024;
const page_size = 128 * 1024;

pub fn replay(allocator: std.mem.Allocator, path: [:0]const u8, key: *const [16]u8, since: i64, context: anytype, comptime changed: anytype) !i64 {
    var end: i64 = undefined;
    const journal = jffi_usn_open(path, key, since, &end) orelse return error.JournalGap;
    defer jffi_usn_close(journal);
    return replayRange(allocator, journal, since, end, context, changed);
}

fn replayRange(allocator: std.mem.Allocator, journal: anytype, since: i64, end: i64, context: anytype, comptime changed: anytype) !i64 {
    if (since <= 0 or since > end or end - since > max_history) return error.JournalGap;
    if (since == end) return end;

    const buffer = try allocator.alloc(u8, page_size);
    defer allocator.free(buffer);
    const relative = try allocator.alloc(u8, std.Io.Dir.max_path_bytes);
    defer allocator.free(relative);
    var previous: ?u64 = null;
    var prefix: usize = 0;
    var cursor = since;
    var budget: usize = max_history;
    while (cursor < end) {
        const n = journal.read(cursor, buffer);
        if (n > buffer.len or n > budget) return error.JournalGap;
        budget -= n;
        var page = try Page.open(buffer[0..n], cursor, end);
        while (try page.next()) |record| {
            if (previous != record.parent) {
                const len = journal.parent(record.parent, relative);
                if (len < 0 or len >= relative.len) return error.MissingParent;
                prefix = @intCast(len);
                if (prefix != 0) {
                    if (!validRelative(relative[0..prefix])) return error.InvalidJournal;
                    relative[prefix] = '\\';
                    prefix += 1;
                }
                previous = record.parent;
            }
            if (record.name.len > relative.len - prefix) return error.PathTooLong;
            @memcpy(relative[prefix..][0..record.name.len], record.name);
            try changed(context, relative[0 .. prefix + record.name.len], record.mode);
        }
        cursor = page.continuation;
    }
    return end;
}

fn validRelative(path: []const u8) bool {
    var parts = std.mem.splitScalar(u8, path, '\\');
    while (parts.next()) |part| {
        if (part.len == 0 or std.mem.eql(u8, part, ".") or std.mem.eql(u8, part, "..") or
            std.mem.findAny(u8, part, "/:\x00") != null) return false;
    }
    return true;
}

const Record = struct { parent: u64, name: []const u8, mode: Mode };

// Decode the documented USN_RECORD_V2 wire layout independently of host
// struct padding. A corrupt or unsupported page invalidates the entire
// pending replay. The database checkpoint advances only after reconciliation.
const Page = struct {
    bytes: []const u8,
    continuation: i64,
    fence: i64,
    lower: i64,
    name: [255 * 3]u8 = undefined,

    fn open(data: []const u8, since: i64, end: i64) !Page {
        if (data.len < 8) return error.InvalidJournal;
        const continuation = std.mem.readInt(i64, data[0..8], .little);
        if (continuation <= since) return error.JournalGap;
        return .{ .bytes = data[8..], .continuation = continuation, .fence = end, .lower = since };
    }

    fn next(self: *Page) !?Record {
        const data = self.bytes;
        if (data.len == 0) return null;
        if (data.len < 60 or std.mem.readInt(u16, data[4..6], .little) != 2) return error.InvalidJournal;
        const length = std.mem.readInt(u32, data[0..4], .little);
        const usn = std.mem.readInt(i64, data[24..32], .little);
        if (length < 60 or length % 8 != 0 or length > data.len or usn < self.lower) return error.InvalidJournal;
        if (usn >= self.continuation) return error.InvalidJournal;
        if (usn >= self.fence) return null;
        self.lower = usn + 1;
        self.bytes = data[length..];
        const parent = std.mem.readInt(u64, data[16..24], .little);
        const reasons = std.mem.readInt(u32, data[40..44], .little);
        const size = std.mem.readInt(u16, data[56..58], .little);
        const offset = std.mem.readInt(u16, data[58..60], .little);
        if (parent == 0 or size == 0 or size > 510 or size % 2 != 0 or offset < 60 or
            offset % 2 != 0 or offset > length or size > length - offset) return error.InvalidJournal;
        var wide: [255]u16 = undefined;
        @memcpy(std.mem.sliceAsBytes(wide[0 .. size / 2]), data[offset..][0..size]);
        const name = self.name[0..try std.unicode.utf16LeToUtf8(&self.name, wide[0 .. size / 2])];
        if (!validRelative(name) or std.mem.findScalar(u8, name, '\\') != null) return error.InvalidJournal;

        // A hard-link change can affect several names and the journal only
        // supplies one. Prefer a full reconciliation to missing a peer.
        const hard_link = 0x00010000;
        const create_or_replace = 0x00000100 | 0x00002000 | 0x00100000 | 0x00000800;
        const delete_or_rename_from = 0x00000200 | 0x00001000;
        if (reasons & hard_link != 0) return error.AmbiguousLink;
        return .{
            .parent = parent,
            .name = name,
            .mode = if (reasons & create_or_replace != 0) .created else if (reasons & delete_or_rename_from != 0) .file_namespace else .entry,
        };
    }
};

fn testRecord(data: *[80]u8, id: i64, reason: u32, name: []const u16) void {
    @memset(data, 0);
    std.mem.writeInt(u32, data[0..4], data.len, .little);
    std.mem.writeInt(u16, data[4..6], 2, .little);
    std.mem.writeInt(u64, data[16..24], 0xabcdef0123456789, .little);
    std.mem.writeInt(i64, data[24..32], id, .little);
    std.mem.writeInt(u32, data[40..44], reason, .little);
    std.mem.writeInt(u16, data[56..58], @intCast(name.len * 2), .little);
    std.mem.writeInt(u16, data[58..60], 60, .little);
    @memcpy(data[60..][0 .. name.len * 2], std.mem.sliceAsBytes(name));
}

test "replay both rename names, preserving Unicode and the live watcher boundary" {
    var data: [248]u8 = undefined;
    std.mem.writeInt(i64, data[0..8], 400, .little);
    testRecord(data[8..88], 160, 0x1000, std.unicode.utf8ToUtf16LeStringLiteral("old"));
    testRecord(data[88..168], 240, 0x80002000, std.unicode.utf8ToUtf16LeStringLiteral("å🗂.txt"));
    testRecord(data[168..248], 320, 0x100, std.unicode.utf8ToUtf16LeStringLiteral("later"));
    var page = try Page.open(&data, 160, 320);
    const old = (try page.next()).?;
    try std.testing.expectEqual(Mode.file_namespace, old.mode);
    try std.testing.expectEqualStrings("old", old.name);
    const new = (try page.next()).?;
    try std.testing.expectEqual(Mode.created, new.mode);
    try std.testing.expectEqual(0xabcdef0123456789, new.parent);
    try std.testing.expectEqualStrings("å🗂.txt", new.name);
    try std.testing.expect(try page.next() == null);
}

test "distinguish metadata, create and delete records, reject ambiguous links" {
    var data: [88]u8 = undefined;
    std.mem.writeInt(i64, data[0..8], 240, .little);
    const name = std.unicode.utf8ToUtf16LeStringLiteral("a");
    for ([_]u32{ 1, 0x100, 0x200 }, [_]Mode{ .entry, .created, .file_namespace }) |reason, expected| {
        testRecord(data[8..88], 160, reason, name);
        var page = try Page.open(&data, 160, 240);
        try std.testing.expectEqual(expected, (try page.next()).?.mode);
        try std.testing.expect(try page.next() == null);
    }
    testRecord(data[8..88], 160, 0x10000, name);
    var page = try Page.open(&data, 160, 240);
    try std.testing.expectError(error.AmbiguousLink, page.next());
}

test "reject truncated or inconsistent journal pages and unsupported versions" {
    var data: [88]u8 = undefined;
    std.mem.writeInt(i64, data[0..8], 240, .little);
    testRecord(data[8..88], 160, 1, std.unicode.utf8ToUtf16LeStringLiteral("file"));
    try std.testing.expectError(error.InvalidJournal, Page.open(data[0..7], 160, 240));
    try std.testing.expectError(error.JournalGap, Page.open(&data, 240, 320));
    for (9..data.len) |end| {
        var truncated = try Page.open(data[0..end], 160, 240);
        try std.testing.expectError(error.InvalidJournal, truncated.next());
    }
    for ([_]usize{ 8, 12, 32, 64, 66 }, [_]u8{ 0, 3, 240, 9, 76 }) |at, value| {
        var bad = data;
        bad[at] = value;
        var page = try Page.open(&bad, 160, 240);
        try std.testing.expectError(error.InvalidJournal, page.next());
    }
    var backwards = try Page.open(&data, 161, 240);
    try std.testing.expectError(error.InvalidJournal, backwards.next());
}

test "only relative directory components and single file names may enter replay" {
    try std.testing.expect(validRelative("Projects\\Directory"));
    try std.testing.expect(!validRelative("Projects\\..\\Directory"));
    try std.testing.expect(!validRelative("X:\\Directory"));
    var data: [88]u8 = undefined;
    std.mem.writeInt(i64, data[0..8], 240, .little);
    inline for (.{ "..", ".", "a/b", "a\\b", "a:b", "a\x00b" }) |bad| {
        testRecord(data[8..88], 160, 1, std.unicode.utf8ToUtf16LeStringLiteral(bad));
        var page = try Page.open(&data, 160, 240);
        try std.testing.expectError(error.InvalidJournal, page.next());
    }
}

// Exercise the whole replay loop on either host without opening a volume.
const TestJournal = struct {
    base: ?[]const u8 = "Projects\\Notes",
    reads: usize = 0,
    lookups: usize = 0,
    queued: usize = 0,
    interrupt: bool = false,
    reject: bool = false,

    fn read(self: *TestJournal, cursor: i64, buffer: []u8) u32 {
        self.reads += 1;
        if (cursor == 160) {
            std.mem.writeInt(i64, buffer[0..8], 240, .little);
            testRecord(buffer[8..88], 160, 1, std.unicode.utf8ToUtf16LeStringLiteral("a"));
            return 88;
        }
        if (cursor != 240 or self.interrupt) return 0;
        std.mem.writeInt(i64, buffer[0..8], 480, .little);
        testRecord(buffer[8..88], 240, 0x1000, std.unicode.utf8ToUtf16LeStringLiteral("old"));
        testRecord(buffer[88..168], 320, 0x2000, std.unicode.utf8ToUtf16LeStringLiteral("new"));
        std.mem.writeInt(u64, buffer[104..112], 1, .little);
        testRecord(buffer[168..248], 400, 0x100, std.unicode.utf8ToUtf16LeStringLiteral("live"));
        return 248;
    }

    fn parent(self: *TestJournal, id: u64, buffer: []u8) c_int {
        self.lookups += 1;
        if (id == 1) return 0; // Moved to the drive root.
        const name = self.base orelse return -1;
        @memcpy(buffer[0..name.len], name);
        return @intCast(name.len);
    }

    fn push(self: *TestJournal, path: []const u8, mode: Mode) !void {
        const expected = [_][]const u8{ "Projects\\Notes\\a", "Projects\\Notes\\old", "new" };
        const modes = [_]Mode{ .entry, .file_namespace, .created };
        if (self.queued >= expected.len) return error.ExtraRecord;
        try std.testing.expectEqualStrings(expected[self.queued], path);
        try std.testing.expectEqual(modes[self.queued], mode);
        if (self.reject and self.queued == 1) return error.TooManyChanges;
        self.queued += 1;
    }

    fn run(self: *TestJournal, start: i64, end: i64) !i64 {
        return replayRange(std.testing.allocator, self, start, end, self, push);
    }
};

test "replay across pages caches a parent and stops at the live boundary" {
    var journal: TestJournal = .{};
    try std.testing.expectEqual(400, try journal.run(160, 400));
    try std.testing.expectEqual(2, journal.reads);
    try std.testing.expectEqual(2, journal.lookups);
    try std.testing.expectEqual(3, journal.queued);
}

test "never return a new cursor on a gap, missing parent or queue failure" {
    var journal: TestJournal = .{};
    try std.testing.expectEqual(160, try journal.run(160, 160));
    try std.testing.expectError(error.JournalGap, journal.run(0, 0));
    try std.testing.expectError(error.JournalGap, journal.run(200, 150));
    try std.testing.expectError(error.JournalGap, journal.run(160, 161 + max_history));
    try std.testing.expectEqual(0, journal.reads);
    journal = .{ .base = null };
    try std.testing.expectError(error.MissingParent, journal.run(160, 400));
    journal = .{ .base = "..\\Elsewhere" };
    try std.testing.expectError(error.InvalidJournal, journal.run(160, 400));
    journal = .{ .interrupt = true };
    try std.testing.expectError(error.InvalidJournal, journal.run(160, 400));
    try std.testing.expectEqual(1, journal.queued);
    journal = .{ .reject = true };
    try std.testing.expectError(error.TooManyChanges, journal.run(160, 400));
    try std.testing.expectEqual(1, journal.queued);
}
