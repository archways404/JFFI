const trace = @import("../trace.zig");
const std = @import("std");
const builtin = @import("builtin");
const Store = @import("../index/store.zig");
const scan = @import("../index/scan.zig");
const revision = @import("../index/revision.zig");
const volumes = @import("../volumes/mounts.zig");
const Checkpoint = @import("../index/checkpoint.zig").Checkpoint;
const access = @import("../index/access.zig");
const usn = @import("usn.zig");

const DrivePolicy = enum { ask, automatic, manual };

const DriveSettings = struct {
    automatic: []const u8,
    manual: []const u8,
    paused: []const u8,
    checking: []const u8,

    fn policy(self: DriveSettings, io: std.Io) !DrivePolicy {
        if (try exists(io, self.manual)) return .manual;
        if (try exists(io, self.automatic)) return .automatic;
        return .ask;
    }
};

const EventMode = enum(c_int) {
    entry,
    namespace,
    directory_namespace,
    subtree,
    reset,
    listing,
    delivery_gap,
    journal_gap,
    root_changed,
    file_namespace,
    hardlink,
    created,
};
const ChangeCallback = *const fn (?*anyopaque, ?[*:0]const u8, EventMode, u64) callconv(.c) void;
extern fn jffi_watch_create([*:0]const u8, ?[*:0]const u16, u64, ChangeCallback, ?*anyopaque) ?*anyopaque;
extern fn jffi_watch_destroy(*anyopaque) void;
extern fn jffi_watch_wait(timeout_ms: u32) void;
extern fn jffi_watch_short_wait(timeout_ms: u32) bool;
extern fn jffi_watch_poll(*anyopaque) c_int;
extern fn jffi_watch_link_parent(*anyopaque, [*:0]const u8) void;

const WatchedRoot = struct {
    const journal_interval_ms = 30_000;

    root: Store.Root,
    database: scan.DatabaseFiles,
    mounts: []const volumes.Mount = &.{},
    handle: ?*anyopaque = null,
    full_scan: bool = true,
    retry_access: bool = false,
    replay: bool = false,
    retried_delivery: bool = false,
    checkpoint: ?Checkpoint = null,
    pending_event: i64 = 0,
    journal_due_ms: i64 = 0,
    retry_in: u8 = 0,
    arena: std.heap.ArenaAllocator,
    dirty: std.StringHashMapUnmanaged(scan.ChangeMode) = .empty,
    path_bytes: usize = 0,

    fn onChange(context: ?*anyopaque, raw_path: ?[*:0]const u8, mode: EventMode, event_id: u64) callconv(.c) void {
        const self: *WatchedRoot = @ptrCast(@alignCast(context.?));
        if (self.full_scan) return;
        const path = raw_path orelse {
            trace.log("watch", "event history interrupted root={d} reason={s}", .{ self.root.id, @tagName(mode) });
            if (mode == .delivery_gap and self.checkpoint != null and !self.retried_delivery) {
                self.replay = true;
                return;
            }
            std.log.warn("Checking root {d} after interrupted event history ({s})", .{ self.root.id, @tagName(mode) });
            self.full_scan = true;
            return;
        };
        if (self.replay) return;
        const event = std.math.cast(i64, event_id) orelse 0;
        if (event != 0 and event <= (if (self.checkpoint) |saved| saved.event_id else 0)) return;
        const added = self.addChange(std.mem.span(path), mode) catch |err| {
            std.log.warn("Checking root {d} after an event could not be queued ({s})", .{ self.root.id, @errorName(err) });
            self.full_scan = true;
            self.clear();
            return;
        };
        if (added) self.pending_event = @max(self.pending_event, event);
    }

    fn addChange(self: *WatchedRoot, path: []const u8, mode: EventMode) !bool {
        var buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
        const relative = if (builtin.os.tag == .windows) relative: {
            const separator = if (std.mem.endsWith(u8, self.root.path, "\\")) "" else "\\";
            const absolute = try std.fmt.bufPrint(&buffer, "{s}{s}{s}", .{ self.root.path, separator, path });
            if (self.database.containsPath(absolute)) return false;
            break :relative path;
        } else relative: {
            if (self.database.containsPath(path)) return false;
            if (volumes.mountedInside(self.mounts, self.root.path, path)) return false;
            const root = std.mem.trimEnd(u8, self.root.path, "/");
            if (std.mem.eql(u8, path, root)) break :relative "";
            if (!std.mem.startsWith(u8, path, root) or path.len <= root.len or path[root.len] != '/') return false;
            break :relative path[root.len + 1 ..];
        };
        if (trace.files) trace.log("watch.file", "event root={d} mode={s} path={f}", .{ self.root.id, @tagName(mode), std.json.fmt(relative, .{}) });
        switch (mode) {
            .entry => {
                if (relative.len == 0) return false;
                try self.queue(relative, .entry);
            },
            .file_namespace, .created => {
                if (relative.len == 0) return false;
                // The event names the affected item. Refresh its parent's timestamp
                // once per batch without rewriting thousands of unchanged siblings.
                if (std.fs.path.dirname(relative)) |parent| try self.queue(parent, .entry);
                try self.queue(relative, if (mode == .created) .created else .file_name);
            },
            .hardlink => {
                if (relative.len == 0) return false;
                // Only open a supplemental watch once the path has passed
                // the profile and mount filters for this indexed drive.
                if (builtin.os.tag == .macos) {
                    const parent = std.fs.path.dirname(path) orelse return false;
                    const terminated = try std.fmt.bufPrintSentinel(&buffer, "{s}", .{parent}, 0);
                    jffi_watch_link_parent(self.handle.?, terminated);
                }
                try self.queue(std.fs.path.dirname(relative) orelse "", .listing);
            },
            .namespace, .directory_namespace => {
                if (relative.len == 0) {
                    if (mode == .namespace) return false;
                    try self.queue("", .subtree);
                    return true;
                }
                try self.queue(std.fs.path.dirname(relative) orelse "", .listing);
                if (mode == .directory_namespace) try self.queue(relative, .moved_directory);
            },
            .listing => try self.queue(relative, .listing),
            .subtree => try self.queue(relative, .subtree),
            .reset, .delivery_gap, .journal_gap, .root_changed => unreachable,
        }
        return true;
    }

    fn queue(self: *WatchedRoot, path: []const u8, mode: scan.ChangeMode) !void {
        if (self.dirty.getPtr(path)) |existing| {
            if (@backingInt(existing.*) < @backingInt(mode)) existing.* = mode;
            return;
        }
        // A foreground scan can block commits while the native queue keeps
        // draining. Bound the outstanding names too, then recover from disk.
        if (self.dirty.count() >= 131_072 or self.path_bytes + path.len > 16 * 1024 * 1024) return error.TooManyChanges;
        const allocator = self.arena.allocator();
        try self.dirty.put(allocator, try allocator.dupe(u8, path), mode);
        self.path_bytes += path.len;
    }

    fn addJournalChange(self: *WatchedRoot, path: []const u8, mode: usn.Mode) !void {
        _ = try self.addChange(path, switch (mode) {
            .entry => .entry,
            .created => .created,
            .file_namespace => .file_namespace,
        });
    }

    fn catchUp(self: *WatchedRoot, allocator: std.mem.Allocator, now: i64) void {
        const saved = self.checkpoint orelse return;
        const attaching = self.journal_due_ms == 0;
        // Live notifications do not include a USN. Periodically cover a
        // bounded journal range with the same change batch. Never move the
        // cursor just because the OS reports a newer journal position.
        if (!attaching and (self.dirty.count() == 0 or now < self.journal_due_ms)) return;
        const since = @max(saved.event_id, self.pending_event);
        const end = usn.replay(allocator, self.root.path, &saved.journal, since, self, addJournalChange) catch |err| {
            trace.log("watch", "journal unavailable root={d} reason={s}", .{ self.root.id, @errorName(err) });
            self.checkpoint = null;
            // An offline gap needs one full recovery. If only a periodic
            // checkpoint failed, the live watch has covered the interval.
            // Keep its queued paths and leave the last durable cursor alone.
            if (attaching) {
                self.clear();
                self.full_scan = true;
            }
            return;
        };
        self.pending_event = end;
        self.journal_due_ms = now + journal_interval_ms;
    }

    fn clear(self: *WatchedRoot) void {
        self.dirty = .empty;
        self.path_bytes = 0;
        self.pending_event = 0;
        _ = self.arena.reset(.{ .retain_with_limit = 64 * 1024 });
    }

    fn close(self: *WatchedRoot) void {
        if (self.handle) |handle| jffi_watch_destroy(handle);
        self.handle = null;
        self.arena.deinit();
        const allocator = std.heap.page_allocator;
        allocator.free(self.root.path);
        if (self.root.identity) |identity| allocator.free(identity);
        allocator.destroy(self);
    }
};

// A worker can outlive an app update or a macOS permission change. A fresh
// worker started by the approved app can claim the waiting worker's marker.
// The marker lock is released automatically if the new process exits. Only
// the owner of the regular sync lock can ever write to the index.
const AccessMonitor = struct {
    path: []const u8,
    waiting: ?std.Io.File = null,
    checked_startup: bool = false,
    next_check: i64 = 0,
    interval: i64 = 5000,

    fn acquire(self: *AccessMonitor, io: std.Io, lock: std.Io.File, refresh: bool) !bool {
        const request = if (refresh) request: {
            if (access.check() != .available) return false;
            break :request std.Io.Dir.cwd().openFile(io, self.path, .{
                .mode = .read_write,
                .follow_symlinks = false,
                .lock = .exclusive,
                .lock_nonblocking = true,
            }) catch return false;
        } else null;
        defer if (request) |file| file.close(io);
        const attempts: usize = if (refresh) 160 else 3;
        for (0..attempts) |attempt| {
            if (try lock.tryLock(io, .exclusive)) {
                if (builtin.os.tag == .macos) std.Io.Dir.cwd().deleteFile(io, self.path) catch {};
                return true;
            }
            if (attempt + 1 < attempts) try std.Io.sleep(io, .fromMilliseconds(30), .awake);
        }
        return false;
    }

    fn clear(self: *AccessMonitor, io: std.Io) void {
        if (self.waiting) |file| {
            file.close(io);
            self.waiting = null;
            std.Io.Dir.cwd().deleteFile(io, self.path) catch {};
        }
        self.interval = 5000;
    }

    fn handingOver(self: *AccessMonitor, io: std.Io) bool {
        const file = self.waiting orelse return false;
        if (!(file.tryLock(io, .shared) catch return false)) return true;
        file.unlock(io);
        return false;
    }

    fn poll(self: *AccessMonitor, io: std.Io, store: Store, watchers: []*WatchedRoot, allocator: std.mem.Allocator) !void {
        const now = nowMs(io);
        if (now < self.next_check) return;
        self.next_check = now + 5000;
        // A newly signed worker can lose access to a previously indexed
        // drive without ever receiving an event for the hidden changes.
        // Check once at startup, and leave unrelated folder indexes alone.
        var status: ?access.Status = null;
        if (!self.checked_startup) {
            const home = if (std.c.getenv("HOME")) |value| std.mem.span(value) else "";
            for (watchers) |watch| {
                if (watch.root.identity == null and !volumes.containsPath(watch.root.path, home)) continue;
                if (status == null) status = access.check();
                if (status != .limited) break;
                try store.rememberAccessGap(watch.root.id);
            }
            self.checked_startup = true;
        }
        const pending = try store.pendingAccessRoots(allocator);
        if (pending.len == 0) return self.clear(io);
        // Further probes only run while there is work pending online.
        if ((status orelse access.check()) != .available) {
            if (self.waiting == null) {
                self.waiting = std.Io.Dir.cwd().createFile(io, self.path, .{ .exclusive = true, .read = true }) catch null;
            }
            self.next_check = now + self.interval;
            self.interval = @min(60_000, self.interval * 2);
            return;
        }
        self.clear(io);
        for (watchers) |watch| {
            if (std.mem.indexOfScalar(i64, pending, watch.root.id) != null)
                watch.retry_access = true;
        }
    }
};

pub fn run(io: std.Io, database_path: [:0]const u8, benchmark_parent: ?i32, refresh: bool) !void {
    const allocator = std.heap.page_allocator;
    var scratch = std.heap.ArenaAllocator.init(allocator);
    defer scratch.deinit();
    const persistent = scratch.allocator();
    const lock_path = try std.fmt.allocPrint(persistent, "{s}.sync-lock", .{database_path});
    const pause_path = try std.fmt.allocPrint(persistent, "{s}.sync-paused", .{database_path});
    const revision_path = try std.fmt.allocPrint(persistent, "{s}.sync-revision", .{database_path});
    const drive_settings: DriveSettings = .{
        .automatic = try std.fmt.allocPrint(persistent, "{s}.auto-index-drives", .{database_path}),
        .manual = try std.fmt.allocPrint(persistent, "{s}.manual-index-drives", .{database_path}),
        .paused = pause_path,
        .checking = try std.fmt.allocPrint(persistent, "{s}.sync-checking", .{database_path}),
    };
    const lock = try std.Io.Dir.cwd().createFile(io, lock_path, .{ .truncate = false, .read = true });
    defer lock.close(io);
    var permissions: AccessMonitor = .{ .path = try std.fmt.allocPrint(persistent, "{s}.sync-limited", .{database_path}) };
    if (try exists(io, pause_path) and refresh) return;
    if (!try permissions.acquire(io, lock, refresh)) return;
    defer permissions.clear(io);
    // Only the lock owner may clear status left behind by a previous process.
    std.Io.Dir.cwd().deleteFile(io, drive_settings.checking) catch {};
    if (try exists(io, pause_path)) return;

    var directory_buffer: [std.Io.Dir.max_path_bytes]u8 = undefined;
    const directory = try std.Io.Dir.cwd().openDir(io, std.fs.path.dirname(database_path) orelse ".", .{});
    defer directory.close(io);
    const length = try directory.realPath(io, &directory_buffer);
    const database: scan.DatabaseFiles = .{ .directory = directory_buffer[0..length], .name = std.fs.path.basename(database_path) };

    const store = try Store.open(database_path, true);
    defer store.close();
    // A long-lived writer could otherwise keep the high-water mark of a
    // large catch-up batch on disk long after its WAL has been checkpointed.
    try store.exec("PRAGMA journal_size_limit=16777216;");
    var watchers: std.ArrayList(*WatchedRoot) = .empty;
    defer {
        for (watchers.items) |watch| watch.close();
        watchers.deinit(allocator);
    }
    var iteration = std.heap.ArenaAllocator.init(allocator);
    defer iteration.deinit();
    var batch = std.heap.ArenaAllocator.init(allocator);
    defer batch.deinit();
    var pacing: Pacing = .{};
    var connected = std.heap.ArenaAllocator.init(allocator);
    defer connected.deinit();
    var previous_drives: ?[]const []const u8 = null;
    var previous_policy: ?DrivePolicy = null;
    std.log.info("Background sync started", .{});

    while (!try exists(io, pause_path)) {
        if (builtin.os.tag == .macos and permissions.handingOver(io)) {
            std.log.info("Handing sync over to the worker with protected folder access", .{});
            return;
        }
        // A killed benchmark must never orphan a temporary sync process.
        // Regular workers and login items deliberately outlive their parent.
        if (builtin.os.tag == .macos and benchmark_parent != null and
            (benchmark_parent.? <= 1 or std.c.getppid() != benchmark_parent.?)) return;
        _ = iteration.reset(.retain_capacity);
        var roots = try store.loadRoots(iteration.allocator());
        for (roots) |root| {
            if (!root.initializing) continue;
            scan.discardInterrupted(store, io, database_path) catch |err| {
                std.log.warn("Could not check the interrupted first scan: {s}", .{@errorName(err)});
            };
            break;
        }
        const drive_policy = try drive_settings.policy(io);
        const discovered: ?[]volumes.Mount =
            volumes.load(iteration.allocator()) catch |err| unavailable: {
                std.log.warn("Could not discover mounted drives: {s}", .{@errorName(err)});
                break :unavailable null;
            };
        var drives_changed = false;
        if (discovered) |mounts| {
            if (refreshDriveLocations(store, roots, mounts)) {
                drives_changed = true;
                roots = try store.loadRoots(iteration.allocator());
            }
        }
        try refreshWatchers(&watchers, roots, database);

        for (watchers.items) |watch| {
            watch.mounts = discovered orelse &.{};
            try ensureWatch(store, io, watch);
        }

        if (builtin.os.tag == .macos) {
            permissions.poll(io, store, watchers.items, iteration.allocator()) catch |err| {
                if (err != error.IndexBusy) std.log.warn("Could not check pending folder access: {s}", .{@errorName(err)});
            };
        }

        if (drive_policy != .ask or discovered != null) {
            const queued = try store.loadDrivePrompts(iteration.allocator());
            const active_mounts = if (drive_policy == .ask) discovered.? else &.{};
            drives_changed = pruneDrivePrompts(store, queued, active_mounts, roots) or drives_changed;
        }

        if (previous_policy != drive_policy) {
            trace.log("sync", "drive policy={s} indexed roots={d}", .{ @tagName(drive_policy), roots.len });
            _ = connected.reset(.retain_capacity);
            previous_drives = null;
            previous_policy = drive_policy;
        }
        if (drive_policy != .manual) {
            if (discovered) |mounts| {
                if (previous_drives) |previous| {
                    drives_changed = (try handleNewDrives(store, io, database_path, drive_settings, drive_policy, mounts, previous, roots)) or drives_changed;
                }
                _ = connected.reset(.retain_capacity);
                previous_drives = try driveSnapshot(connected.allocator(), mounts);
            }
        }
        if (drives_changed) {
            trace.log("sync", "mounted drive state changed", .{});
            try revision.write(io, revision_path);
        }

        // Keep drive discovery, reattachment and retries on their own cadence.
        // Native notifications on either platform can wake us between checks.
        const maintenance = nowMs(io) + 950;
        _ = pollRoots(watchers.items);
        while (!try exists(io, pause_path)) {
            _ = batch.reset(.{ .retain_with_limit = 1024 * 1024 });
            var changed = false;
            for (watchers.items) |watch| {
                if (watch.handle == null) continue;
                changed = reconcileWatch(store, io, watch, database_path, drive_settings, batch.allocator()) or changed;
            }
            if (changed) try revision.write(io, revision_path);
            if (!try pacing.collect(io, watchers.items, maintenance)) break;
        }
    }
    std.log.info("Background sync paused", .{});
}

fn nowMs(io: std.Io) i64 {
    return std.Io.Clock.awake.now(io).toMilliseconds();
}

fn pollRoots(watchers: []*WatchedRoot) bool {
    var ready = false;
    for (watchers) |watch| {
        const handle = watch.handle orelse continue;
        const result = jffi_watch_poll(handle);
        if (result < 0) {
            disconnect(watch);
        } else if (result > 0 and (watch.replay or watch.full_scan or watch.dirty.count() != 0)) {
            ready = true;
        }
    }
    return ready;
}

const Pacing = struct {
    last_batch: ?i64 = null,
    delay: i64 = 8,

    fn collect(self: *Pacing, io: std.Io, watchers: []*WatchedRoot, maintenance: i64) !bool {
        while (true) {
            const remaining = maintenance - nowMs(io);
            if (remaining <= 0) return false;
            jffi_watch_wait(@intCast(remaining));
            if (!pollRoots(watchers)) continue;
            // Completions keep draining while we group a burst. Don't extend
            // the deadline on each event or a busy root could starve others.
            const now = nowMs(io);
            const busy = if (self.last_batch) |last| now - last < 80 else false;
            self.delay = if (busy) @min(128, self.delay * 2) else 8;
            const first = builtin.os.tag == .windows and !busy;
            const delay = @min(if (first) @as(i64, 4) else self.delay, maintenance - now);
            if (delay > 0 and !(first and jffi_watch_short_wait(@intCast(delay)))) {
                try std.Io.sleep(io, .fromMilliseconds(delay), .awake);
            }
            _ = pollRoots(watchers);
            self.last_batch = nowMs(io);
            return true;
        }
    }
};

fn exists(io: std.Io, path: []const u8) !bool {
    std.Io.Dir.cwd().access(io, path, .{}) catch |err| switch (err) {
        error.FileNotFound => return false,
        else => return err,
    };
    return true;
}

fn driveSnapshot(allocator: std.mem.Allocator, mounts: []const volumes.Mount) ![]const []const u8 {
    var paths: std.ArrayList([]const u8) = .empty;
    for (mounts) |mount| {
        if (volumes.autoIndexable(mount)) try paths.append(allocator, try allocator.dupe(u8, mount.identity orelse mount.path));
    }
    return paths.items;
}

fn refreshDriveLocations(store: Store, roots: []const Store.Root, mounts: []const volumes.Mount) bool {
    var changed = false;
    for (roots) |root| {
        if (root.initializing) continue;
        const mounted = if (root.identity) |identity|
            volumes.matchingDrive(mounts, identity, root.path)
        else if (volumes.looksLikeDrive(root.path))
            volumes.driveAt(mounts, root.path)
        else
            continue;
        const identity = if (mounted) |drive| drive.identity else root.identity;
        const path = if (mounted) |drive| drive.path else null;
        if (root.online == (path != null) and (path == null or std.mem.eql(u8, root.path, path.?)) and (root.identity != null or identity == null)) continue;
        changed = (store.updateDrive(root, identity, path) catch continue) or changed;
    }
    return changed;
}

fn isDriveIndexed(mount: volumes.Mount, roots: []const Store.Root, include_initializing: bool) bool {
    for (roots) |root| {
        if (root.initializing and !include_initializing) continue;
        if (root.identity) |id| {
            if (mount.identity != null and std.mem.eql(u8, id, mount.identity.?)) return true;
        } else if (root.online and volumes.sameDrivePath(mount.path, root.path)) return true;
    }
    return false;
}

fn pruneDrivePrompts(store: Store, queued: []const []const u8, mounts: []const volumes.Mount, roots: []const Store.Root) bool {
    var changed = false;
    for (queued) |path| {
        if (volumes.driveAt(mounts, path)) |mount| {
            if (!isDriveIndexed(mount, roots, false)) continue;
        }
        store.dismissDrivePrompt(path) catch continue;
        changed = true;
    }
    return changed;
}

fn handleNewDrives(store: Store, io: std.Io, database_path: []const u8, settings: DriveSettings, policy: DrivePolicy, mounts: []volumes.Mount, previous: []const []const u8, roots: []const Store.Root) !bool {
    var changed = false;
    for (mounts) |*mount| {
        if (!volumes.autoIndexable(mount.*) or isDriveIndexed(mount.*, roots, true)) continue;
        for (previous) |path| {
            if (std.mem.eql(u8, mount.identity orelse mount.path, path)) break;
        } else {
            if (try settings.policy(io) != policy or try exists(io, settings.paused)) break;
            if (policy == .ask) {
                store.queueDrivePrompt(mount.path) catch |err| {
                    if (err == error.IndexBusy) mount.selectable = false;
                    std.log.warn("Could not queue newly connected drive: {s}", .{@errorName(err)});
                    continue;
                };
                changed = true;
                continue;
            }
            const result = scan.indexNewRoot(store, io, mount.path, database_path) catch |err| {
                // Leave a busy scan eligible for retry on the next poll.
                if (err == error.IndexBusy) mount.selectable = false;
                std.log.warn("Automatic drive indexing unavailable: {s}", .{@errorName(err)});
                continue;
            };
            if (result) |summary| {
                std.log.info("Automatically indexed root {d}: {d} entries, {d} skipped", .{ summary.rootId, summary.entries, summary.skipped });
                changed = true;
            }
        }
    }
    return changed;
}

fn refreshWatchers(watchers: *std.ArrayList(*WatchedRoot), roots: []const Store.Root, database: scan.DatabaseFiles) !void {
    const allocator = std.heap.page_allocator;
    var index: usize = 0;
    while (index < watchers.items.len) {
        const watch = watchers.items[index];
        for (roots) |root| {
            if (root.online and !root.initializing and root.id == watch.root.id and std.mem.eql(u8, root.path, watch.root.path) and
                std.mem.eql(u8, root.identity orelse "", watch.root.identity orelse "")) break;
        } else {
            const removed = watchers.swapRemove(index);
            removed.close();
            continue;
        }
        index += 1;
    }
    for (roots) |root| {
        if (!root.online or root.initializing) continue;
        for (watchers.items) |watch| {
            if (watch.root.id == root.id) break;
        } else {
            try watchers.ensureUnusedCapacity(allocator, 1);
            const watch = try allocator.create(WatchedRoot);
            errdefer allocator.destroy(watch);
            const path = try allocator.dupeSentinel(u8, root.path, 0);
            errdefer allocator.free(path);
            watch.* = .{
                .root = .{ .id = root.id, .path = path, .identity = if (root.identity) |id| try allocator.dupe(u8, id) else null },
                .database = database,
                .arena = std.heap.ArenaAllocator.init(allocator),
            };
            watchers.appendAssumeCapacity(watch);
        }
    }
}

fn ensureWatch(store: Store, io: std.Io, watch: *WatchedRoot) !void {
    if (watch.handle != null) return;
    if (watch.retry_in > 0) {
        watch.retry_in -= 1;
        return;
    }
    const metadata = std.Io.Dir.cwd().statFile(io, watch.root.path, .{ .follow_symlinks = false }) catch {
        watch.retry_in = 5;
        return;
    };
    if (metadata.kind != .directory) {
        watch.retry_in = 5;
        return;
    }
    const wide: ?[:0]u16 = if (builtin.os.tag == .windows) try std.unicode.wtf8ToWtf16LeAllocZ(std.heap.page_allocator, watch.root.path) else null;
    defer if (wide) |value| std.heap.page_allocator.free(value);
    const journal = Checkpoint.capture(watch.root.path);
    const saved = try store.loadCheckpoint(watch.root);
    const resume_at = if (journal != null and saved != null and journal.?.canResume(saved.?)) saved else null;
    const since = if (resume_at orelse journal) |checkpoint| @as(u64, @intCast(checkpoint.event_id)) else 0;
    watch.handle = jffi_watch_create(watch.root.path, if (wide) |value| value.ptr else null, since, WatchedRoot.onChange, watch);
    if (watch.handle == null) {
        std.log.warn("Could not watch indexed root {d}", .{watch.root.id});
        watch.retry_in = 5;
    } else {
        watch.checkpoint = resume_at orelse journal;
        watch.journal_due_ms = 0;
        watch.full_scan = resume_at == null;
        trace.log("watch", "attached root={d} resuming={}", .{ watch.root.id, resume_at != null });
    }
}

fn disconnect(watch: *WatchedRoot) void {
    if (watch.handle) |handle| jffi_watch_destroy(handle);
    watch.handle = null;
    watch.retry_in = 5;
    watch.full_scan = true;
    watch.clear();
}

fn reconcileWatch(store: Store, io: std.Io, watch: *WatchedRoot, database_path: []const u8, settings: DriveSettings, allocator: std.mem.Allocator) bool {
    if (watch.replay) {
        watch.replay = false;
        if (!watch.full_scan) {
            watch.retried_delivery = true;
            trace.log("watch", "retrying delivery from checkpoint root={d}", .{watch.root.id});
            if (watch.handle) |handle| jffi_watch_destroy(handle);
            watch.handle = null;
            watch.clear();
            return false;
        }
    }
    // Arm the directory watch before sampling the journal's upper bound.
    // Any later changes will arrive in the live notification queue.
    if (builtin.os.tag == .windows and !watch.full_scan) watch.catchUp(allocator, nowMs(io));
    if (!watch.full_scan and !watch.retry_access and watch.dirty.count() == 0) return false;
    // Continue draining events during a manual scan instead of repeatedly
    // waiting on SQLite's busy timeout. Keep the queue and checkpoint intact.
    const guard = (scan.lockScan(io, database_path) catch return false) orelse {
        trace.log("sync", "deferred during scan root={d}", .{watch.root.id});
        return false;
    };
    if (watch.full_scan or watch.retry_access) {
        defer guard.close(io);
        const retry = watch.retry_access and !watch.full_scan;
        watch.retry_access = false;
        // A manual reindex may already have handled these paths while the
        // scan lock was busy. Reload the current list under that same lock.
        var changes: ?[]const scan.Change = null;
        if (retry) {
            const paths = store.accessPaths(allocator, watch.root.id) catch |err| {
                std.log.warn("Could not load access retries for root {d}: {s}", .{ watch.root.id, @errorName(err) });
                return false;
            };
            if (paths.len == 0 or access.check() != .available) return false;
            if (paths[0].len != 0) {
                const batch = allocator.alloc(scan.Change, paths.len) catch return false;
                for (paths, batch) |path, *item| item.* = .{ .path = path, .mode = .subtree };
                changes = batch;
            }
        }
        if (changes == null) trace.log("sync", "reconcile entire root={d}", .{watch.root.id});
        // Even when the old journal interval expired, a full pass establishes
        // a new starting point for the next launch.
        const checkpoint = if (changes == null) Checkpoint.capture(watch.root.path) else null;
        // Clear recovery progress before reporting completion or a retry.
        const outcome = recovery: {
            const marker = std.Io.Dir.cwd().createFile(io, settings.checking, .{ .exclusive = true }) catch null;
            defer if (marker) |file| {
                file.close(io);
                std.Io.Dir.cwd().deleteFile(io, settings.checking) catch {};
            };
            var progress: scan.Progress = .{ .output = .{ .recovery = .{ .file = marker, .pause = settings.paused, .access = retry } } };
            break :recovery scan.reconcileChanges(store, io, watch.root, database_path, changes, checkpoint, &progress);
        };
        const result = outcome catch |err| {
            if (err == error.IndexBusy or err == error.SyncPaused or err == error.AccessChanged) return false;
            if (err != error.RootNotFound) std.log.warn("Root {d} reconciliation unavailable: {s}", .{ watch.root.id, @errorName(err) });
            if (!retry or err == error.RootNotFound or err == error.LocationUnavailable) disconnect(watch);
            return false;
        };
        if (changes) |batch| {
            // Preserve the live event queue and checkpoint. This pass only
            // checked the previously denied paths, not the rest of the drive.
            std.log.info("Retried access in root {d}: {d} paths, {d} entries, {d} skipped", .{ result.rootId, batch.len, result.entries, result.skipped });
            return true;
        }
        std.log.info("Synced root {d}: {d} entries, {d} skipped", .{ result.rootId, result.entries, result.skipped });
        watch.full_scan = false;
        watch.retried_delivery = false;
        watch.checkpoint = checkpoint;
        watch.clear();
        if (builtin.os.tag == .windows) {
            // ReadDirectoryChangesW kept collecting during recovery. Keep it
            // armed to avoid a loop if the journal is readable but a replay
            // cannot resolve every parent. An overflow still triggers retry.
            watch.journal_due_ms = nowMs(io) + WatchedRoot.journal_interval_ms;
        } else if (checkpoint != null) {
            // Replay from the scan's starting event ID. The old stream's
            // delivery buffer may have overflowed during a long scan.
            if (watch.handle) |handle| jffi_watch_destroy(handle);
            watch.handle = null;
        }
        return true;
    }
    // An ordinary incremental batch shouldn't make the user's Reindex button
    // fail. SQLite still serializes writes if a scan starts after this check.
    guard.close(io);

    const changes = allocator.alloc(scan.Change, watch.dirty.count()) catch return false;
    var pending = watch.dirty.iterator();
    for (changes) |*change| {
        const item = pending.next().?;
        change.* = .{ .path = item.key_ptr.*, .mode = item.value_ptr.* };
    }
    std.sort.pdq(scan.Change, changes, {}, changeBefore);
    trace.log("sync", "apply changed paths root={d} paths={d}", .{ watch.root.id, changes.len });
    const checkpoint: ?Checkpoint = if (watch.checkpoint) |saved|
        .{ .journal = saved.journal, .event_id = @max(saved.event_id, watch.pending_event) }
    else
        null;
    const result = scan.reconcileChanges(store, io, watch.root, database_path, changes, checkpoint, null) catch |err| {
        switch (err) {
            error.IndexBusy => {},
            error.RootNotFound, error.FileNotFound, error.NotDir => disconnect(watch),
            else => std.log.warn("Root {d} changes will retry: {s}", .{ watch.root.id, @errorName(err) }),
        }
        return false;
    };
    watch.checkpoint = checkpoint;
    watch.retried_delivery = false;
    watch.clear();
    std.log.info("Synced changes in root {d}: {d} paths, {d} entries, {d} skipped", .{ result.rootId, changes.len, result.entries, result.skipped });
    // A committed listing can prune the last child without visiting any
    // new entries. Publish a revision for that batch as well.
    return true;
}

fn changeBefore(_: void, left: scan.Change, right: scan.Change) bool {
    // Refresh a replaced directory before its parent listing creates new rows.
    if ((left.mode == .moved_directory) != (right.mode == .moved_directory)) return left.mode == .moved_directory;
    return std.mem.lessThan(u8, left.path, right.path);
}
