//! Identity of a worker's ordered rows. Limit and offset only select a
//! window. All other fields must match before a previous order can be used.
const std = @import("std");
const Store = @import("store.zig");
const View = @This();

root: ?i64,
parent: ?i64,
// Null is a folder listing. An empty string is a search across locations.
term: ?[]const u8 = null,
filters: Store.Filters,
page: Store.Page,
fuzzy: bool = false,
hide_noise: bool = false,
recent: []const i64 = &.{},
frequent: []const i64 = &.{},

pub fn filtered(self: View) bool {
    return self.page.category != null or self.page.file_type != null or !self.filters.empty();
}

fn sameText(a: ?[]const u8, b: ?[]const u8) bool {
    return if (a) |value| b != null and std.mem.eql(u8, value, b.?) else b == null;
}

pub fn matches(self: View, other: View) bool {
    // std.meta.eql compares slices by address. Compare their contents first,
    // then check all scalar fields, including any newly added filters.
    if (!sameText(self.term, other.term) or !sameText(self.filters.extension, other.filters.extension) or
        !sameText(self.page.file_type, other.page.file_type) or
        !std.mem.eql(i64, self.recent, other.recent) or !std.mem.eql(i64, self.frequent, other.frequent)) return false;
    var key = other;
    key.term = self.term;
    key.filters.extension = self.filters.extension;
    key.page.file_type = self.page.file_type;
    key.recent = self.recent;
    key.frequent = self.frequent;
    key.page.limit = self.page.limit;
    key.page.offset = self.page.offset;
    return std.meta.eql(self, key);
}

// Each line of worker input is released as soon as the response is sent.
pub fn copy(self: View, allocator: std.mem.Allocator) !View {
    var owned = self;
    if (self.term) |term| owned.term = try allocator.dupe(u8, term);
    if (self.filters.extension) |ext| owned.filters.extension = try allocator.dupe(u8, ext);
    if (self.page.file_type) |kind| owned.page.file_type = try allocator.dupe(u8, kind);
    owned.recent = try allocator.dupe(i64, self.recent);
    owned.frequent = try allocator.dupe(i64, self.frequent);
    return owned;
}
