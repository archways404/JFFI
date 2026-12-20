#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <windows.h>
#include <winioctl.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <stddef.h>

// USN v2 identifies directories without a path walk. Its records omit sizes
// and alternate hard-link names, so collect the actual listings by file ID.
// No raw volume reads, journal changes or privilege adjustments.
enum { WORKERS = 3, QUEUE = 64, LOOKAHEAD = 16, MAX_BYTES = 128 * 1024 * 1024 };

typedef struct {
    uint64_t id, parent;
    int64_t modified;
    unsigned char *data;
    size_t used, capacity, ahead;
    enum { UNREAD, SCHEDULED, READING, READY, FALLBACK } state;
} Folder;

typedef struct {
    HANDLE volume;
    uint64_t root;
    Folder *folders;
    size_t count, capacity;
    volatile LONG64 allocated;
    unsigned char *buffer;
    SRWLOCK lock;
    CONDITION_VARIABLE wake;
    HANDLE workers[WORKERS];
    Folder *queue[QUEUE];
    unsigned threads, head, pending;
    bool stopping;
} Snapshot;

typedef struct {
    uint64_t id;
    int64_t size, modified;
    uint32_t attributes, units;
    WCHAR name[];
} Item;

static int compare_id(const void *a, const void *b) {
    uint64_t x = ((const Folder *)a)->id, y = ((const Folder *)b)->id;
    return (x > y) - (x < y);
}

static Folder *lookup(Snapshot *s, uint64_t id) {
    Folder key = {.id = id};
    return bsearch(&key, s->folders, s->count, sizeof(Folder), compare_id);
}

void jffi_mft_close(Snapshot *s) {
    if (!s) return;
    AcquireSRWLockExclusive(&s->lock);
    s->stopping = true;
    WakeAllConditionVariable(&s->wake);
    ReleaseSRWLockExclusive(&s->lock);
    for (unsigned i = 0; i < s->threads; ++i) {
        WaitForSingleObject(s->workers[i], INFINITE);
        CloseHandle(s->workers[i]);
    }
    if (s->volume != INVALID_HANDLE_VALUE) CloseHandle(s->volume);
    for (size_t i = 0; i < s->count; ++i) free(s->folders[i].data);
    free(s->buffer);
    free(s->folders);
    free(s);
}

static bool append_folder(Snapshot *s, uint64_t id, uint64_t parent) {
    if (s->count == s->capacity) {
        if (s->capacity >= 1048576) return false;
        size_t n = s->capacity ? 2 * s->capacity : 4096;
        Folder *p = realloc(s->folders, n * sizeof(Folder));
        if (!p) return false;
        s->folders = p;
        s->capacity = n;
    }
    s->folders[s->count++] = (Folder){.id = id, .parent = parent};
    return true;
}

static bool enumerate(Snapshot *s, unsigned char *buf) {
    MFT_ENUM_DATA request = {.HighUsn = INT64_MAX};
    if (!append_folder(s, s->root, s->root)) return false;
    for (;;) {
        DWORD bytes = 0;
        if (!DeviceIoControl(s->volume, FSCTL_ENUM_USN_DATA, &request, sizeof(request),
                             buf, 1024 * 1024, &bytes, NULL))
            return GetLastError() == ERROR_HANDLE_EOF && s->count > 1;
        if (bytes < 8) return false;
        uint64_t next;
        memcpy(&next, buf, 8);
        if (next <= request.StartFileReferenceNumber) return false;
        request.StartFileReferenceNumber = next;
        for (size_t off = 8; off < bytes;) {
            if (bytes - off < offsetof(USN_RECORD, FileName)) return false;
            USN_RECORD *r = (USN_RECORD *)(buf + off);
            if (r->MajorVersion != 2 || r->RecordLength > bytes - off ||
                r->RecordLength < offsetof(USN_RECORD, FileName) || r->RecordLength % 8 ||
                r->FileNameOffset != offsetof(USN_RECORD, FileName) ||
                r->FileNameLength > r->RecordLength - r->FileNameOffset || r->FileNameLength % 2)
                return false;
            off += r->RecordLength;
            if (!(r->FileAttributes & FILE_ATTRIBUTE_DIRECTORY) ||
                (r->FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) || r->FileReferenceNumber == s->root) continue;
            if (r->ParentFileReferenceNumber == s->root && r->FileNameLength == 24 &&
                !_wcsnicmp(r->FileName, L"$Recycle.Bin", 12)) continue;
            if (!append_folder(s, r->FileReferenceNumber, r->ParentFileReferenceNumber)) return false;
        }
    }
}

static size_t item_size(size_t units) {
    return (sizeof(Item) + units * sizeof(WCHAR) + 7) & ~(size_t)7;
}

static bool read_folder(Snapshot *s, Folder *f, HANDLE h, unsigned char *buf) {
    FILE_BASIC_INFO basic;
    if (!GetFileInformationByHandleEx(h, FileBasicInfo, &basic, sizeof(basic)) ||
        (basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT)) return false;
    f->modified = basic.LastWriteTime.QuadPart;
    for (;;) {
        if (!GetFileInformationByHandleEx(h, FileIdBothDirectoryInfo, buf, 65536))
            return GetLastError() == ERROR_NO_MORE_FILES;
        for (size_t off = 0;;) {
            const size_t header = offsetof(FILE_ID_BOTH_DIR_INFO, FileName);
            if (65536 - off < header) return false;
            FILE_ID_BOTH_DIR_INFO *r = (FILE_ID_BOTH_DIR_INFO *)(buf + off);
            size_t step = r->NextEntryOffset ? r->NextEntryOffset : 65536 - off;
            if (step > 65536 - off || step < header || step % 8 ||
                r->FileNameLength > step - header || !r->FileNameLength ||
                r->FileNameLength > 510 || r->FileNameLength % 2) return false;
            size_t units = r->FileNameLength / 2;
            if (!(r->FileName[0] == L'.' && (units == 1 || (units == 2 && r->FileName[1] == L'.')))) {
                size_t need = f->used + item_size(units);
                if (need > f->capacity) {
                    size_t n = need * 3 / 2;
                    LONG64 extra = (LONG64)(n - f->capacity);
                    unsigned char *p = InterlockedAdd64(&s->allocated, extra) <= MAX_BYTES
                        ? realloc(f->data, n) : NULL;
                    if (!p) {
                        InterlockedAdd64(&s->allocated, -extra);
                        return false;
                    }
                    f->data = p;
                    f->capacity = n;
                }
                Item *item = (Item *)(f->data + f->used);
                item->id = r->FileId.QuadPart;
                item->size = r->EndOfFile.QuadPart;
                item->modified = r->LastWriteTime.QuadPart;
                item->attributes = r->FileAttributes;
                item->units = (uint32_t)units;
                memcpy(item->name, r->FileName, r->FileNameLength);
                f->used = need;
            }
            if (!r->NextEntryOffset) break;
            off += step;
        }
    }
}

static void release_listing(Snapshot *s, Folder *f) {
    free(f->data);
    f->data = NULL;
    InterlockedAdd64(&s->allocated, -(LONG64)f->capacity);
    f->used = f->capacity = 0;
}

// Enter and return with the queue lock held. Only one reader owns a
// listing during I/O. Failed or partial listings use the normal path walk.
static void load(Snapshot *s, Folder *f, unsigned char *buf) {
    f->state = READING;
    ReleaseSRWLockExclusive(&s->lock);
    FILE_ID_DESCRIPTOR desc = {.dwSize = sizeof(desc), .Type = FileIdType};
    desc.FileId.QuadPart = f->id;
    HANDLE h = OpenFileById(s->volume, &desc, FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    bool ok = false;
    if (h != INVALID_HANDLE_VALUE) {
        ok = read_folder(s, f, h, buf);
        CloseHandle(h);
    }
    if (!ok) release_listing(s, f);
    AcquireSRWLockExclusive(&s->lock);
    f->state = ok ? READY : FALLBACK;
    WakeAllConditionVariable(&s->wake);
}

static DWORD WINAPI collect(void *arg) {
    Snapshot *s = arg;
    unsigned char *buf = malloc(65536);
    if (!buf) return 0;
    AcquireSRWLockExclusive(&s->lock);
    while (!s->stopping) {
        if (!s->pending) {
            SleepConditionVariableSRW(&s->wake, &s->lock, INFINITE, 0);
            continue;
        }
        Folder *f = s->queue[s->head];
        s->head = (s->head + 1) % QUEUE;
        --s->pending;
        if (f->state == SCHEDULED) load(s, f, buf);
    }
    ReleaseSRWLockExclusive(&s->lock);
    free(buf);
    return 0;
}

static Folder *child_of(Snapshot *s, Folder *parent, const Item *item) {
    if ((item->attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) !=
        FILE_ATTRIBUTE_DIRECTORY || item->id == s->root) return NULL;
    Folder *child = lookup(s, item->id);
    return child && child != parent && child->parent == parent->id ? child : NULL;
}

// Schedule only children reached through verified parent listings. This
// avoids a separate ancestor walk per MFT record and lets the writer start
// before the other subtrees have been read. The caller can claim any job
// that is still in the queue, so a deep subtree never waits behind siblings.
static bool ensure_listing(Snapshot *s, Folder *f, Folder *parent, size_t offset) {
    AcquireSRWLockExclusive(&s->lock);
    if (parent && s->threads && offset > parent->ahead) {
        size_t at = offset;
        unsigned added = 0;
        while (at < parent->used && s->pending < QUEUE && added < LOOKAHEAD) {
            const Item *item = (const Item *)(parent->data + at);
            at += item_size(item->units);
            Folder *next = child_of(s, parent, item);
            if (!next || next->state != UNREAD) continue;
            next->state = SCHEDULED;
            s->queue[(s->head + s->pending++) % QUEUE] = next;
            ++added;
        }
        parent->ahead = at;
        if (added) WakeAllConditionVariable(&s->wake);
    }
    if (f->state == UNREAD || f->state == SCHEDULED) load(s, f, s->buffer);
    while (f->state == READING) SleepConditionVariableSRW(&s->wake, &s->lock, INFINITE, 0);
    bool ok = f->state == READY;
    ReleaseSRWLockExclusive(&s->lock);
    return ok;
}

Snapshot *jffi_mft_open(HANDLE root, char drive) {
    WCHAR fs[32], path[] = L"\\\\.\\C:";
    path[4] = drive;
    BY_HANDLE_FILE_INFORMATION info;
    if (!GetVolumeInformationByHandleW(root, NULL, 0, NULL, NULL, NULL, fs, 32) ||
        _wcsicmp(fs, L"NTFS") || !GetFileInformationByHandle(root, &info)) return NULL;
    Snapshot *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    InitializeSRWLock(&s->lock);
    InitializeConditionVariable(&s->wake);
    s->root = ((uint64_t)info.nFileIndexHigh << 32) | info.nFileIndexLow;
    s->volume = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            NULL, OPEN_EXISTING, 0, NULL);
    if (s->volume == INVALID_HANDLE_VALUE) goto failed;
    unsigned char *buf = malloc(1024 * 1024);
    if (!buf) goto failed;
    bool ok = enumerate(s, buf);
    free(buf);
    if (!ok) goto failed;
    qsort(s->folders, s->count, sizeof(Folder), compare_id);
    for (size_t i = 1; i < s->count; ++i)
        if (s->folders[i-1].id == s->folders[i].id) goto failed;
    s->buffer = malloc(65536);
    if (!s->buffer || !ensure_listing(s, lookup(s, s->root), NULL, 0)) goto failed;
    for (; s->threads < WORKERS; ++s->threads) {
        s->workers[s->threads] = CreateThread(NULL, 0, collect, s, 0, NULL);
        if (!s->workers[s->threads]) break;
    }
    return s;
failed:
    jffi_mft_close(s);
    return NULL;
}

Folder *jffi_mft_root(Snapshot *s) { return lookup(s, s->root); }

const WCHAR *jffi_mft_next(Snapshot *s, Folder *f, size_t *offset, uint32_t *units,
                           uint32_t *attrs, int64_t *size, int64_t *modified, Folder **child) {
    if (*offset >= f->used) {
        // The last returned name has been consumed. Do not retain an
        // entire drive's listings or serve an empty snapshot on a revisit.
        AcquireSRWLockExclusive(&s->lock);
        f->state = FALLBACK;
        release_listing(s, f);
        ReleaseSRWLockExclusive(&s->lock);
        return NULL;
    }
    Item *item = (Item *)(f->data + *offset);
    *offset += item_size(item->units);
    *units = item->units;
    *attrs = item->attributes;
    *size = item->size;
    *modified = item->modified;
    *child = NULL;
    Folder *sub = child_of(s, f, item);
    if (sub && ensure_listing(s, sub, f, *offset)) {
        *modified = sub->modified;
        *child = sub;
    }
    return item->name;
}
