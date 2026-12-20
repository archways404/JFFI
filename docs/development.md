# Building JFFI

[Overview](../README.md) · [Architecture](architecture.md) · [Engine commands](#try-the-indexing-engine) · [Benchmarks](benchmarks/README.md)

## Build and test

Install Python 3.11.4 or later and Rust through [rustup](https://rustup.rs/). Keep Python and Cargo on your path. Use the command for your platform from the project root.

| Platform | Native prerequisites | Optimized build |
| --- | --- | --- |
| Windows x64 | Visual Studio Build Tools with **Desktop development with C++**, the Windows SDK and the Rust MSVC toolchain | `.\build.cmd` |
| macOS on Apple Silicon | Apple’s Command Line Tools (`xcode-select --install`) | `sh build.sh` |

Both scripts run `jffi.py build`. The first build uses the [pinned Rust toolchain](../gpui/rust-toolchain.toml) and fetches missing dependencies. If [Zig 0.17.1](https://ziglang.org/download/) is missing, the script verifies the compiler download and keeps it under `indexer/.deps` in this checkout. SQLite is also checked against a pinned digest. The engine is placed beside the app executable. You can run the app without installing Python or compilers on the destination machine.

The `JFFI-…-source.tar.gz` [release asset](releases.md) includes the locked Rust crates in `gpui/vendor` and SQLite under `indexer/.deps`. A regular Git checkout fetches dependencies during the build.

Some versions of Windows `tar.exe` skip Unicode filenames in the bundled crates. To extract the full archive on Windows, use Python 3.12+ in a short path such as `C:\src`. Replace the example filename with the one from the release.

```powershell
python -I -m tarfile --filter data -e JFFI-v1.0.0-b1.g96715da19e0c-source.tar.gz
```

Keep the hidden directories. Run the build script from the extracted project root. For an offline build, install the pinned toolchains and platform SDK first. Use `python` in place of `python3` where needed on Windows.

| Command | Result |
| --- | --- |
| `python3 jffi.py dev` | Build and run the native app for this machine. |
| `python3 jffi.py build` | Build an optimized app in `gpui/target/release/`. On macOS this includes a signed `JFFI.app`. |
| `python3 jffi.py dmg` | On macOS, build the app and a verified local `JFFI.dmg` with an Applications shortcut. |
| `python3 jffi.py test` | Run the engine and app suites against temporary fixtures. |
| `python3 jffi.py check` | In a Git checkout with NumPy installed, run the full [local pre-merge checks](releases.md#merge-locally) for the staged tree. |
| `python3 jffi.py check-pr 42` | Run those checks on the reviewed [GitHub PR](releases.md#merge-on-github) commit and report its status. |
| `python3 jffi.py report-check` | Report a tested main or master commit staged on GitHub when a [required status rule](releases.md#require-the-local-result-on-github) is active. |
| `python3 jffi.py version` | Show the version and build number shared by both platforms. |
| `python3 jffi.py test-engine` / `python3 jffi.py test-app` | Run only the engine or app suite. |
| `python3 jffi.py test-volumes` | On macOS, mount two temporary APFS disk images to test full-drive indexing, live changes, disconnection and disk replacement. The regular test suite does not mount images. |
| `python3 jffi.py engine drives` | List mounted drives eligible for setup. |

### Build label and channel

Local builds show `v1.0.0 B1 dev` beside sync, including optimized builds. Hover for the short Git revision and test profile indicator when available. The release workflow sets `JFFI_CHANNEL` to `stable` or `beta`. Those builds display the revision directly, for example `v1.0.0beta:b1.g96715da19e0c`. A release source archive retains the revision in the original directory name. See [versioning](releases.md#version-and-build-number) for the commands that change the version and regenerate the README badge.

## macOS signing

Local builds use ad hoc signing by default. A rebuild can change the app’s identity even when you replace it at the same path. If you have an Apple signing identity, set `JFFI_CODESIGN_IDENTITY` to its name before running `python3 jffi.py build` or `python3 jffi.py dmg`. The build signs the engine first, then the app, and verifies the complete bundle. See [release signing](signing.md) for distribution certificates and notarization.

Use the same signing identity across updates so macOS can recognize the new version. See [Apple’s explanation of code identity and permissions](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements). Enable login sync from the installed copy and [check Full Disk Access](guide.md#full-disk-access-on-macos) after changing identities.

## Isolated development profile

By default, debug and release builds use the same [local profile](guide.md#local-files). Both recognize an existing [pHiLr profile](guide.md#upgrading-from-philr). To try the [first-launch appearance preview](guide.md#personalize-jffi) without changing your index or settings, open a debug build with a separate profile. The window title includes **Test profile**. Close it before choosing drives if you only want to try the appearance controls.

On Windows, run this in PowerShell from the repository root.

```powershell
$previous = $env:JFFI_GPUI_DATA_DIR
try {
    $env:JFFI_GPUI_DATA_DIR = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
    python jffi.py dev
} finally {
    $env:JFFI_GPUI_DATA_DIR = $previous
}
```

On macOS, run `JFFI_GPUI_DATA_DIR="$(mktemp -d)" python3 jffi.py dev`.

Pause sync before discarding a test profile or replacing a running development worker. The override is available only in debug builds. Run direct Cargo commands from `gpui/`.

For release builds, see [Testing a folder on its own](#testing-a-folder-on-its-own).

## Try the indexing engine

Use a test folder. `scan` returns a `rootId` to use in `list`. Pass an entry's `id` as `--parent` to list a subfolder.

```sh
python3 jffi.py engine scan /tmp/jffi-dev.sqlite /path/to/test-folder
python3 jffi.py engine list /tmp/jffi-dev.sqlite 1 --category images
python3 jffi.py engine search /tmp/jffi-dev.sqlite config --category code --type javascript
```

Both queries return JSON and accept `--limit` and `--offset` for paging. Pass an empty search term with a category to see all files of that category across indexed folders.

```sh
python3 jffi.py engine search /tmp/jffi-dev.sqlite 'budget final' --hide-noise
python3 jffi.py engine search /tmp/jffi-dev.sqlite '"budget final"' --extension pdf
python3 jffi.py engine search /tmp/jffi-dev.sqlite 'bugdet' --fuzzy
```

The shared matcher in [name_match.c](../indexer/index/name_match.c) lowercases UTF-8 filenames and normalizes them to NFC. Search keeps the original filename for display and file operations. Unquoted words can match in any order in one filename. Double quotes keep a phrase together, including in a query with other words or filters. `--fuzzy` permits one insertion, deletion, substitution or adjacent transposition per unquoted word of four or more Unicode scalars. The FTS indexes narrow the candidates before the matcher checks the whole name. `--hide-noise` skips [common generated directories](guide.md#how-results-are-ranked) below the scope without changing the index.

The line-oriented `search-server` accepts `fuzzy`, `hideNoise`, `recentIds` and `frequentIds`. The two ID lists accept at most 64 positive entry IDs each. The app snapshots them for the current result set. They only affect ranking within a match group. Manual sorting and counts ignore the lists. A minimal request is `{"term":"bugdet","fuzzy":true,"hideNoise":true,"page":{"limit":20}}`.

Use `--scope-root 1` to search one indexed location. Add `--scope-parent ENTRY_ID` to limit the search to a folder and its descendants. Both `list` and `search` accept `--extension png` for an exact extension, applied before sorting and paging. To include offline indexes in search, add `--include-offline`.

The first writer upgrades older profiles to schema 14 in a single transaction. Version 12 added folder totals. Version 13 refreshes changed Unicode search keys and rebuilds the two filename ordering indexes from existing rows. Version 14 adds a per-location queue of paths skipped while access was limited. Migration preserves entry IDs and sync checkpoints and requires no filesystem scan. Use the engine for writes so SQLite has the required tokenizers and `phlr_fold` function. The current reader can open earlier schemas. Earlier engines cannot open an upgraded profile, so use [separate profiles](#isolated-development-profile) when comparing releases. Keep the desktop app and engine from the same build together.

For directories, `entries.size` holds the sum of known regular file lengths in the indexed subtree. An initial scan calculates these totals before publishing the root. During later scans and file operations, SQLite triggers group changes by immediate parent in `folder_deltas`. Finish transactions that edit entries with `Store.commitEntries` to apply the net change to each affected ancestor and clear the table before commit. Moving a tree transfers its existing total. Links contribute no bytes.

Use `search DATABASE TERM --count` or add `"count": true` to a search worker request to get `{"total": N}` with the same scope, filters and offline policy as a regular search. Omit paging arguments. The count skips sorting and never builds result paths.

On Windows, an unfiltered search covering every root can read the number of matching filenames from the FTS5 vocabulary when the entire term is one token. This covers one or two characters in the short filename index and unambiguous three-character terms in the trigram index. Repeated occurrences in one filename count once. The vocabulary uses a temporary virtual table on the reader connection.

With an empty term and the same scope, the Windows reader uses FTS5's `xRowCount` to count all indexed entries. Each entry has one document, including directories and names too short to produce a trigram. The reader also uses this count to decide whether a search is sparse enough to sort just the matching IDs.

Search pages can opt into `"includeTotal": true` to receive `{"rows": [...], "total": N}` in place of the usual array. The total is null unless the reader already knows the exact count in the same SQLite snapshot. On Windows, a bounded sort by any column counts every match as it selects the leading rows. Type, extension and category use SQLite’s `NOCASE` comparison and place missing values last in either direction. A full ranking pass also counts verified matches after applying visibility and scope filters. It folds each candidate once and uses the same key for matching and breaking ties. Recent files and frequent folders affect order within a rank and leave the count unchanged. A limited prefix probe cannot supply a total.

When a partial search result has no total, the footer waits 120 ms and runs a separate count on a temporary reader. Editing the search cancels that reader. On Windows, scrolling can also supply the first exact total. The app accepts it after checking the overlapping row, duplicate IDs and lookahead, then cancels any pending count. A folder listing requests its count after 16 ms using the pane reader and retries a count interrupted by scrolling.

### Scrolling through indexed results

Details and Gallery draw the visible lines of a fixed-height list. The scrollbar uses the full count and the file list uses a smaller, contiguous window. A thumb jump reads the destination directly and leaves the current rows on screen until the new ones are ready. Normal scrolling fetches adjacent rows ahead of the viewport and releases distant rows in batches. The buffer keeps about 200 items on either side when available. Live folders still enumerate and sort a filesystem snapshot.

The query offset is the rank of the first row in the window. Selected files outside it stay in file order before or after the window. Use `window_range()` for layout, `row_position()` for a file’s absolute position and `scroll_to_row()` for the index of a stored entry. Tabs retain stable identities and ranks so they can restore sparse selections without reading the whole folder.

Keyboard repeats build on the last requested position while a read is in flight. Quick Look keeps the current file, about 200 items on each side and at least five neighboring files when available. It can keep longer runs of intervening folders and links to avoid losing progress when looking for the next preview.

A first scan publishes batches and marks the location complete at the end. Reindexing keeps the previous snapshot available until the new one commits. Run `scan` again for a manual refresh, or run `python3 jffi.py engine sync /tmp/jffi-dev.sqlite` to watch an index from the terminal.

Run `python3 jffi.py test-engine` to check scans, queries, and rescans against a temporary fixture.

### Recovering skipped paths on macOS

The [scanner](../indexer/index/scan.zig) records permission denials in [`access_retries`](../indexer/index/migrations/014_access_retries.sql) when the engine can’t confirm protected-folder access. Paths are relative to the indexed root. Live batches add to the queue in the same transaction as the journal checkpoint. A successful full walk replaces it. Removing a root also removes its pending paths.

An empty path requests one full check of the location. This covers more than 2,048 pending paths, upgrades from older indexes while access is limited and restricted starts on drives or home locations with no precise list. A healthy upgrade schedules no extra scan.

While an online root has pending work, the [sync worker](../indexer/sync/service.zig) checks effective access at intervals of 5 to 60 seconds. A new process may see an approval before the existing one does. The app can launch `sync DATABASE --refresh-access` to take over from a worker waiting on `.sync-limited`. The replacement verifies its own access before requesting the handoff and must acquire the usual exclusive sync lock before opening the database. The progress marker `.sync-checking` uses `access:COUNT` for these checks and a plain count for journal recovery.

The worker merges overlapping paths, takes the scan lock and checks affected subtrees without advancing the live checkpoint. A pause, failed check or lost permission rolls back the pass. Files still blocked with confirmed access stay skipped to avoid an endless retry. The [recovery tests](../indexer/test/test_access_recovery.py) simulate changes using ordinary permissions in a disposable home directory.

### Paging through indexed folders and search results

For Back, Forward and revisiting tabs, each reader remembers up to six recent folder requests and replies. Only the opening rows and folder counts are eligible, with a combined limit of 96 KiB per request and reply. The worker checks the exact request and SQLite’s data version on every lookup. A write from sync or another pane invalidates the remembered replies. Live directories and search results bypass this cache.

The pane reader keeps up to 131,072 ordered entry IDs (1 MiB) for a single view. For a deep jump in a sorted folder or search, the reader keeps IDs around the destination and the first 8,192 IDs for a quick return to the start. Only a complete set can answer absolute position queries. Sorting by size can also keep up to 1 MiB of folder totals so the reader can reuse the sums it calculated for ordering. Each page still reads its rows from SQLite. The reader releases the transaction between requests so a long browsing session won’t block checkpoints.

On Windows, the reader can prefetch three pages of IDs for unfiltered folders sorted by name and twelve for filtered folders, other folder sorts or explicitly sorted searches, up to 2,048 IDs. For metadata sorts it compares names only to break ties. As you scroll, the reader can sort matching siblings once by any column and reuse their IDs for later pages and position lookups. For descending name and date sorts, the reader samples the input and can sort the folder immediately if the entries already arrive in ascending order. The sample never limits which rows can appear. The reader sorts pointers to the keys and discards both after copying the ordered IDs. It falls back to SQLite if the sibling count exceeds the limit, the names and text fields exceed 8 MiB or a size sort needs to calculate missing folder totals.

For explicitly sorted Windows searches, the reader can keep up to 4,096 leading results in a priority queue while it reads the matching rows. Once the queue fills, a metadata value outside that window lets the reader skip folding the filename. Ties still use the full Unicode filename key and entry ID. Names and text fields in the queue occupy at most 8 MiB. Larger windows and unusually long keys use SQLite's sorter.

For common categories and extensions that use the filename index, the reader remembers the first page and continues from the last filename and ID. This preserves identical names in different folders without scanning past earlier files for each page.

On Windows, if exact names and other prefixes fill the requested page across all roots, the reader can take their IDs directly from the filename index. Recent files and frequent folders move ahead only within their own group. The first request reads just the requested window. Once scrolling starts, the reader can keep up to twelve pages of prefixes, capped at 4,096 IDs. Reaching the last prefix leaves later substring matches eligible.

For global Windows searches, the reader alternates between collecting full-text hits and scanning folded filenames in order. A complete set of up to 32,768 hits can supply the first page after the prefix matches. When the full-text query proves exact membership and every root is eligible, exhausting the hits also supplies the total. If the set grows too large, the ordered scan continues where it left off. With only metadata and visibility filters, the reader checks up to 24,576 entries in filename order before running the complete query. A partial set of candidates never determines the final ranking.

The Windows app repeats the last visible row when it scrolls past the first 100 results. If the count is still unknown and the next page is entirely within the substring matches, the reader can check up to 8,192 names and keep up to twelve pages ahead. Subsequent reads resume after the last folded name and ID and can check up to 32,768 names at a time. Promoted items appear once, at the start of their group. If a probe cannot fill the requested page, the reader falls back to the full search. Returning to the top can also reuse a complete sparse order with the same search preferences and database version.

With a category or file type selected, a Windows filename search can check up to 24,576 prefixes and then 8,192 names for substring matches. If the page is incomplete, the reader discards it and ranks the full set. For common terms of one to three characters, it samples up to 2,048 entries across the index to choose between the filename and category indexes. Both plans check every candidate against the remaining filters, including when counting results.

When a fuzzy, quoted, multiword or noise-filtered search needs a full sort, the Windows reader saves up to six pages of IDs around the requested position, capped at 4,096 IDs. It includes a preceding page when available. Reuse requires the same search settings, ranking preferences and database version. Counts still cover every match.

For a ranked search inside a large folder, the engine first checks a bounded set of prefix matches. When skipping ahead, it remembers whether a parent belongs to the folder and only builds full display paths for the returned page. The usual 24,576-candidate limit can grow to 98,304 for deeper requests. If fewer than one in four candidates in the initial window belongs to the requested folder, the reader stops expanding the search. A short page still runs the complete ordered query for any missing rows.

When a jump requires SQLite to rank the full subtree directly, the reader can reuse that order for nearby pages within the same 131,072-ID limit. It only stores an order that already includes the scope and ranking. Prefix probes, combined prefix and substring queries and candidates that still need a folder check cannot populate the cache. See the [five-page test](benchmarks/README.md#consecutive-pages).

For a deep jump in a default filename search, the reader can use the folded filename index directly. It counts prefixes, then reads the requested IDs from the nearer end of each group. The first and last filename IDs of the previous result also serve as starting points. Exact extensions use their own index. This path requires the current schema, an unrestricted set of roots and no filters that need additional file metadata.

The first page can return before the count. Once scrolling reaches substring matches, a sparse search can retain up to 65,536 ordered IDs (512 KiB) from the full-text index. The reader only does this when fewer than one in 16 entries matches. On Windows, searches with up to 2,048 matches can use this order even near the last page, where walking the filename index backwards could visit many unrelated names. For larger sets, up to 4,096 recent items and frequent-folder candidates can move ahead within their own match group. Larger preference sets use the full ranking query. Changing search preferences invalidates the remembered order and positions while keeping the count.

When a Windows full-text query proves exact membership, the reader folds each matching filename once to determine its match group and break ties. It discards the keys after sorting and falls back to SQLite if the keys would exceed 8 MiB.

End in an indexed search counts matches on the pane reader and requests a small window around the last match. The engine can read a nearby page in reverse order, including ties and missing values, then restore display order. It retains the count for the same query and checks SQLite’s data version on each read. For explicitly sorted results, it also keeps up to 4,096 IDs (32 KiB) near the end so scrolling back up can reuse the same sort. A full page of substring matches can satisfy a ranked search from the end. A partial page falls back to the complete ranking.

The next page must match the search term, root, folder, filters, sort, offline setting and SQLite data version. A different view or a commit invalidates the previous order. A page beyond the ID cache can still use the filename index or a reverse read. One-shot commands such as `list` and `search` also use that query.

### Indexed storage

`jffi-engine usage DATABASE ROOT_ID [PARENT_ID]` limits the default report to 100,000 children and two million descendants. Add `--folders` to rank the saved folder sizes using only the immediate children. This report leaves file counts null and the file list empty. Add `--complete` instead to read the entire indexed subtree and rank up to 12 folders and 12 files. Storage shows the folder overview while the full report runs in the background. Closing the page or changing location cancels the previous read.

The optional `--allocated` mode walks the indexed paths on a connected volume. It reads allocation metadata without opening file contents or following symbolic links. `allocated` identifies this mode in the response. `duplicateLinks` counts excluded hard links and `missing` counts files that could not be measured. A shared file contributes to the first folder visited within the requested subtree. A separate measurement of another subtree starts a fresh set of file identities. This mode leaves the saved folder sizes unchanged.

### Reversible file operations

The app adds `--record-undo` when creating, copying or recycling indexed items. A creation returns a receipt or `null`. Batch operations return an optional `item` per result. The app holds these receipts in memory for the current pane. Keep checked copy retries separate from the first batch so that each undo refers to the actual published name.

`jffi-engine undo-items DATABASE` reads a JSON array of 1–64 receipts on standard input. A live receipt moves the matching item to the system Trash or Recycle Bin. A recycled receipt restores the exact system-returned item without overwriting an existing name. The engine verifies parent identity and file metadata, including a recursive fingerprint of directory contents. It returns new receipts for successful inverses. Failed entries stay eligible for retry. A provider can recycle an item without returning a verifiable path, in which case the app cannot offer a restore.

Restores issue fresh entry IDs. For folders, the engine also returns the first 4,096 child IDs in breadth-first order, plus a checksum of their structure, names and types. When these match across a verified restore, the app reconnects earlier actions on those children to the new IDs. Each history stack keeps up to 20,000 such IDs. These hints never replace the checks on disk.

The regular suite exercises refusals using temporary profiles. On macOS, `JFFI_TEST_NATIVE_TRASH=1 python3 jffi.py test` also moves disposable test items through the real system Trash and restores them.

### macOS drive indexing

On local APFS volumes, two readers take separate subtrees from the root listing. Other Mac filesystems default to one reader. Each uses `getattrlistbulk` where available and reuses a 32 KiB buffer per active directory depth. A bounded queue carries names and compact metadata to a single SQLite writer. A first scan publishes 128 entries immediately, then up to 16,384 entries per batch with a half-second collection target. The Mac page cache target during that scan is 48 MiB.

### Windows drive indexing

On the first scan of a whole local NTFS drive, the engine tries read-only MFT enumeration with the current process permissions. It never prompts for elevation. When Windows allows volume access, the engine first collects directory IDs and parent IDs. The foreground reader opens the root and reads listings as it descends. Three workers can prepare up to 16 upcoming siblings at a time, with a queue of up to 64 jobs. Each child must match its parent’s actual listing and MFT parent ID. These listings supply sizes, timestamps and hard-link names missing from MFT enumeration.

The scanner releases each listing after its last entry and caps buffered listings at 128 MiB, separate from the directory ID table. It can start writing rows while other subtrees are still waiting to be read. An incomplete listing falls back to the directory reader for that subtree.

If volume access is denied, the filesystem is unsupported, or the snapshot exceeds its memory budget, the engine uses the normal directory scanner. It also uses that scanner for individual folders, incomplete subtrees and subsequent scans. Both paths skip the Recycle Bin and avoid traversing junctions.

The Windows directory scanner and live folder views request [FileDirectoryInformation](https://learn.microsoft.com/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_directory_information). This includes the long name, size, attributes and timestamps. It avoids requesting 8.3 aliases and extended attribute sizes that the app does not display. A filesystem that rejects the first request can fall back to `FileBothDirectoryInformation`. The reader never switches formats partway through a listing. Set `JFFI_LEGACY_DIRECTORY_INFO=1` on a direct engine invocation to compare the previous format. The Windows benchmark scripts clear `JFFI_` overrides before timing a scan.

During an initial Windows directory scan, up to four readers split a drive's top-level entries and walk separate subtrees. Individual folder scans use one reader by default. Readers pause when the shared queue fills. One SQLite writer publishes each batch and both filename search indexes together. The first batch is available after 128 entries. On large drives later batches can grow to 131,072 entries or about two seconds of collection time. SQLite commits and checkpoints can take additional time. Individual folders publish up to 16,384 entries per batch with a quarter-second collection target. Their SQLite page cache has an 8 MiB target and automatic checkpoints begin at 16,384 log pages. Individual file tracing and MFT snapshots bypass the queue.

Whole-drive scans on Windows use a 192 MiB SQLite page cache target and a 65,536-page automatic checkpoint threshold. When a scan ends or rolls back, the writer releases unused cache pages and restores the normal 2,000 KiB target and 1,000-page threshold. This also applies to the background sync worker, which keeps its database connection open after catch-up.

When reindexing an individual folder on a local Windows disk, the scanner samples 64 previously indexed top-level entries. Four or more directories allow four readers. With at least 16 directories in the sample and 4,096 entries in the tree, larger machines can use up to half their logical processors, capped at eight readers. Other folder scans keep one reader unless overridden.

The Windows writer marks existing IDs in a temporary bitmap of up to 4 MiB. Larger ID ranges use a temporary SQLite table. After consecutive IDs, the writer can read ahead in table order. Both individual lookups and sequential reads verify the root, parent, exact name, kind and classification before reusing a row. The bitmap protects a verified row from deletion during that walk, so a metadata edit can leave its generation and parent index unchanged. File length changes update folder totals through the usual triggers. Timestamp-only edits skip those triggers. When a directory ends, the writer closes the read before pruning and resumes from the last verified ID.

### Shared scan pipeline

Both macOS and Windows overlap directory reads with SQLite during a full reindex. Each reader reports when it has finished listing a directory. Only then can the writer remove previously indexed children that it did not see. An incomplete listing keeps its old children. The root is shared, so the writer checks it after all readers finish. Reindexing still publishes one transaction at the end.

Both platforms keep up to 128 KiB of each SQLite [statement journal](https://www.sqlite.org/tempfiles.html#statement_journals) in memory before using a temporary file. This reduces repeated writes during batched inserts. The database uses the same write-ahead log, synchronization and rollback behavior. The setting does not change the schema or require a reindex.

For command-line measurements, set `JFFI_SCAN_STATS=1` to print scan counters to stderr. In addition to the scanner, reader count, writer wait time and entry counts, the engine reports the following costs for each completed scan.

| Counter | Meaning |
| --- | --- |
| `batches` | Completed transactions, including the final commit |
| `search_insert_ms` | Time in the two bulk filename index inserts during initial indexing. Reindexing uses the regular triggers. |
| `commit_ms` | Time inside SQLite `COMMIT` calls, including any automatic checkpoints |
| `cache_pages_written` | Dirty pages written by SQLite’s page cache during the scan. The same page can be written many times. This counter excludes copying pages from the write-ahead log to the main database. |

The two new timers exclude opening the database, normal row inserts and final connection cleanup. Set `JFFI_DISABLE_MFT=1` to force directory scanning, `JFFI_SCAN_READERS=1` through `8` on Windows or `1` through `4` on macOS to control concurrency, or `JFFI_DISABLE_PIPELINE=1` to run serially. Unset these variables after testing. Use a fresh database for each run and the same account permissions when comparing results. Windows may cache metadata between scans.

## Testing a folder on its own

Run `jffi.exe --benchmark-folder DIRECTORY` on Windows or `jffi --benchmark-folder DIRECTORY` on macOS to open one existing test folder in a temporary profile. The app scans the folder before opening, starts with sync paused and labels the window **Test profile**. Keep the folder outside the temporary profile. Choose a directory below the drive root and close the window when you finish.

Only the index and preferences are temporary. File actions still affect the original files. Use disposable data for editing or transfer tests.

To time a search edit through the first correct GPUI paint, run `python docs/benchmarks/windows.py input DIRECTORY` on Windows with the [generated test folder](benchmarks/windows.md#prepare-a-test-folder). The script checks the files and starts three release windows with `--benchmark-input DIRECTORY`. Leave each window active and untouched until it closes. [Timing boundaries and raw samples](benchmarks/windows.md#from-search-box-to-results)

## Measuring live folder refresh

The pane reuses its search process for live folder reads. A request such as `{"read":{"browse":"C:\\Example"}}` reads one folder directly and returns a buffered JSON listing of up to 16 MiB. The worker opens SQLite only when it receives an indexed query. The app can still use the streaming `browse` command when the process is busy or unavailable, the engine predates the requested protocol or a buffered listing exceeds the limit.

The Windows pane requests `read.browsePacked` to decode entries during enumeration. Each [record](../indexer/index/scan.zig) starts with byte 1 and has a 32-byte header followed by its strings. The [reader](../gpui/src/search/packed.rs) publishes the rows only after a final JSON `[]` line. An error or truncated stream discards the entire listing.

Windows supplies file metadata in the directory listing, but NTFS can report a stale timestamp for a subfolder. On local disks, the reader groups up to 128 entries at a time when it encounters a subfolder. It checks timestamps directly, using up to four readers for 16 or more subfolders and up to eight for 64 or more. The listing keeps its original order. Smaller groups and remote folders use serial lookups.

Open unindexed folders use a nonrecursive FSEvents watch on macOS and a directory change notification on Windows. Before rereading the folder, the app groups changes for 16 ms on macOS and 4 ms on Windows. Sustained activity doubles the delay up to 400 ms. A quiet period of 100 ms restores the short delay. If Windows cannot register a thread pool wait, the app checks the existing notification every 400 ms.

Run `jffi.exe --benchmark-live` on Windows or `gpui/target/release/JFFI.app/Contents/MacOS/jffi --benchmark-live` on macOS. Keep the matching engine beside the executable. Set `JFFI_BENCHMARK_REPORT` to a new JSON path before launching. The app creates an empty folder in a temporary profile, opens it in Details view and adds and removes eight files per batch. Leave the window visible and untouched until it closes. It runs one warm-up and 12 measured batches with pauses from 200 to 566 ms. Each operation samples 12 evenly spaced delays across a 400 ms cycle.

The two numbers per batch are milliseconds from the final file close or removal to the first matching GPUI paint marker. The app checks all eight distinct names on addition and an empty folder on removal. Timings include the notification, directory read and CPU scene build. They exclude GPU presentation and any search indexing. A timed-out observation produces an error report.

## Windows change journal

On a whole local NTFS drive, the engine tries to read the existing [USN change journal](https://learn.microsoft.com/en-us/windows/win32/fileio/change-journals). It never creates or resizes a journal or requests elevation. Subfolders, unavailable journals and other filesystems keep using ordinary directory notifications and a recovery scan after time offline.

- On attachment, arm `ReadDirectoryChangesW` before reading the current journal position. Verify the drive serial number, journal ID and saved position against the retained interval.
- Read at most 32 MiB of V2 history in 128 KiB pages. Resolve parent IDs and queue both sides of renames, including names that have since been deleted. Stop at the position captured after arming. Newer changes arrive through the live watcher.
- Save the new position with the corresponding SQLite changes. While the watcher is active, pending changes can trigger a checkpoint refresh every 30 seconds. A failed refresh leaves the previous durable position intact.
- If an offline gap cannot be replayed, check the tree and establish a new starting position. Examples include expired records, an unresolved parent, a hard-link change, an unsupported record format and a queue overflow. With a saved position, an interrupted live notification stream gets one replay attempt before recovery.

Use a debug build in a separate profile with `JFFI_TRACE=events` to distinguish a resumed watch from a full reconciliation. Keep traces private because they can include local paths. The [decoder and replay tests](../indexer/sync/usn.zig) run on both platforms with `python3 jffi.py test-engine`. Testing volume access and live journal delivery requires Windows.

## Measuring indexed folder refresh

The macOS worker wakes on FSEvents and can replay changes since a saved journal checkpoint. Windows keeps reading directory notifications while SQLite is busy, with up to 16 MiB of completed reads per location. If a foreground scan delays writes, the worker can hold up to 131,072 distinct pending paths or 16 MiB of path data per location. A delivery gap can trigger a replay or a recovery scan.

The worker groups nearby edits into one transaction. It looks up individual names directly. For groups of at least 32 changes in a folder, it reads directory entries together and keeps metadata for the requested names. In very wide folders it stops after reading 64 entries per changed name and looks up any remaining names individually. Ambiguous names or unsupported queries can trigger a parent listing.

All windows using the same profile share a revision watcher. On Windows the first batch after a lull uses a 4 ms delay in the sync worker and a 2 ms delay in the revision watcher. These waits use one-shot high-resolution timers when available. They leave the system timer resolution unchanged. Writes to unrelated profile files leave the listing alone. A two-second status check handles missed notifications and retries changes deferred by a rename or transfer.

Run `python docs/benchmarks/windows_changes.py indexed gpui/target/release/jffi.exe` after a release build. Keep the window active and leave the folder untouched until it closes. Pass more release executables to rotate the order of the builds, each with its own adjacent engine.

On macOS, use the same release command and report variable as for live folders, replacing `--benchmark-live` with `--benchmark-sync`. The `--benchmark-sync` window uses the same eight-file changes and paint checks as the live folder test. It starts with a new, empty indexed folder and a private sync worker. The worker watches only that folder and finishes startup recovery before the window opens. One warm-up pair precedes 12 measured pairs. The delay before each operation ranges from 200 to 2,033 ms, sampling 12 evenly spaced positions over the original two-second polling interval.

Each timing includes directory notification, the SQLite commit, revision detection, a fresh read of the indexed folder and the CPU paint marker. It excludes initial indexing and display presentation. The temporary worker exits with the benchmark through a Windows job or a parent process check on macOS.

## Measuring scroll performance

On Windows, F12 → Performance shows CPU usage, working set and private committed memory for the GPUI process. The CPU graph keeps 30 samples, taken about once a second. Sampling pauses during performance captures and while the window is hidden.

Open F12 → Performance and press the activity icon to record three seconds while scrolling. The panel compares consecutive captures. Pin one to keep it as a baseline. The report includes render intervals, scene build times, stalls, load times and thumbnail counts. It distinguishes visible rows, buffered rows, entries retained outside the buffer for selection or keyboard focus, and the total item count when known. It excludes paths and logs. Scene timing runs from the GPUI render callback through the last paint marker and excludes GPU submission and presentation. See [Developer tools](guide.md#developer-tools) for docking and resizing.

Run the release executable with `--benchmark-indexed` to scroll through a temporary index of 3,000 files, `--benchmark-search` for indexed results across 30 nested folders, or `--benchmark-wheel` to exercise in-memory scrolling. Set `JFFI_BENCHMARK_REPORT` to a new writable JSON file path to save the results. The report includes the maximum visible row count, peak resident rows and the total distance scrolled, including evicted rows. The render rate measures GPUI callbacks. Display refresh and presented frames require separate measurement.

**Settings → Developer → Developer mode** enables additional console sources. It defaults to off in release builds and on in debug builds. The engine buffer captures up to 384 records for this app process. The Sync view reads the latest 128 KiB of the existing worker log, up to 500 lines. Changing Developer mode leaves the worker and its trace level alone.

To include individual filenames and watcher paths in local diagnostics, run `JFFI_TRACE=files python3 jffi.py dev` on macOS. File tracing can generate substantial logs. Restart the worker for a changed trace setting to take effect.
