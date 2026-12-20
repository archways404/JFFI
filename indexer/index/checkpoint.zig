const std = @import("std");

extern fn jffi_watch_checkpoint([*:0]const u8, *[16]u8) u64;

pub const Checkpoint = struct {
    journal: [16]u8,
    event_id: i64,

    pub fn capture(path: [:0]const u8) ?Checkpoint {
        var journal: [16]u8 = undefined;
        const event = std.math.cast(i64, jffi_watch_checkpoint(path, &journal)) orelse return null;
        if (event == 0) return null;
        return .{ .journal = journal, .event_id = event };
    }

    pub fn canResume(self: Checkpoint, saved: Checkpoint) bool {
        return std.mem.eql(u8, &self.journal, &saved.journal) and saved.event_id <= self.event_id;
    }
};
