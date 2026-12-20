const std = @import("std");

pub const Category = enum { images, video, audio, documents, code, archives, other };

pub const Classification = struct {
    extension: ?[]const u8 = null,
    file_type: ?[]const u8 = null,
    category: Category = .other,
};

const Format = struct { category: Category, file_type: ?[]const u8 = null, extensions: []const []const u8 };

const formats: []const Format = &.{
    .{ .category = .images, .file_type = "jpeg", .extensions = &.{ "jpg", "jpeg", "jpe", "jfif" } },
    .{ .category = .images, .file_type = "tiff", .extensions = &.{ "tif", "tiff" } },
    .{ .category = .images, .file_type = "heif", .extensions = &.{ "heic", "heif", "heics", "heifs" } },
    .{ .category = .images, .file_type = "raw-image", .extensions = &.{ "raw", "arw", "cr2", "cr3", "dng", "nef", "orf", "raf", "rw2" } },
    .{ .category = .video, .file_type = "mpeg", .extensions = &.{ "mpeg", "mpg", "mpe", "m2ts" } },
    .{ .category = .video, .file_type = "quicktime", .extensions = &.{ "mov", "qt" } },
    .{ .category = .video, .file_type = "mp4", .extensions = &.{ "mp4", "m4v" } },
    .{ .category = .audio, .file_type = "ogg", .extensions = &.{ "ogg", "oga", "opus" } },
    .{ .category = .audio, .file_type = "aiff", .extensions = &.{ "aif", "aiff", "aifc" } },
    .{ .category = .documents, .file_type = "word", .extensions = &.{ "doc", "docx", "docm", "dot", "dotx" } },
    .{ .category = .documents, .file_type = "excel", .extensions = &.{ "xls", "xlsx", "xlsm", "xlsb" } },
    .{ .category = .documents, .file_type = "powerpoint", .extensions = &.{ "ppt", "pptx", "pptm", "pps", "ppsx" } },
    .{ .category = .documents, .file_type = "markdown", .extensions = &.{ "md", "markdown" } },
    .{ .category = .code, .file_type = "javascript", .extensions = &.{ "js", "mjs", "cjs", "jsx" } },
    .{ .category = .code, .file_type = "typescript", .extensions = &.{ "ts", "tsx", "mts", "cts" } },
    .{ .category = .code, .file_type = "cpp", .extensions = &.{ "cpp", "cc", "cxx", "hpp", "hh", "hxx" } },
    .{ .category = .code, .file_type = "python", .extensions = &.{ "py", "pyw", "pyi" } },
    .{ .category = .archives, .file_type = "tar.gz", .extensions = &.{ "tar.gz", "tgz" } },
    .{ .category = .archives, .file_type = "tar.bz2", .extensions = &.{ "tar.bz2", "tbz2" } },
    .{ .category = .archives, .file_type = "tar.xz", .extensions = &.{ "tar.xz", "txz" } },
    .{ .category = .images, .extensions = &.{ "png", "gif", "webp", "bmp", "avif", "svg", "ico", "jxl", "psd" } },
    .{ .category = .video, .extensions = &.{ "avi", "mkv", "webm", "wmv", "flv", "3gp", "vob" } },
    .{ .category = .audio, .extensions = &.{ "mp3", "wav", "flac", "aac", "m4a", "wma", "alac", "mid", "midi" } },
    .{ .category = .documents, .extensions = &.{ "pdf", "txt", "rtf", "csv", "tsv", "odt", "ods", "odp", "epub", "pages", "numbers", "key" } },
    .{ .category = .code, .extensions = &.{ "zig", "c", "h", "rs", "go", "java", "swift", "kt", "cs", "rb", "php", "html", "css", "json", "yaml", "yml", "toml", "xml", "sql", "sh", "ps1", "vue", "svelte" } },
    .{ .category = .archives, .extensions = &.{ "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "zst" } },
};

fn bucket(extension: []const u8) u8 {
    var hash: u8 = 0;
    for (extension) |c| hash = hash *% 31 +% std.ascii.toLower(c);
    return hash;
}

// Build once at compile time. The stored type always points at a literal,
// including when an extension is its own type in the directory reader.
const table: struct { slots: [256]Classification, longest: usize } = blk: {
    @setEvalBranchQuota(10_000);
    var slots: [256]Classification = @splat(.{});
    var longest: usize = 0;
    var count: usize = 0;
    for (formats) |format| {
        for (format.extensions) |ext| {
            count += 1;
            if (count == slots.len) @compileError("Extension lookup needs an empty slot");
            longest = @max(longest, ext.len);
            var i = bucket(ext);
            while (slots[i].extension) |key| : (i +%= 1) {
                if (std.ascii.eqlIgnoreCase(ext, key)) @compileError("Duplicate extension: " ++ ext);
            }
            slots[i] = .{ .extension = ext, .file_type = format.file_type orelse ext, .category = format.category };
        }
    }
    break :blk .{ .slots = slots, .longest = longest };
};

pub fn classify(name: []const u8) Classification {
    const dot = std.mem.lastIndexOfScalar(u8, name, '.') orelse return .{};
    if (dot == 0 or dot + 1 == name.len) return .{};
    var extension = name[dot + 1 ..];
    if (dot > 4 and std.ascii.eqlIgnoreCase(name[dot - 4 .. dot], ".tar")) extension = name[dot - 3 ..];
    if (extension.len <= table.longest) {
        var i = bucket(extension);
        while (table.slots[i].extension) |candidate| : (i +%= 1) {
            if (std.ascii.eqlIgnoreCase(extension, candidate))
                return .{ .extension = extension, .file_type = table.slots[i].file_type, .category = table.slots[i].category };
        }
    }
    return .{ .extension = extension };
}
