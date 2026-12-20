const std = @import("std");

pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{});
    const optimize = b.standardOptimizeOption(.{});
    const sqlite = b.path(b.option([]const u8, "sqlite-source", "Path to the SQLite amalgamation") orelse
        @panic("Run python3 jffi.py engine to prepare the SQLite source"));
    const sqlite_api = b.addTranslateC(.{
        .root_source_file = b.path("index/sqlite_bindings.h"),
        .target = target,
        .optimize = optimize,
    });
    sqlite_api.addIncludePath(sqlite);

    const root = b.createModule(.{
        .root_source_file = b.path("main.zig"),
        .target = target,
        .optimize = optimize,
        .link_libc = true,
    });
    root.addImport("sqlite", sqlite_api.createModule());
    root.addIncludePath(sqlite);
    root.addCSourceFile(.{ .file = b.path("index/sqlite_bindings.c") });
    root.addCSourceFile(.{ .file = b.path("sync/watch.c") });
    root.addCSourceFile(.{ .file = b.path("volumes/native.c") });
    if (target.result.os.tag == .macos) {
        root.addCSourceFile(.{ .file = b.path("index/directory_macos.c") });
        const sdk = b.option([]const u8, "macos-sdk", "Path to the macOS SDK") orelse @panic("Run python3 jffi.py engine to locate the macOS SDK");
        root.addCSourceFile(.{ .file = b.path("index/name_match.c"), .flags = &.{ "-isysroot", sdk } });
        root.addCSourceFile(.{ .file = b.path("index/trash_macos.m"), .flags = &.{ "-isysroot", sdk } });
        root.addSystemFrameworkPath(.{ .cwd_relative = b.pathJoin(&.{ sdk, "System/Library/Frameworks" }) });
        root.addSystemFrameworkPath(.{ .cwd_relative = b.pathJoin(&.{ sdk, "System/Library/Frameworks/CoreServices.framework/Frameworks" }) });
        root.addLibraryPath(.{ .cwd_relative = b.pathJoin(&.{ sdk, "usr/lib" }) });
        root.linkFramework("CoreServices", .{});
        root.linkFramework("CoreFoundation", .{});
        root.linkFramework("Foundation", .{});
    } else if (target.result.os.tag == .windows) {
        root.addCSourceFile(.{ .file = b.path("index/mft_windows.c") });
        root.addCSourceFile(.{ .file = b.path("sync/usn_windows.c") });
        root.addCSourceFile(.{ .file = b.path("index/trash_windows.c") });
        root.addCSourceFile(.{ .file = b.path("index/name_match.c") });
        root.linkSystemLibrary("normaliz", .{});
        root.linkSystemLibrary("ole32", .{});
        root.linkSystemLibrary("shell32", .{});
    }
    root.addCSourceFile(.{
        .file = sqlite.path(b, "sqlite3.c"),
        .flags = &.{
            "-O2",                            "-DSQLITE_OMIT_LOAD_EXTENSION", "-DSQLITE_DQS=0",
            "-DSQLITE_ENABLE_FTS5",           "-DSQLITE_ENABLE_CARRAY",       "-DSQLITE_DEFAULT_MEMSTATUS=0",
            // Inserting into several indexes can exceed SQLite's default
            // 64 KiB statement journal. Avoid spilling every subsequent
            // insert in the batch to disk. WAL and rollback stay enabled.
            "-DSQLITE_STMTJRNL_SPILL=131072",
        },
    });

    const executable = b.addExecutable(.{ .name = "jffi-engine", .root_module = root });
    b.getInstallStep().dependOn(&b.addInstallArtifact(executable, .{
        .dest_dir = .{ .override = .prefix },
    }).step);
}
