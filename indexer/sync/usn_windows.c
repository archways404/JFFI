// Optional read-only NTFS catch-up. Never create, resize or delete a
// journal, request elevation, or resolve records outside the selected drive.
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <winioctl.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

struct journal {
    HANDLE volume;
    DWORDLONG id;
    WCHAR drive;
    WCHAR path[32768];
};

static HANDLE open_journal(const char *path, uint8_t key[16], USN_JOURNAL_DATA *data) {
    if (strlen(path) != 3 || path[1] != ':' || path[2] != '\\' ||
        !((path[0] >= 'A' && path[0] <= 'Z') || (path[0] >= 'a' && path[0] <= 'z')))
        return INVALID_HANDLE_VALUE;
    WCHAR root[] = L"C:\\", volume[64], fs[32];
    root[0] = path[0];
    DWORD serial, bytes;
    // Require a true volume root. A mapped share, SUBST path or selected
    // subfolder must continue to use ordinary directory notifications.
    if (!GetVolumeNameForVolumeMountPointW(root, volume, 64) ||
        !GetVolumeInformationW(root, NULL, 0, &serial, NULL, NULL, fs, 32) ||
        _wcsicmp(fs, L"NTFS")) return INVALID_HANDLE_VALUE;
    size_t n = wcslen(volume);
    if (!n || volume[n-1] != L'\\') return INVALID_HANDLE_VALUE;
    volume[n-1] = 0;
    HANDLE h = CreateFileW(volume, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           NULL, OPEN_EXISTING, 0, NULL);
    if (h == INVALID_HANDLE_VALUE) return h;
    if (!DeviceIoControl(h, FSCTL_QUERY_USN_JOURNAL, NULL, 0, data, sizeof(*data), &bytes, NULL) ||
        bytes < sizeof(*data) || data->NextUsn <= 0) {
        CloseHandle(h);
        return INVALID_HANDLE_VALUE;
    }
    memcpy(key, "USN2", 4);
    memcpy(key + 4, &serial, 4);
    memcpy(key + 8, &data->UsnJournalID, 8);
    return h;
}

uint64_t jffi_watch_checkpoint(const char *path, uint8_t key[16]) {
    USN_JOURNAL_DATA data;
    HANDLE h = open_journal(path, key, &data);
    if (h == INVALID_HANDLE_VALUE) return 0;
    CloseHandle(h);
    return data.NextUsn;
}

struct journal *jffi_usn_open(const char *path, const uint8_t saved[16], int64_t since, int64_t *end) {
    USN_JOURNAL_DATA data;
    uint8_t key[16];
    HANDLE h = open_journal(path, key, &data);
    if (h == INVALID_HANDLE_VALUE) return NULL;
    if (memcmp(key, saved, 16) || since <= 0 || since < data.FirstUsn ||
        since < data.LowestValidUsn || since > data.NextUsn) {
        CloseHandle(h);
        return NULL;
    }
    struct journal *journal = malloc(sizeof(*journal));
    if (!journal) {
        CloseHandle(h);
        return NULL;
    }
    journal->volume = h;
    journal->id = data.UsnJournalID;
    journal->drive = path[0];
    *end = data.NextUsn;
    return journal;
}

void jffi_usn_close(struct journal *journal) {
    CloseHandle(journal->volume);
    free(journal);
}

uint32_t jffi_usn_read(struct journal *journal, int64_t since, void *buffer, uint32_t capacity) {
    READ_USN_JOURNAL_DATA request = {
        .StartUsn = since, .ReasonMask = MAXDWORD, .UsnJournalID = journal->id,
    };
    DWORD bytes;
    if (!DeviceIoControl(journal->volume, FSCTL_READ_USN_JOURNAL, &request, sizeof(request),
                         buffer, capacity, &bytes, NULL)) return 0;
    return bytes;
}

// Resolve the parent rather than the file. The file may already have been
// deleted or renamed. A vanished parent requires a conservative recovery.
int jffi_usn_parent(struct journal *journal, uint64_t id, char *out, int capacity) {
    FILE_ID_DESCRIPTOR desc = {.dwSize = sizeof(desc), .Type = FileIdType};
    desc.FileId.QuadPart = id;
    HANDLE dir = OpenFileById(journal->volume, &desc, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    if (dir == INVALID_HANDLE_VALUE) return -1;
    FILE_BASIC_INFO info;
    WCHAR *path = journal->path;
    DWORD n = 0;
    if (GetFileInformationByHandleEx(dir, FileBasicInfo, &info, sizeof(info)) &&
        (info.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) == FILE_ATTRIBUTE_DIRECTORY)
        n = GetFinalPathNameByHandleW(dir, path, 32768, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    CloseHandle(dir);
    if (n < 7 || n >= 32768 || wcsncmp(path, L"\\\\?\\", 4) ||
        (path[4] | 32) != (journal->drive | 32) || path[5] != ':' || path[6] != '\\') return -1;
    if (n == 7) return 0;
    int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, path + 7, (int)n - 7,
                                    out, capacity, NULL, NULL);
    return bytes > 0 ? bytes : -1;
}
