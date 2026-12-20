#include <stdbool.h>
#include <stdint.h>

enum change_mode {
    CHANGE_ENTRY, CHANGE_NAMESPACE, CHANGE_DIRECTORY_NAMESPACE, CHANGE_SUBTREE,
    CHANGE_RESET, CHANGE_LISTING, CHANGE_DELIVERY_GAP, CHANGE_JOURNAL_GAP, CHANGE_ROOT_CHANGED,
    CHANGE_FILE_NAMESPACE, CHANGE_HARDLINK, CHANGE_CREATED
};
typedef void (*jffi_change)(void *context, const char *path, enum change_mode mode, uint64_t event_id);

#ifdef __APPLE__
#include <FSEvents/FSEvents.h>
#include <dispatch/dispatch.h>
#include <fcntl.h>
#include <sys/event.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <stdatomic.h>

// The sync service has one reader for all roots. Keep one wake pending
// across bursts while a scan or a SQLite commit is in progress.
static dispatch_semaphore_t changes;
static atomic_bool signalled;

static void create_semaphore(void *unused) {
    (void)unused;
    changes = dispatch_semaphore_create(0);
}

static dispatch_semaphore_t change_signal(void) {
    static dispatch_once_t once;
    dispatch_once_f(&once, NULL, create_semaphore);
    return changes;
}

void jffi_watch_wait(uint32_t timeout_ms) {
    dispatch_semaphore_wait(change_signal(),
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)timeout_ms * NSEC_PER_MSEC));
    // The caller drains every queue after this point. A concurrent arrival
    // will either be in that batch or leave a signal for the next wait.
    atomic_store(&signalled, false);
}

struct queued_event {
    struct queued_event *next;
    enum change_mode mode;
    uint64_t id;
    char path[];
};

// FSEvents can omit the last unlink after a hard link has been renamed.
// Listen for directory writes in just the recently affected parents. Bound
// open descriptors independently of the number of hard links on the drive.
enum { LINK_PARENTS = 32 };
struct link_parent {
    char *path;
    int fd;
};

struct watch {
    int link_queue;
    struct link_parent parents[LINK_PARENTS];
    size_t next_parent;
    FSEventStreamRef stream;
    dispatch_queue_t queue;
    jffi_change change;
    void *context;
    struct queued_event *head;
    struct queued_event *tail;
    size_t queued;
    bool overflow;
};

static void forget_parent(struct link_parent *parent) {
    if (!parent->path) return;
    close(parent->fd);
    free(parent->path);
    parent->path = NULL;
}

void jffi_watch_link_parent(void *handle, const char *path) {
    struct watch *watch = handle;
    if (watch->link_queue < 0 && (watch->link_queue = kqueue()) < 0) return;
    for (size_t i = 0; i < LINK_PARENTS; ++i) {
        if (watch->parents[i].path && !strcmp(watch->parents[i].path, path)) return;
    }
    int fd = open(path, O_EVTONLY | O_CLOEXEC | O_DIRECTORY | O_NOFOLLOW_ANY);
    if (fd < 0) return;
    struct link_parent *parent = &watch->parents[watch->next_parent];
    struct kevent event;
    EV_SET(&event, fd, EVFILT_VNODE, EV_ADD | EV_CLEAR,
           NOTE_WRITE | NOTE_DELETE | NOTE_RENAME | NOTE_REVOKE, 0, parent);
    char *copy = strdup(path);
    if (!copy || kevent(watch->link_queue, &event, 1, NULL, 0, NULL) < 0) {
        free(copy);
        close(fd);
        return;
    }
    forget_parent(parent);
    *parent = (struct link_parent){ .fd = fd, .path = copy };
    watch->next_parent = (watch->next_parent + 1) % LINK_PARENTS;
}

static void poll_parents(struct watch *watch) {
    if (watch->link_queue < 0) return;
    struct kevent events[LINK_PARENTS];
    const struct timespec now = {0};
    int count = kevent(watch->link_queue, NULL, 0, events, LINK_PARENTS, &now);
    for (int i = 0; i < count; ++i) {
        struct link_parent *parent = events[i].udata;
        if (!parent->path || events[i].ident != (uintptr_t)parent->fd) continue;
        if (events[i].fflags & (NOTE_DELETE | NOTE_RENAME | NOTE_REVOKE)) {
            forget_parent(parent);
        } else {
            watch->change(watch->context, parent->path, CHANGE_LISTING, 0);
        }
    }
}

static void enqueue(struct watch *watch, const char *path, enum change_mode mode, uint64_t id) {
    if (watch->overflow) return;
    if (watch->queued >= 262144) {
        watch->overflow = true;
        return;
    }
    const size_t size = path ? strlen(path) + 1 : 1;
    struct queued_event *event = malloc(sizeof(*event) + size);
    if (!event) {
        watch->overflow = true;
        return;
    }
    event->next = NULL;
    event->mode = mode;
    event->id = id;
    if (path) memcpy(event->path, path, size);
    else event->path[0] = '\0';
    if (watch->tail) watch->tail->next = event;
    else watch->head = event;
    watch->tail = event;
    ++watch->queued;
}

static void events(ConstFSEventStreamRef stream, void *information, size_t count,
                   void *event_paths, const FSEventStreamEventFlags *flags,
                   const FSEventStreamEventId *ids) {
    struct watch *watch = information;
    const char *const *paths = event_paths;
    (void)stream;
    for (size_t i = 0; i < count; ++i) {
        if (flags[i] & kFSEventStreamEventFlagHistoryDone) continue;
        if (flags[i] & (kFSEventStreamEventFlagKernelDropped | kFSEventStreamEventFlagEventIdsWrapped)) {
            enqueue(watch, NULL, CHANGE_JOURNAL_GAP, 0);
            continue;
        }
        if (flags[i] & kFSEventStreamEventFlagUserDropped) {
            enqueue(watch, NULL, CHANGE_DELIVERY_GAP, 0);
            continue;
        }
        if (flags[i] & kFSEventStreamEventFlagRootChanged) {
            enqueue(watch, NULL, CHANGE_ROOT_CHANGED, 0);
            continue;
        }
        // Drive discovery handles mounts and unmounts separately.
        if (flags[i] & (kFSEventStreamEventFlagMount | kFSEventStreamEventFlagUnmount)) continue;
        enum change_mode mode = CHANGE_ENTRY;
        if (flags[i] & kFSEventStreamEventFlagMustScanSubDirs) {
            mode = CHANGE_SUBTREE;
        } else if (flags[i] & (kFSEventStreamEventFlagItemIsHardlink |
                               kFSEventStreamEventFlagItemIsLastHardlink)) {
            mode = CHANGE_HARDLINK;
        } else if (flags[i] & (kFSEventStreamEventFlagItemCreated |
                               kFSEventStreamEventFlagItemRemoved |
                               kFSEventStreamEventFlagItemRenamed)) {
            if (flags[i] & kFSEventStreamEventFlagItemIsDir) mode = CHANGE_DIRECTORY_NAMESPACE;
            else if (flags[i] & kFSEventStreamEventFlagItemIsFile) mode = CHANGE_FILE_NAMESPACE;
            else mode = CHANGE_NAMESPACE;
        } else if (flags[i] == 0) {
            mode = CHANGE_LISTING;
        }
        enqueue(watch, paths[i], mode, ids[i]);
    }
    if ((watch->head || watch->overflow) && !atomic_exchange(&signalled, true))
        dispatch_semaphore_signal(change_signal());
}

uint64_t jffi_watch_checkpoint(const char *path, uint8_t journal[16]) {
    struct stat target, startup, data;
    if (stat(path, &target) != 0 || stat("/", &startup) != 0) return 0;
    const bool has_data = stat("/System/Volumes/Data", &data) == 0;
    // The host stream sees both volumes of the APFS startup group. Keep
    // replay on this host's startup group, where event IDs share a journal.
    if (target.st_dev != startup.st_dev && (!has_data || target.st_dev != data.st_dev)) return 0;
    CFUUIDRef uuid = FSEventsCopyUUIDForDevice(has_data ? data.st_dev : startup.st_dev);
    if (!uuid) return 0;
    CFUUIDBytes bytes = CFUUIDGetUUIDBytes(uuid);
    CFRelease(uuid);
    memcpy(journal, &bytes, 16);
    return FSEventsGetCurrentEventId();
}

void *jffi_watch_create(const char *path, const uint16_t *wide, uint64_t since, jffi_change change, void *context) {
    (void)wide;
    struct watch *watch = calloc(1, sizeof(*watch));
    if (!watch) return NULL;
    watch->link_queue = -1;
    watch->change = change;
    watch->context = context;
    CFStringRef root = CFStringCreateWithFileSystemRepresentation(NULL, path);
    if (!root) {
        free(watch);
        return NULL;
    }
    CFArrayRef roots = CFArrayCreate(NULL, (const void **)&root, 1, &kCFTypeArrayCallBacks);
    CFRelease(root);
    if (!roots) {
        free(watch);
        return NULL;
    }
    FSEventStreamContext stream_context = {.info = watch};
    watch->stream = FSEventStreamCreate(NULL, events, &stream_context, roots,
        since == 0 ? kFSEventStreamEventIdSinceNow : since, 0.06,
        kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagWatchRoot | kFSEventStreamCreateFlagNoDefer);
    CFRelease(roots);
    if (!watch->stream) {
        free(watch);
        return NULL;
    }
    watch->queue = dispatch_queue_create("jffi.filesystem-events", DISPATCH_QUEUE_SERIAL);
    FSEventStreamSetDispatchQueue(watch->stream, watch->queue);
    if (!FSEventStreamStart(watch->stream)) {
        FSEventStreamInvalidate(watch->stream);
        FSEventStreamRelease(watch->stream);
        dispatch_release(watch->queue);
        free(watch);
        return NULL;
    }
    return watch;
}

struct event_batch {
    struct watch *watch;
    struct queued_event *head;
    bool overflow;
};

static void take_events(void *context) {
    struct event_batch *batch = context;
    struct watch *watch = batch->watch;
    batch->head = watch->head;
    batch->overflow = watch->overflow;
    watch->head = watch->tail = NULL;
    watch->queued = 0;
    watch->overflow = false;
}

static bool drain_events(struct watch *watch, bool deliver) {
    struct event_batch batch = {.watch = watch};
    dispatch_sync_f(watch->queue, &batch, take_events);
    bool ready = batch.head || batch.overflow;
    while (batch.head) {
        struct queued_event *event = batch.head;
        batch.head = event->next;
        if (deliver) watch->change(watch->context, event->path[0] ? event->path : NULL, event->mode, event->id);
        free(event);
    }
    if (deliver && batch.overflow) watch->change(watch->context, NULL, CHANGE_DELIVERY_GAP, 0);
    return ready;
}

void jffi_watch_destroy(void *handle) {
    struct watch *watch = handle;
    FSEventStreamStop(watch->stream);
    FSEventStreamInvalidate(watch->stream);
    FSEventStreamRelease(watch->stream);
    drain_events(watch, false);
    for (size_t i = 0; i < LINK_PARENTS; ++i) forget_parent(&watch->parents[i]);
    if (watch->link_queue >= 0) close(watch->link_queue);
    dispatch_release(watch->queue);
    free(watch);
}

int jffi_watch_poll(void *handle) {
    poll_parents(handle);
    return drain_events(handle, true);
}
#elif defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

// The sync thread owns the set of roots. All completions signal the same
// auto-reset event, so one wait covers even profiles with more than 64 roots.
static HANDLE ready;
static size_t active;

struct batch {
    struct batch *next;
    DWORD size;
    DWORD data[];
};

struct watch {
    HANDLE directory;
    OVERLAPPED request;
    PTP_IO io;
    SRWLOCK lock;
    struct batch *head, *tail;
    size_t queued;
    bool stopped, failed, overflow;
    DWORD buffer[16384];
    jffi_change change;
    void *context;
};

static bool arm(struct watch *watch) {
    memset(&watch->request, 0, sizeof(watch->request));
    StartThreadpoolIo(watch->io);
    if (ReadDirectoryChangesW(watch->directory, watch->buffer, sizeof(watch->buffer), TRUE,
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME |
        FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE,
        NULL, &watch->request, NULL) || GetLastError() == ERROR_IO_PENDING) return true;
    CancelThreadpoolIo(watch->io);
    return false;
}

// Called with the watch locked. Bound the backlog while the writer is busy.
// A missed notification invalidates the batch and requires a recovery scan.
static bool enqueue(struct watch *watch, size_t bytes) {
    if (!bytes || bytes > sizeof(watch->buffer)) return false;
    const size_t size = sizeof(struct batch) + bytes;
    if (watch->queued + size > 16 * 1024 * 1024) return false;
    struct batch *batch = malloc(size);
    if (!batch) return false;
    batch->next = NULL;
    batch->size = (DWORD)bytes;
    memcpy(batch->data, watch->buffer, bytes);
    if (watch->tail) watch->tail->next = batch;
    else watch->head = batch;
    watch->tail = batch;
    watch->queued += size;
    return true;
}

// SQLite or recovery may still be busy with the last batch. Copy complete
// reads here and re-arm immediately. Only the sync thread calls into Zig.
static void CALLBACK completed(PTP_CALLBACK_INSTANCE instance, void *context, void *overlapped,
                               ULONG result, ULONG_PTR bytes, PTP_IO io) {
    (void)instance;
    (void)overlapped;
    (void)io;
    struct watch *watch = context;
    AcquireSRWLockExclusive(&watch->lock);
    if (!watch->stopped) {
        const bool notify = !watch->head && !watch->overflow;
        if (result != ERROR_SUCCESS && result != ERROR_NOTIFY_ENUM_DIR) {
            watch->failed = true;
        } else {
            if (!watch->overflow && (result == ERROR_NOTIFY_ENUM_DIR || !enqueue(watch, bytes)))
                watch->overflow = true;
            if (!arm(watch)) watch->failed = true;
        }
        if (notify) SetEvent(ready);
    }
    ReleaseSRWLockExclusive(&watch->lock);
}

void *jffi_watch_create(const char *path, const uint16_t *wide, uint64_t since, jffi_change change, void *context) {
    (void)path;
    (void)since;
    struct watch *watch = calloc(1, sizeof(*watch));
    if (!watch) return NULL;
    watch->change = change;
    watch->context = context;
    InitializeSRWLock(&watch->lock);
    watch->directory = CreateFileW((LPCWSTR)wide, FILE_LIST_DIRECTORY,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED, NULL);
    if (watch->directory == INVALID_HANDLE_VALUE) {
        free(watch);
        return NULL;
    }
    if (!active) ready = CreateEventW(NULL, FALSE, FALSE, NULL);
    watch->io = CreateThreadpoolIo(watch->directory, completed, watch, NULL);
    AcquireSRWLockExclusive(&watch->lock);
    const bool started = ready && watch->io && arm(watch);
    ReleaseSRWLockExclusive(&watch->lock);
    if (!started) {
        if (watch->io) CloseThreadpoolIo(watch->io);
        if (!active && ready) CloseHandle(ready);
        CloseHandle(watch->directory);
        free(watch);
        return NULL;
    }
    active++;
    return watch;
}

static void release_batches(struct batch *batch) {
    while (batch) {
        struct batch *next = batch->next;
        free(batch);
        batch = next;
    }
}

void jffi_watch_destroy(void *handle) {
    struct watch *watch = handle;
    // Serialize cancellation with re-arming, then join callbacks outside
    // the lock. The completion buffer must outlive the last overlapped read.
    AcquireSRWLockExclusive(&watch->lock);
    watch->stopped = true;
    CancelIoEx(watch->directory, &watch->request);
    ReleaseSRWLockExclusive(&watch->lock);
    WaitForThreadpoolIoCallbacks(watch->io, FALSE);
    CloseThreadpoolIo(watch->io);
    CloseHandle(watch->directory);
    active--;
    if (!active) CloseHandle(ready);
    release_batches(watch->head);
    free(watch);
}

void jffi_watch_wait(uint32_t timeout_ms) {
    if (!active || WaitForSingleObject(ready, timeout_ms) == WAIT_FAILED) Sleep(timeout_ms);
}

// Keep the first batch after a lull below the scheduler tick without
// changing timer resolution while the worker is idle or under load.
bool jffi_watch_short_wait(uint32_t timeout_ms) {
    HANDLE timer = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                        TIMER_MODIFY_STATE | SYNCHRONIZE);
    if (!timer) return false;
    LARGE_INTEGER due;
    due.QuadPart = -(LONGLONG)timeout_ms * 10000;
    const bool elapsed = SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) &&
                         WaitForSingleObject(timer, INFINITE) == WAIT_OBJECT_0;
    CloseHandle(timer);
    return elapsed;
}

static void deliver(struct watch *watch, const struct batch *batch) {
    const size_t bytes = batch->size;
    size_t offset = 0;
    while (offset < bytes) {
        const FILE_NOTIFY_INFORMATION *entry = (const void *)((const char *)batch->data + offset);
        const size_t header = offsetof(FILE_NOTIFY_INFORMATION, FileName);
        if (bytes - offset < header || entry->FileNameLength > bytes - offset - header ||
            entry->FileNameLength % sizeof(WCHAR) != 0) {
            watch->change(watch->context, NULL, CHANGE_RESET, 0);
            break;
        }
        const int length = (int)(entry->FileNameLength / sizeof(WCHAR));
        const int needed = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, entry->FileName, length,
                                              NULL, 0, NULL, NULL);
        char *name = needed ? malloc((size_t)needed + 1) : NULL;
        if (name && WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, entry->FileName, length,
                                       name, needed, NULL, NULL) == needed) {
            name[needed] = '\0';
            // Both sides of a rename carry a relative name. Reconcile each
            // against its current directory entry, even for moved folders.
            enum change_mode mode = CHANGE_FILE_NAMESPACE;
            if (entry->Action == FILE_ACTION_MODIFIED) mode = CHANGE_ENTRY;
            else if (entry->Action == FILE_ACTION_ADDED || entry->Action == FILE_ACTION_RENAMED_NEW_NAME)
                mode = CHANGE_CREATED;
            watch->change(watch->context, name, mode, 0);
        } else {
            watch->change(watch->context, NULL, CHANGE_RESET, 0);
        }
        free(name);
        if (entry->NextEntryOffset == 0) break;
        if (entry->NextEntryOffset < header + entry->FileNameLength ||
            entry->NextEntryOffset > bytes - offset || entry->NextEntryOffset % sizeof(DWORD) != 0) {
            watch->change(watch->context, NULL, CHANGE_RESET, 0);
            break;
        }
        offset += entry->NextEntryOffset;
    }
}

int jffi_watch_poll(void *handle) {
    struct watch *watch = handle;
    AcquireSRWLockExclusive(&watch->lock);
    struct batch *batch = watch->head;
    const bool failed = watch->failed, overflow = watch->overflow;
    watch->head = watch->tail = NULL;
    watch->queued = 0;
    watch->overflow = false;
    ReleaseSRWLockExclusive(&watch->lock);
    if (failed || overflow) {
        release_batches(batch);
        if (failed) return -1;
        watch->change(watch->context, NULL, CHANGE_DELIVERY_GAP, 0);
        return 1;
    }
    if (!batch) return 0;
    for (struct batch *item = batch; item; item = item->next) deliver(watch, item);
    release_batches(batch);
    return 1;
}
#endif
