#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/attr.h>
#include <sys/mount.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

// Choose once per scan. Network providers and other filesystems keep the
// conservative single-reader policy, even for paths under a local mount.
bool jffi_local_apfs(int fd) {
    struct statfs volume;
    return fstatfs(fd, &volume) == 0 && (volume.f_flags & MNT_LOCAL) &&
           strcmp(volume.f_fstypename, "apfs") == 0;
}

// macOS offers no public Full Disk Access preflight. Use the actual indexer's
// credentials and only open directory handles. Never enumerate these folders,
// read file contents or inspect the system's privacy database for this check.
const char *jffi_check_disk_access(void) {
    const char *home = getenv("HOME");
    if (!home || home[0] != '/') return "unknown";
    const char *folders[] = {"Mail", "Messages"};
    bool complete = true;
    for (size_t i = 0; i < sizeof(folders) / sizeof(*folders); ++i) {
        char path[PATH_MAX];
        int length = snprintf(path, sizeof(path), "%s/Library/%s", home, folders[i]);
        if (length < 0 || (size_t)length >= sizeof(path)) return "unknown";
        int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW_ANY);
        if (fd < 0) {
            if (errno == EPERM || errno == EACCES) return "limited";
            complete = false;
        } else {
            close(fd);
        }
    }
    return complete ? "available" : "unknown";
}

bool jffi_matches_name(int fd, const char *name, size_t length) {
    char path[PATH_MAX];
    if (length >= sizeof(path)) return false;
    memcpy(path, name, length);
    path[length] = '\0';
    struct attrlist attrs = { .bitmapcount = ATTR_BIT_MAP_COUNT, .commonattr = ATTR_CMN_NAME };
    struct name_result { uint32_t size; attrreference_t ref; char data[PATH_MAX]; } result = {0};
    if (getattrlistat(fd, path, &attrs, &result, sizeof(result), FSOPT_NOFOLLOW)) return false;
    if (result.ref.attr_length != length + 1 || result.ref.attr_dataoffset < 0) return false;
    const size_t start = offsetof(struct name_result, ref) + (size_t)result.ref.attr_dataoffset;
    if (result.size > sizeof(result) || start + length + 1 > result.size) return false;
    return !memcmp((const char *)&result + start, path, length + 1);
}

struct jffi_directory_cursor {
    size_t offset;
    int remaining;
};

struct jffi_directory_entry {
    const char *name;
    size_t name_length;
    int64_t size;
    int64_t modified_seconds;
    int64_t modified_nanoseconds;
    uint32_t type;
    bool complete;
    bool has_size;
};

int jffi_directory_next(int fd, void *buffer, size_t buffer_length,
                        struct jffi_directory_cursor *cursor,
                        struct jffi_directory_entry *entry) {
    if (!cursor->remaining) {
        struct attrlist attrs = {
            .bitmapcount = ATTR_BIT_MAP_COUNT,
            .commonattr = ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_ERROR | ATTR_CMN_NAME |
                          ATTR_CMN_OBJTYPE | ATTR_CMN_MODTIME,
            .fileattr = ATTR_FILE_DATALENGTH,
        };
        int count;
        do {
            count = getattrlistbulk(fd, &attrs, buffer, buffer_length, FSOPT_NOFOLLOW);
        } while (count < 0 && errno == EINTR);
        if (count < 0) return errno == EACCES || errno == EPERM ? -2 : -1;
        if (count == 0) return 0;
        cursor->offset = 0;
        cursor->remaining = count;
    }

    const char *record = (const char *)buffer + cursor->offset;
    size_t available = buffer_length - cursor->offset;
    uint32_t length;
    if (available < sizeof(length)) return -1;
    memcpy(&length, record, sizeof(length));
    if (length < sizeof(length) || length > available) return -1;

    const char *field = record + sizeof(length);
    const char *end = record + length;
    // Darwin packs attributes at four-byte alignment, including timespec and off_t.
#define READ_ATTRIBUTE(value) do { \
    if ((size_t)(end - field) < sizeof(value)) return -1; \
    memcpy(&(value), field, sizeof(value)); \
    field += sizeof(value); \
} while (0)
    attribute_set_t returned;
    READ_ATTRIBUTE(returned);
    uint32_t entry_error = 0;
    if (returned.commonattr & ATTR_CMN_ERROR) READ_ATTRIBUTE(entry_error);
    if (!(returned.commonattr & ATTR_CMN_NAME)) return -1;
    const char *reference_start = field;
    attrreference_t name;
    READ_ATTRIBUTE(name);
    if (name.attr_dataoffset < 0 || name.attr_dataoffset > end - reference_start) return -1;
    const char *name_start = reference_start + name.attr_dataoffset;
    if (name.attr_length < 2 || name.attr_length > (size_t)(end - name_start) ||
        name_start[name.attr_length - 1] != '\0') return -1;

    fsobj_type_t type = 0;
    if (returned.commonattr & ATTR_CMN_OBJTYPE) READ_ATTRIBUTE(type);
    struct timespec modified = {0};
    if (returned.commonattr & ATTR_CMN_MODTIME) READ_ATTRIBUTE(modified);
    off_t size = 0;
    if (returned.fileattr & ATTR_FILE_DATALENGTH) READ_ATTRIBUTE(size);
#undef READ_ATTRIBUTE

    *entry = (struct jffi_directory_entry){
        .name = name_start,
        .name_length = name.attr_length - 1,
        .size = size,
        .modified_seconds = modified.tv_sec,
        .modified_nanoseconds = modified.tv_nsec,
        .type = type,
        .complete = !entry_error && (returned.commonattr & ATTR_CMN_MODTIME),
        .has_size = (returned.fileattr & ATTR_FILE_DATALENGTH) != 0,
    };
    cursor->offset += length;
    --cursor->remaining;
    return 1;
}
