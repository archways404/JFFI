#include <stdbool.h>
#include <stddef.h>

typedef void (*jffi_mount_callback)(void *, const char *, bool, bool, const char *);

#ifdef __APPLE__
#include <sys/mount.h>
#include <sys/attr.h>
#include <string.h>
#include <unistd.h>
#include <uuid/uuid.h>

bool jffi_startup_name(char *name, size_t capacity) {
    struct attrlist attrs = { .bitmapcount = ATTR_BIT_MAP_COUNT, .volattr = ATTR_VOL_INFO | ATTR_VOL_NAME };
    struct { uint32_t length; attrreference_t ref; char data[1024]; } result = {0};
    if (getattrlist("/", &attrs, &result, sizeof(result), 0)) return false;
    const size_t size = result.ref.attr_length;
    if (size < 2 || size > capacity || result.ref.attr_dataoffset < 0 ||
        (size_t)result.ref.attr_dataoffset > sizeof(result) - offsetof(typeof(result), ref) - size) return false;
    memcpy(name, (char *)&result.ref + result.ref.attr_dataoffset, size);
    return name[size - 1] == '\0';
}

static bool volume_id(const char *path, char *identifier) {
    struct attrlist attrs = { .bitmapcount = ATTR_BIT_MAP_COUNT, .volattr = ATTR_VOL_INFO | ATTR_VOL_UUID };
    struct { uint32_t length; uuid_t uuid; } result = {0};
    if (getattrlist(path, &attrs, &result, sizeof(result), 0) || result.length != sizeof(result) || uuid_is_null(result.uuid)) return false;
    uuid_unparse_lower(result.uuid, identifier);
    return true;
}

bool jffi_mounts(jffi_mount_callback callback, void *context) {
    struct statfs *mounts = NULL;
    int count = getmntinfo(&mounts, MNT_NOWAIT);
    if (count <= 0) return false;
    for (int i = 0; i < count; ++i) {
        const char *path = mounts[i].f_mntonname;
        const bool startup = strcmp(path, "/") == 0;
        const bool visible = (mounts[i].f_flags & MNT_LOCAL) &&
            !(mounts[i].f_flags & MNT_DONTBROWSE) && strncmp(path, "/Volumes/", 9) == 0;
        char identifier[37];
        callback(context, path, startup || visible, startup, visible && volume_id(path, identifier) ? identifier : NULL);
    }
    return true;
}
#elif defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

bool jffi_mounts(jffi_mount_callback callback, void *context) {
    DWORD drives = GetLogicalDrives();
    if (!drives) return false;
    WCHAR system_directory[MAX_PATH];
    UINT length = GetSystemWindowsDirectoryW(system_directory, MAX_PATH);
    if (length < 2 || length >= MAX_PATH || system_directory[1] != L':') return false;
    for (unsigned int i = 0; i < 26; ++i) {
        if (!(drives & (1u << i))) continue;
        WCHAR wide[] = {(WCHAR)(L'A' + i), L':', L'\\', L'\0'};
        UINT type = GetDriveTypeW(wide);
        if (type != DRIVE_FIXED && type != DRIVE_REMOVABLE) continue;
        DWORD attributes = GetFileAttributesW(wide);
        if (attributes == INVALID_FILE_ATTRIBUTES || !(attributes & FILE_ATTRIBUTE_DIRECTORY)) continue;
        char path[] = {(char)('A' + i), ':', '\\', '\0'};
        bool startup = system_directory[0] == wide[0] || system_directory[0] == L'a' + i;
        WCHAR guid[50];
        char identifier[50];
        const char *identity = NULL;
        if (!startup && GetVolumeNameForVolumeMountPointW(wide, guid, 50)) {
            for (size_t j = 0; j < 50; ++j) {
                WCHAR c = guid[j];
                identifier[j] = (char)(c >= L'A' && c <= L'Z' ? c + (L'a' - L'A') : c);
                if (!c) { identity = identifier; break; }
            }
        }
        callback(context, path, true, startup, identity);
    }
    return true;
}
#endif
