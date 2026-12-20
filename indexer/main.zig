const std = @import("std");
const builtin = @import("builtin");
const Store = @import("index/store.zig");
const scan = @import("index/scan.zig");
const rename = @import("index/rename.zig");
const imports = @import("index/import_windows.zig");
const revision = @import("index/revision.zig");
const Category = @import("index/file_types.zig").Category;
const sync = @import("sync/service.zig");
const mounts = @import("volumes/mounts.zig");

const trace = @import("trace.zig");

pub const std_options: std.Options = .{ .logFn = trace.standardLog };

pub fn main(init: std.process.Init) !void {
    var buffer: [32 * 1024]u8 = undefined;
    var stdout = std.Io.File.stdout().writerStreaming(init.io, &buffer);
    const writer = &stdout.interface;
    const args = try init.minimal.args.toSlice(init.arena.allocator());

    const command = if (args.len > 1) args[1] else "check";
    trace.init(init, command);
    if (builtin.os.tag == .windows)
        @import("index/directory.zig").legacy_directory_info = init.environ_map.get("JFFI_LEGACY_DIRECTORY_INFO") != null;
    scan.disable_mft = init.environ_map.get("JFFI_DISABLE_MFT") != null;
    scan.disable_pipeline = init.environ_map.get("JFFI_DISABLE_PIPELINE") != null;
    if (init.environ_map.get("JFFI_SCAN_READERS")) |value|
        scan.reader_count = std.fmt.parseInt(usize, value, 10) catch 0;
    scan.diagnostics = init.environ_map.get("JFFI_SCAN_STATS") != null;
    trace.log("command", "dispatch {s}", .{command});
    run(init.io, init.arena.allocator(), args[1..], writer) catch |err| {
        if (err == error.InvalidArguments) {
            std.debug.print(
                \\Usage: jffi-engine init DATABASE
                \\       jffi-engine scan DATABASE FOLDER [--progress]
                \\       jffi-engine scan-drive DATABASE PATH VOLUME_ID [--progress]
                \\       jffi-engine reindex DATABASE ROOT_ID [--progress]
                \\       jffi-engine remove-root DATABASE ROOT_ID
                \\       jffi-engine reset-index DATABASE --confirm
                \\       jffi-engine drives
                \\       jffi-engine check-disk-access (macOS)
                \\       jffi-engine drive-prompts DATABASE
                \\       jffi-engine dismiss-drive DATABASE PATH
                \\       jffi-engine roots DATABASE
                \\       jffi-engine list DATABASE ROOT_ID [--parent ENTRY_ID] [OPTIONS] [--locate ENTRY_ID | --locate-name NAME | --locate-end | --locate-prefix TEXT [--after ENTRY_ID]]
                \\       jffi-engine usage DATABASE ROOT_ID [PARENT_ID] [--complete|--folders|--allocated]
                \\       jffi-engine folder-sizes DATABASE ROOT_ID ENTRY_IDS_JSON
                \\       jffi-engine folder-locations DATABASE ENTRY_IDS_JSON
                \\       jffi-engine browse DATABASE ABSOLUTE_PATH
                \\       jffi-engine lookup-folder DATABASE ABSOLUTE_PATH
                \\       jffi-engine search DATABASE TERM [--scope-root ROOT_ID [--scope-parent ENTRY_ID]] [--include-offline] [--fuzzy] [--hide-noise] [--count] [OPTIONS]
                \\       jffi-engine search-server DATABASE
                \\       jffi-engine rename DATABASE ROOT_ID ENTRY_ID NAME
                \\       jffi-engine rename-batch DATABASE ROOT_ID PARENT_ID_OR_0 [--check | --record-undo] < CHANGES_JSON
                \\       jffi-engine create-folder DATABASE ROOT_ID PARENT_ID_OR_0 NAME [--record-undo]
                \\       jffi-engine create-file DATABASE ROOT_ID PARENT_ID_OR_0 NAME [--record-undo]
                \\       jffi-engine move-file DATABASE ROOT_ID ENTRY_ID DESTINATION_ROOT_ID [DESTINATION_FOLDER_ID]
                \\       jffi-engine move-files DATABASE DESTINATION_ROOT_ID DESTINATION_FOLDER_ID_OR_0 SOURCES_JSON [--record-undo]
                \\       jffi-engine copy-files DATABASE DESTINATION_ROOT_ID DESTINATION_FOLDER_ID_OR_0 SOURCES_JSON [--report-conflicts | --keep-both] [--record-undo]
                \\       jffi-engine import-files DATABASE DESTINATION_ROOT_ID DESTINATION_FOLDER_ID_OR_0 [--check | --checked [--keep-both]] [--record-undo] < SOURCES_JSON
                \\       jffi-engine undo-items DATABASE < RECEIPTS_JSON
                \\       jffi-engine undo-moves DATABASE RECEIPTS_JSON [--record-undo]
                \\       jffi-engine trash-entries DATABASE SOURCES_JSON [--record-undo]
                \\       jffi-engine discard-interrupted DATABASE [--startup]
                \\       jffi-engine resolve-file DATABASE ROOT_ID ENTRY_ID [--media-only]
                \\       jffi-engine resolve-entry DATABASE ROOT_ID ENTRY_ID
                \\       jffi-engine resolve-entries DATABASE ROOT_ID ENTRY_IDS_JSON [--thumbnails]
                \\       jffi-engine lookup-entries DATABASE ROOT_ID RELATIVE_PATH...
                \\       jffi-engine sync DATABASE [--refresh-access (macOS)]
                \\Options: --category CATEGORY, --type FILE_TYPE, --extension TEXT, --limit 1-1000, --offset OFFSET --sort COLUMN --direction asc|desc
                \\         --min-size BYTES, --max-size BYTES, --modified-from UNIX_MS, --modified-before UNIX_MS
                \\Lower bounds are inclusive and upper bounds are exclusive. Size bounds select files only.
                \\Locate returns the zero-based offset and total. Omit --limit and --offset when locating.
                \\Prefix lookup also returns the matching ID. --after starts past a visible sibling and wraps.
                \\Categories: images, video, audio, documents, code, archives, other
                \\
            , .{});
        } else {
            std.log.err("Indexer command failed: {s}", .{@errorName(err)});
        }
        std.process.exit(1);
    };
    trace.log("command", "completed {s}", .{command});
    if (!std.mem.eql(u8, command, "search-server")) {
        try writer.writeByte('\n');
        try writer.flush();
    }
}

fn run(io: std.Io, allocator: std.mem.Allocator, args: []const [:0]const u8, writer: *std.Io.Writer) !void {
    if (args.len == 0) {
        return std.json.Stringify.value(.{
            .event = "engine.check",
            .zig = builtin.zig_version_string,
            .target = @tagName(builtin.cpu.arch) ++ "-" ++ @tagName(builtin.os.tag),
            .mode = @tagName(builtin.mode),
        }, .{}, writer);
    }

    if (builtin.os.tag == .macos and std.mem.eql(u8, args[0], "check-disk-access")) {
        if (args.len != 1) return error.InvalidArguments;
        return std.json.Stringify.value(@tagName(@import("index/access.zig").check()), .{}, writer);
    }
    if (std.mem.eql(u8, args[0], "drives")) {
        if (args.len != 1) return error.InvalidArguments;
        return mounts.writeSelectable(allocator, writer);
    }
    if (args.len < 2 or args[1].len == 0) return error.InvalidArguments;
    const command = std.meta.stringToEnum(enum {
        init,
        scan,
        @"scan-drive",
        reindex,
        @"remove-root",
        @"reset-index",
        roots,
        list,
        usage,
        @"folder-sizes",
        @"folder-locations",
        browse,
        @"lookup-folder",
        search,
        @"search-server",
        @"resolve-file",
        @"resolve-entry",
        @"resolve-entries",
        @"lookup-entries",
        rename,
        @"rename-batch",
        @"create-folder",
        @"create-file",
        @"move-file",
        @"move-files",
        @"copy-files",
        @"import-files",
        @"undo-items",
        @"undo-moves",
        @"trash-entries",
        sync,
        @"drive-prompts",
        @"dismiss-drive",
        @"discard-interrupted",
    }, args[0]) orelse return error.InvalidArguments;
    switch (command) {
        .init, .roots, .sync, .@"drive-prompts", .@"discard-interrupted", .@"search-server", .@"undo-items" => {},
        else => if (args.len < 3) return error.InvalidArguments,
    }
    switch (command) {
        .init => {
            if (args.len != 2) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try writer.writeAll("null");
        },
        .scan, .@"scan-drive", .reindex => {
            const required: usize = if (command == .@"scan-drive") 4 else 3;
            const show_progress = args.len == required + 1 and std.mem.eql(u8, args[required], "--progress");
            if ((args.len != required and !show_progress) or args[2].len == 0) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            var buffer: [256]u8 = undefined;
            var stderr = std.Io.File.stderr().writerStreaming(io, &buffer);
            var progress: scan.Progress = .{ .output = .{ .stream = &stderr.interface } };
            const reporter = if (show_progress) &progress else null;
            const result = if (command == .reindex) reindex: {
                const id = try parseId(args[2]);
                const root = (try store.findRoot(allocator, id)) orelse return error.RootNotFound;
                break :reindex try scan.reindex(store, io, root, try scan.availablePath(allocator, root), args[1], reporter);
            } else if (command == .@"scan-drive")
                try scan.runDrive(store, io, args[2], args[3], args[1], reporter)
            else
                try scan.run(store, io, args[2], args[1], reporter);
            try std.json.Stringify.value(result, .{}, writer);
        },
        .@"discard-interrupted" => {
            if (args.len == 3 and std.mem.eql(u8, args[2], "--startup")) {
                scan.cleanupInterruptedAtStartup(io, args[1]) catch |err| switch (err) {
                    error.IndexBusy => return writer.writeAll("false"),
                    else => return err,
                };
                return writer.writeAll("true");
            }
            if (args.len != 2) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try scan.discardInterrupted(store, io, args[1]);
            try writer.writeAll("null");
        },
        .@"remove-root" => {
            if (args.len != 3) return error.InvalidArguments;
            const id = try parseId(args[2]);
            const lock = (try scan.lockScan(io, args[1])) orelse return error.IndexBusy;
            defer lock.close(io);
            const store = try Store.open(args[1], true);
            defer store.close();
            const removed = try store.removeRoot(id);
            if (removed) revision.publish(io, args[1]);
            try std.json.Stringify.value(removed, .{}, writer);
        },
        .@"reset-index" => {
            if (args.len != 3 or !std.mem.eql(u8, args[2], "--confirm")) return error.InvalidArguments;
            // SQLite NOFOLLOW also rejects macOS directory aliases such as
            // /var. Resolve the parent, but never follow a linked index file.
            const dir = try std.Io.Dir.cwd().openDir(io, std.fs.path.dirname(args[1]) orelse ".", .{});
            defer dir.close(io);
            var buf: [std.Io.Dir.max_path_bytes]u8 = undefined;
            const parent = buf[0..try dir.realPath(io, &buf)];
            const path = try std.fs.path.joinZ(allocator, &.{ parent, std.fs.path.basename(args[1]) });
            defer allocator.free(path);
            const lock = (try scan.lockScan(io, path)) orelse return error.IndexBusy;
            defer lock.close(io);
            try Store.resetIndex(path);
            revision.publish(io, path);
            try writer.writeAll("true");
        },
        .roots => {
            if (args.len != 2) return error.InvalidArguments;
            const store = try Store.open(args[1], false);
            defer store.close();
            try store.listRoots(writer);
        },
        .@"drive-prompts" => {
            if (args.len != 2) return error.InvalidArguments;
            const store = try Store.open(args[1], false);
            defer store.close();
            const paths = try store.loadDrivePrompts(allocator);
            if (paths.len == 0) return writer.writeAll("[]");
            var json: std.json.Stringify = .{ .writer = writer };
            try json.beginArray();
            for (try mounts.load(allocator)) |mount| {
                if (!mounts.autoIndexable(mount)) continue;
                for (paths) |path| {
                    if (!mounts.sameDrivePath(path, mount.path)) continue;
                    try json.write(.{ .path = path, .name = mounts.displayName(mount), .identity = mount.identity });
                    break;
                }
            }
            try json.endArray();
        },
        .@"dismiss-drive" => {
            if (args.len != 3 or args[2].len == 0) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try store.dismissDrivePrompt(args[2]);
            try writer.writeAll("null");
        },
        .list, .search => {
            const options = try parseOptions(args[2..], command == .list);
            const store = try Store.open(args[1], false);
            defer store.close();
            try options.execute(store, null, writer);
        },
        .usage => {
            const usage = @import("index/usage.zig");
            const last = args[args.len - 1];
            const mode: usage.Mode = if (std.mem.eql(u8, last, "--complete"))
                .complete
            else if (std.mem.eql(u8, last, "--folders"))
                .folders
            else if (std.mem.eql(u8, last, "--allocated"))
                .allocated
            else
                .bounded;
            const end = args.len - @as(usize, @intFromBool(mode != .bounded));
            if (end != 3 and end != 4) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const parent = if (end == 4) try parseId(args[3]) else null;
            const store = try Store.open(args[1], false);
            defer store.close();
            try usage.run(store, io, allocator, root, parent, mode, writer);
        },
        .browse => {
            if (args.len != 3 or !std.fs.path.isAbsolute(args[2])) return error.InvalidArguments;
            try scan.browse(io, args[2], writer, .stream);
        },
        .@"lookup-folder" => {
            if (args.len != 3 or !std.fs.path.isAbsolute(args[2])) return error.InvalidArguments;
            const store = try Store.open(args[1], false);
            defer store.close();
            try lookupFolder(store, allocator, args[2], writer);
        },
        .@"folder-locations" => {
            if (args.len != 3) return error.InvalidArguments;
            const ids = std.json.parseFromSliceLeaky([]i64, allocator, args[2], .{}) catch return error.InvalidArguments;
            const store = try Store.open(args[1], false);
            defer store.close();
            try store.folderLocations(ids, writer);
        },
        .@"folder-sizes" => {
            if (args.len != 4) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const store = try Store.open(args[1], false);
            defer store.close();
            try store.exec("PRAGMA cache_size = -32768; PRAGMA mmap_size = 1073741824;");
            const ids = std.json.parseFromSliceLeaky([]i64, allocator, args[3], .{}) catch return error.InvalidArguments;
            try store.folderSizes(root, ids, writer);
        },
        .@"search-server" => {
            if (args.len != 2) return error.InvalidArguments;
            try serveSearch(io, args[1], writer);
        },
        .@"create-folder", .@"create-file" => {
            const record = args.len == 6 and std.mem.eql(u8, args[5], "--record-undo");
            if (args.len != 5 and !record) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const parent = if (std.mem.eql(u8, args[3], "0")) null else try parseId(args[3]);
            const store = try Store.open(args[1], true);
            defer store.close();
            var item: ?rename.ItemReceipt = null;
            try rename.createEntry(store, io, allocator, args[1], root, parent, args[4], if (command == .@"create-file") .file else .directory, if (record) &item else null);
            try std.json.Stringify.value(item, .{}, writer);
        },
        .@"rename-batch" => {
            const check = args.len == 5 and std.mem.eql(u8, args[4], "--check");
            const record = args.len == 5 and std.mem.eql(u8, args[4], "--record-undo");
            if (args.len != 4 and !check and !record) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const parent = if (std.mem.eql(u8, args[3], "0")) null else try parseId(args[3]);
            // Piping large selections avoids the Windows command line length limit.
            var input_buffer: [8192]u8 = undefined;
            var input = std.Io.File.stdin().readerStreaming(io, &input_buffer);
            const raw = try input.interface.allocRemaining(allocator, .limited(8 * 1024 * 1024));
            const changes = std.json.parseFromSliceLeaky([]rename.Change, allocator, raw, .{}) catch return error.InvalidArguments;
            const store = try Store.open(args[1], !check);
            defer store.close();
            var change: ?rename.FolderChange = null;
            const fingerprints = try rename.renameBatch(store, io, allocator, args[1], root, parent, changes, check, if (record) &change else null);
            if (record) {
                try std.json.Stringify.value(.{ .marks = fingerprints, .parent = change }, .{}, writer);
            } else {
                try std.json.Stringify.value(fingerprints, .{}, writer);
            }
        },
        .rename => {
            if (args.len != 5) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const entry = try parseId(args[3]);
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.run(store, io, allocator, args[1], root, entry, args[4]);
            try writer.writeAll("null");
        },
        .@"move-file" => {
            if (args.len != 5 and args.len != 6) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const entry = try parseId(args[3]);
            const destination = try parseId(args[4]);
            const parent = if (args.len == 6) try parseId(args[5]) else null;
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.moveFile(store, io, allocator, args[1], root, entry, destination, parent);
            try writer.writeAll("null");
        },
        .@"move-files", .@"copy-files" => {
            const record = command == .@"copy-files" and args.len >= 6 and std.mem.eql(u8, args[args.len - 1], "--record-undo");
            const end = args.len - @as(usize, @intFromBool(record));
            if (end != 5 and end != 6) return error.InvalidArguments;
            const mode: rename.BatchMode = if (command == .@"move-files")
                if (end == 5) .move else if (std.mem.eql(u8, args[5], "--record-undo")) .record_move else return error.InvalidArguments
            else if (end == 5)
                .copy
            else if (std.mem.eql(u8, args[5], "--report-conflicts"))
                .report_conflicts
            else if (std.mem.eql(u8, args[5], "--keep-both"))
                .keep_both
            else
                return error.InvalidArguments;
            const destination = try parseId(args[2]);
            const parent = if (std.mem.eql(u8, args[3], "0")) null else try parseId(args[3]);
            const files = std.json.parseFromSliceLeaky([]rename.MoveSource, allocator, args[4], .{}) catch return error.InvalidArguments;
            if (files.len == 0) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.transferBatch(store, io, args[1], files, destination, parent, mode, record, writer);
        },
        .@"import-files" => {
            if (builtin.os.tag != .windows) return error.UnsupportedPlatform;
            const record = args.len >= 5 and std.mem.eql(u8, args[args.len - 1], "--record-undo");
            const end = args.len - @as(usize, @intFromBool(record));
            if (end < 4 or end > 6) return error.InvalidArguments;
            const destination = try parseId(args[2]);
            const parent = if (std.mem.eql(u8, args[3], "0")) null else try parseId(args[3]);
            const mode: imports.Mode = if (end == 4) .copy else if (std.mem.eql(u8, args[4], "--check")) .check else if (std.mem.eql(u8, args[4], "--checked")) .checked else return error.InvalidArguments;
            if (record and mode == .check) return error.InvalidArguments;
            const keep_both = end == 6;
            if (keep_both and (mode != .checked or !std.mem.eql(u8, args[5], "--keep-both"))) return error.InvalidArguments;
            var input_buffer: [8192]u8 = undefined;
            var input = std.Io.File.stdin().readerStreaming(io, &input_buffer);
            const raw = try input.interface.allocRemaining(allocator, .limited(8 * 1024 * 1024));
            const sources = imports.parse(allocator, raw, mode) catch return error.InvalidArguments;
            const store = try Store.open(args[1], mode != .check);
            defer store.close();
            try imports.run(store, io, args[1], sources, .{ .rootId = destination, .folderId = parent }, mode, keep_both, record, writer);
        },
        .@"trash-entries" => {
            const record = args.len == 4 and std.mem.eql(u8, args[3], "--record-undo");
            if (args.len != 3 and !record) return error.InvalidArguments;
            const entries = std.json.parseFromSliceLeaky([]rename.MoveSource, allocator, args[2], .{}) catch return error.InvalidArguments;
            if (entries.len == 0) return error.InvalidArguments;
            for (entries) |entry| {
                if (entry.rootId <= 0 or entry.entryId <= 0 or entry.expectedParentId == null) return error.InvalidArguments;
            }
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.trashBatch(store, io, args[1], entries, record, writer);
        },
        .@"undo-items" => {
            if (args.len != 2) return error.InvalidArguments;
            var input_buffer: [8192]u8 = undefined;
            var input = std.Io.File.stdin().readerStreaming(io, &input_buffer);
            const raw = try input.interface.allocRemaining(allocator, .limited(8 * 1024 * 1024));
            const receipts = std.json.parseFromSliceLeaky([]rename.ItemReceipt, allocator, raw, .{}) catch return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.replayItems(store, io, args[1], receipts, writer);
        },
        .@"undo-moves" => {
            const record = args.len == 4 and std.mem.eql(u8, args[3], "--record-undo");
            if (args.len != 3 and !record) return error.InvalidArguments;
            const receipts = std.json.parseFromSliceLeaky([]rename.MoveReceipt, allocator, args[2], .{}) catch return error.InvalidArguments;
            if (receipts.len == 0) return error.InvalidArguments;
            const store = try Store.open(args[1], true);
            defer store.close();
            try rename.undoBatch(store, io, args[1], receipts, record, writer);
        },
        .@"resolve-entries", .@"lookup-entries" => {
            if (args.len < 4) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const store = try Store.open(args[1], false);
            defer store.close();
            try store.exec("BEGIN;");
            defer store.rollback();
            const indexed = (try store.findRoot(allocator, root)) orelse return error.LocationUnavailable;
            if (!indexed.online) return error.LocationUnavailable;
            const mounted = try scan.availablePath(allocator, indexed);
            if (command == .@"resolve-entries") {
                const thumbnails = args.len == 5 and std.mem.eql(u8, args[4], "--thumbnails");
                if (args.len != 4 and !thumbnails) return error.InvalidArguments;
                const ids = std.json.parseFromSliceLeaky([]i64, allocator, args[3], .{}) catch return error.InvalidArguments;
                if (ids.len == 0 or ids.len > 512) return error.InvalidArguments;
                try writer.writeByte('[');
                for (ids, 0..) |id, i| {
                    if (i > 0) try writer.writeByte(',');
                    try store.resolvePath(allocator, root, mounted, id, if (thumbnails) .thumbnail else .entry, writer);
                }
                try writer.writeByte(']');
            } else {
                if (!mounts.sameDrivePath(mounted, indexed.path)) return error.LocationUnavailable;
                var json: std.json.Stringify = .{ .writer = writer };
                try json.beginArray();
                for (args[3..]) |relative| {
                    if (std.fs.path.isAbsolute(relative)) return error.InvalidArguments;
                    const entry = try store.entryAtPath(root, relative) orelse return error.EntryNotFound;
                    const target = try store.renameTarget(allocator, root, entry);
                    try json.write(.{ .entry = entry, .parent = target.parent_id orelse 0 });
                }
                try json.endArray();
            }
        },
        .@"resolve-file", .@"resolve-entry" => {
            const media_only = command == .@"resolve-file" and args.len == 5 and std.mem.eql(u8, args[4], "--media-only");
            if (args.len != 4 and !media_only) return error.InvalidArguments;
            const root = try parseId(args[2]);
            const entry = try parseId(args[3]);
            const store = try Store.open(args[1], false);
            defer store.close();
            const indexed = (try store.findRoot(allocator, root)) orelse return writer.writeAll("null");
            const mode: Store.ResolveMode = if (command == .@"resolve-entry") .entry else if (media_only) .media else .file;
            if (mode == .entry and !indexed.online) return error.LocationUnavailable;
            try store.resolvePath(allocator, root, try scan.availablePath(allocator, indexed), entry, mode, writer);
        },
        .sync => {
            const refresh = builtin.os.tag == .macos and args.len == 3 and std.mem.eql(u8, args[2], "--refresh-access");
            const parent = if (builtin.os.tag == .macos and args.len == 4 and std.mem.eql(u8, args[2], "--benchmark-parent"))
                std.fmt.parseInt(i32, args[3], 10) catch return error.InvalidArguments
            else if (args.len == 2 or refresh) null else return error.InvalidArguments;
            try sync.run(io, args[1], parent, refresh);
        },
    }
}

// A pane can browse a live folder before the first index exists. Open
// SQLite only for indexed requests, then reuse the read-only connection.
const Reader = struct {
    database: [:0]const u8,
    store: ?Store = null,
    order: Store.PageOrder = .{},
    folders: @import("index/folder_cache.zig") = .{},

    fn index(self: *Reader) !Store {
        if (self.store) |store| return store;
        const store = try Store.open(self.database, false);
        errdefer store.close();
        try store.exec("PRAGMA cache_size = -32768; PRAGMA mmap_size = 1073741824;");
        self.store = store;
        return store;
    }
};

const Metadata = union(enum) {
    browse: []const u8,
    browsePacked: []const u8,
    roots: void,
    locations: []const i64,
    sizes: struct { root: i64, ids: []const i64 },

    fn execute(self: Metadata, io: std.Io, reader: *Reader, writer: *std.Io.Writer) !void {
        const ids = switch (self) {
            .browse, .browsePacked => |path| {
                if (!std.fs.path.isAbsolute(path) or std.mem.indexOfScalar(u8, path, 0) != null)
                    return error.InvalidArguments;
                if (self == .browsePacked) return scan.browse(io, path, writer, .packed_rows);
                return scan.browse(io, path, writer, .buffered);
            },
            .roots => return (try reader.index()).listRoots(writer),
            .locations => |items| items,
            .sizes => |request| request.ids,
        };
        if (ids.len > 1000) return error.InvalidArguments;
        for (ids) |id| if (id <= 0) return error.InvalidArguments;
        const store = try reader.index();
        if (self == .locations) return store.folderLocations(ids, writer);
        if (self.sizes.root <= 0) return error.InvalidArguments;
        try store.folderSizes(self.sizes.root, ids, writer);
    }
};

// A list uses root/parent. A search always supplies term (possibly empty)
// and can narrow the results to a location or one of its folders.
const SearchRequest = struct {
    term: ?[]const u8 = null,
    root: ?i64 = null,
    parent: ?i64 = null,
    scopeRoot: ?i64 = null,
    scopeParent: ?i64 = null,
    extension: ?[]const u8 = null,
    minSize: ?i64 = null,
    maxSize: ?i64 = null,
    modifiedFrom: ?i64 = null,
    modifiedBefore: ?i64 = null,
    page: ?Store.Page = null,
    count: bool = false,
    includeTotal: bool = false,
    fuzzy: bool = false,
    hideNoise: bool = false,
    recentIds: []const i64 = &.{},
    frequentIds: []const i64 = &.{},
    locate: ?Store.Locate = null,
    read: ?Metadata = null,

    fn execute(self: SearchRequest, store: Store, order: ?*Store.PageOrder, writer: *std.Io.Writer) !void {
        const page = self.page orelse return error.InvalidArguments;
        if (page.limit < 1 or page.limit > 1000 or page.offset < 0) return error.InvalidArguments;
        if (self.includeTotal and (self.root != null or self.count or self.locate != null))
            return error.InvalidArguments;
        if (self.count and (self.root != null or self.locate != null or page.offset != 0 or page.limit != (Store.Page{}).limit))
            return error.InvalidArguments;
        if (self.locate) |target| {
            // A position is absolute in the whole filtered directory.
            if (self.root == null or page.offset != 0 or page.limit != (Store.Page{}).limit)
                return error.InvalidArguments;
            switch (target) {
                .id => |id| if (id <= 0) return error.InvalidArguments,
                .name => |name| if (name.len == 0 or std.mem.indexOfScalar(u8, name, 0) != null)
                    return error.InvalidArguments,
                .prefix => |p| if (p.text.len == 0 or std.mem.indexOfScalar(u8, p.text, 0) != null or
                    (p.after != null and p.after.? <= 0)) return error.InvalidArguments,
                .end => {},
            }
        }
        for ([_]?i64{ self.root, self.parent, self.scopeRoot, self.scopeParent }) |id| {
            if (id != null and id.? <= 0) return error.InvalidArguments;
        }
        const minimum = self.minSize orelse 0;
        if (minimum < 0 or (self.maxSize != null and self.maxSize.? <= minimum)) return error.InvalidArguments;
        if (self.modifiedBefore) |before| {
            if (before <= (self.modifiedFrom orelse std.math.minInt(i64))) return error.InvalidArguments;
        }
        const extension = if (self.extension) |raw| ext: {
            const value = if (std.mem.startsWith(u8, raw, ".")) raw[1..] else raw;
            if (value.len == 0 or value[0] == '.' or std.mem.indexOfAny(u8, value, "/\\\x00") != null)
                return error.InvalidArguments;
            break :ext value;
        } else null;
        const filters: Store.Filters = .{
            .extension = extension,
            .min_size = self.minSize,
            .max_size = self.maxSize,
            .modified_from = self.modifiedFrom,
            .modified_before = self.modifiedBefore,
        };
        if (self.root) |root| {
            if (self.hideNoise or self.recentIds.len != 0 or self.frequentIds.len != 0 or self.fuzzy or self.term != null or self.scopeRoot != null or self.scopeParent != null)
                return error.InvalidArguments;
            return store.list(root, self.parent, filters, page, self.locate, order, writer);
        }
        if (self.parent != null or (self.scopeParent != null and self.scopeRoot == null)) return error.InvalidArguments;
        for ([_][]const i64{ self.recentIds, self.frequentIds }) |ids| {
            if (ids.len > 64) return error.InvalidArguments;
            for (ids) |id| if (id <= 0) return error.InvalidArguments;
        }
        try store.search(.{
            .term = self.term orelse return error.InvalidArguments,
            .fuzzy = self.fuzzy,
            .hide_noise = self.hideNoise,
            .recent = self.recentIds,
            .frequent = self.frequentIds,
            .root = self.scopeRoot,
            .parent = self.scopeParent,
            .filters = filters,
        }, page, if (self.count) .count else if (self.includeTotal) .page else .rows, order, writer);
    }
};

fn serveSearch(io: std.Io, database: [:0]const u8, writer: *std.Io.Writer) !void {
    const allocator = std.heap.smp_allocator;
    var reader = Reader{ .database = database };
    defer if (reader.store) |store| store.close();
    defer reader.order.deinit();
    defer reader.folders.clear();
    var input_buffer: [32768]u8 = undefined;
    var input = std.Io.File.stdin().readerStreaming(io, &input_buffer);
    var response = std.Io.Writer.Allocating.init(allocator);
    defer response.deinit();

    while (try input.interface.takeDelimiter('\n')) |line| {
        response.clearRetainingCapacity();
        searchRequest(io, &reader, allocator, line, &response, writer) catch |err| {
            response.clearRetainingCapacity();
            try std.json.Stringify.value(.{ .@"error" = @errorName(err) }, .{}, &response.writer);
        };
        try writer.writeAll(response.written());
        try writer.writeByte('\n');
        try writer.flush();
        // Keep small responses warm without retaining a large folder in an idle pane.
        if (response.writer.buffer.len > 1024 * 1024) {
            response.deinit();
            response = std.Io.Writer.Allocating.init(allocator);
        }
    }
}

fn searchRequest(io: std.Io, reader: *Reader, allocator: std.mem.Allocator, line: []const u8, response: *std.Io.Writer.Allocating, stream: *std.Io.Writer) !void {
    const writer = &response.writer;
    const request = try std.json.parseFromSlice(SearchRequest, allocator, line, .{});
    defer request.deinit();
    if (request.value.read) |read| {
        var other = request.value;
        other.read = null;
        if (!std.meta.eql(other, SearchRequest{})) return error.InvalidArguments;
        // Only this opt-in request streams rows. A final JSON line commits
        // the listing or discards it if enumeration failed partway through.
        return read.execute(io, reader, if (read == .browsePacked) stream else writer);
    }
    const store = try reader.index();
    const req = request.value;
    const opening = req.root != null and req.page != null and req.page.?.offset == 0 and
        (req.locate == null or req.locate.? == .end);
    // Check before reading. A commit between this check and the SQL read
    // invalidates the response on the next visit, never the other way round.
    if (opening) {
        if (reader.folders.lookup(try store.dataVersion(), line)) |bytes| return writer.writeAll(bytes);
    }
    try req.execute(store, &reader.order, writer);
    if (opening) reader.folders.remember(line, response.written());
}

fn parseOptions(args: []const [:0]const u8, listing: bool) !SearchRequest {
    var options: SearchRequest = .{ .page = .{} };
    const page = &options.page.?;
    if (listing) options.root = try parseId(args[0]) else options.term = args[0];
    var locate: ?Store.Locate = null;
    var after: ?i64 = null;
    var paged = false;
    var column: ?Store.Sort.Column = null;
    var direction: Store.Sort.Direction = .asc;
    var index: usize = 1;
    while (index < args.len) {
        const flag = args[index];
        index += 1;
        if (!listing and std.mem.eql(u8, flag, "--include-offline")) {
            page.include_offline = true;
            continue;
        }
        if (!listing and std.mem.eql(u8, flag, "--hide-noise")) {
            options.hideNoise = true;
            continue;
        }
        if (!listing and std.mem.eql(u8, flag, "--fuzzy")) {
            options.fuzzy = true;
            continue;
        }
        if (!listing and std.mem.eql(u8, flag, "--count")) {
            if (options.count) return error.InvalidArguments;
            options.count = true;
            continue;
        }
        if (listing and std.mem.eql(u8, flag, "--locate-end")) {
            if (locate != null) return error.InvalidArguments;
            locate = .end;
            continue;
        }
        if (index == args.len) return error.InvalidArguments;
        const value = args[index];
        index += 1;
        if (listing and std.mem.eql(u8, flag, "--locate") and locate == null) {
            locate = .{ .id = try parseId(value) };
        } else if (listing and std.mem.eql(u8, flag, "--locate-name") and locate == null and value.len != 0) {
            locate = .{ .name = value };
        } else if (listing and std.mem.eql(u8, flag, "--locate-prefix") and locate == null and value.len != 0) {
            locate = .{ .prefix = .{ .text = value } };
        } else if (listing and std.mem.eql(u8, flag, "--after") and after == null) {
            after = try parseId(value);
        } else if (std.mem.eql(u8, flag, "--category")) {
            page.category = std.meta.stringToEnum(Category, value) orelse return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--type") and value.len != 0) {
            page.file_type = value;
        } else if (std.mem.eql(u8, flag, "--extension") and options.extension == null) {
            options.extension = value;
        } else if (std.mem.eql(u8, flag, "--min-size") and options.minSize == null) {
            options.minSize = std.fmt.parseInt(i64, value, 10) catch return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--max-size") and options.maxSize == null) {
            options.maxSize = std.fmt.parseInt(i64, value, 10) catch return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--modified-from") and options.modifiedFrom == null) {
            options.modifiedFrom = std.fmt.parseInt(i64, value, 10) catch return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--modified-before") and options.modifiedBefore == null) {
            options.modifiedBefore = std.fmt.parseInt(i64, value, 10) catch return error.InvalidArguments;
        } else if (!listing and std.mem.eql(u8, flag, "--scope-root") and options.scopeRoot == null) {
            options.scopeRoot = try parseId(value);
        } else if (!listing and std.mem.eql(u8, flag, "--scope-parent") and options.scopeParent == null) {
            options.scopeParent = try parseId(value);
        } else if (std.mem.eql(u8, flag, "--limit")) {
            paged = true;
            page.limit = try parseId(value);
            if (page.limit > 1000) return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--offset")) {
            paged = true;
            page.offset = std.fmt.parseInt(i64, value, 10) catch return error.InvalidArguments;
            if (page.offset < 0) return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--sort")) {
            column = std.meta.stringToEnum(Store.Sort.Column, value) orelse return error.InvalidArguments;
        } else if (std.mem.eql(u8, flag, "--direction")) {
            direction = std.meta.stringToEnum(Store.Sort.Direction, value) orelse return error.InvalidArguments;
        } else if (listing and std.mem.eql(u8, flag, "--parent")) {
            options.parent = try parseId(value);
        } else return error.InvalidArguments;
    }
    if ((locate != null or options.count) and paged) return error.InvalidArguments;
    if (after) |id| {
        if (locate == null or locate.? != .prefix) return error.InvalidArguments;
        locate.?.prefix.after = id;
    }
    if (column) |selected| page.sort = .{ .column = selected, .direction = direction };
    options.locate = locate;
    return options;
}

fn lookupFolder(store: Store, allocator: std.mem.Allocator, address: []const u8, writer: *std.Io.Writer) !void {
    // The scanner stores real paths. Resolve macOS's system aliases even
    // when the final component is a stale or newly-created name.
    const path = if (builtin.os.tag == .macos and (mounts.containsPath("/var", address) or
        mounts.containsPath("/tmp", address) or mounts.containsPath("/etc", address)))
        try std.mem.concat(allocator, u8, &.{ "/private", address })
    else
        try mounts.longPath(allocator, address);
    // Keep roots and every component of the returned trail on one SQLite snapshot.
    try store.exec("BEGIN;");
    defer store.rollback();
    var best: ?Store.Root = null;
    var relative = path;
    const separators = if (builtin.os.tag == .windows) "\\/" else "/";
    roots: for (try store.loadRoots(allocator)) |root| {
        // A startup disk index excludes separately mounted drives. Do not
        // mistake an unselected local volume for a missing indexed folder.
        if (mounts.mountedInside(&.{}, root.path, path)) continue;
        var target = std.mem.tokenizeAny(u8, path, separators);
        var prefix = std.mem.tokenizeAny(u8, try mounts.longPath(allocator, root.path), separators);
        while (prefix.next()) |part| {
            if (!Store.sameName(part, target.next() orelse continue :roots)) continue :roots;
        }
        const rest = target.rest();
        if (best == null or rest.len < relative.len or
            (rest.len == relative.len and root.online and !best.?.online))
        {
            best = root;
            relative = rest;
        }
    }
    const root = best orelse return writer.writeAll("{\"error\":\"outside\"}");
    const offline = "{\"error\":\"offline\"}";
    if (!root.online) return writer.writeAll(offline);
    const mounted = scan.availablePath(allocator, root) catch return writer.writeAll(offline);
    if (!mounts.sameDrivePath(mounted, root.path)) return writer.writeAll(offline);
    const trail = try store.folderTrail(allocator, root.id, relative, separators) orelse
        return writer.writeAll("{\"error\":\"missing\"}");
    try std.json.Stringify.value(.{ .rootId = root.id, .path = root.path, .trail = trail }, .{}, writer);
}

fn parseId(text: []const u8) !i64 {
    const id = std.fmt.parseInt(i64, text, 10) catch return error.InvalidArguments;
    return if (id > 0) id else error.InvalidArguments;
}
