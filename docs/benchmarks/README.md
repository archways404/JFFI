# Measuring JFFI on macOS

These runs predate the rename from pHiLr. The charts and data files use the JFFI name. The sample values, dates and build identifiers are unchanged.

[Windows benchmarks](windows.md) · [Earlier graphs](history.md) · [Latest Windows comparison](comparison.md) · [Detailed graphs](details.md#macos-benchmarks) · [17 December measurements](macos-apfs.json) · [Earlier measurements](results.json) · [Test script](macos.py) · [Chart generator](charts.py)

We tested on a 10-core Apple M5 Mac with 16 GiB of memory running macOS 27.2.1. The **17 December 2026** measurements compare the optimized engine with `c9a3085` on local APFS storage. Both used Zig 0.17.1, SQLite 3.55.0 and `ReleaseSafe`. The [data file](macos-apfs.json) includes the SHA-256 digest of each engine, every paired sample, the command search times and the recursive size results. The command tests used the system copies of `mdfind` and `find` and `fd` 10.5.0.

The **16 December** measurements cover the first Macintosh HD scan, folder listings, time until new files appeared and coverage in Finder and Raycast 2.17.1.0. The [earlier data](results.json) also retains the old command tests at `f0940d5` and a separate five-round comparison. The measurements cover filename search and metadata. They don’t measure full-text search or frame rate.

## Run the tests

Use Python 3.9 or later and run the commands from the repository root. [Build the release app](../../README.md#development-setup), index the startup drive and let sync finish catching up. Keep the worker active for the new-file tests. Spotlight must cover both `/System/Applications` and the profile directory (normally `~/JFFI`). Install [fd](https://github.com/sharkdp/fd) for the four-command test.

```sh
python3 docs/benchmarks/macos.py search
python3 docs/benchmarks/macos.py sync
python3 docs/benchmarks/macos.py coverage
python3 docs/benchmarks/macos.py sizes
```

The script uses the release engine and the [active profile](../guide.md#local-files), including an existing profile in `~/pHiLr` after an upgrade. It writes JSON to standard output and instructions to standard error. The `sync` and `coverage` tests create uniquely named text files in the profile directory and clean them up afterward. They leave the drive selection, database and preferences in place. The script does not open or control Finder or Raycast. The `sizes` test needs `rustc` to compile [the filesystem walk](walk.rs) in a temporary directory.

## Compare two builds

[compare.py](compare.py) takes paths to two release engines. Save a copy of the first engine outside your checkout before building the second. To build just the engine in either revision, run `python3 -c 'import jffi; print(jffi.build_engine(True))'` from the repository root.

```sh
python3 docs/benchmarks/compare.py \
  --before /path/to/previous/jffi-engine \
  --after indexer/zig-out/release/jffi-engine \
  --rounds 8 --read-rounds 40 --deep-pages \
  --database "$HOME/JFFI/index.sqlite"

python3 docs/benchmarks/compare.py \
  --before /path/to/previous/jffi-engine \
  --after indexer/zig-out/release/jffi-engine \
  --rounds 8 --folder /System/Library/Frameworks
```

The script creates a temporary database for each scan. With `--database`, it also makes a private SQLite backup for read tests. Allow enough space for a copy of your index. Both readers use the same snapshot. The script removes its temporary files on exit and reports timings, peak memory and counts without filenames. Omit `--deep-pages` on smaller indexes. Omit all three of `--database`, `--read-rounds` and `--deep-pages` to run just the indexing tests.

### APFS indexing

For each of eight rounds per folder, we alternated which engine ran first. Each run scanned into an empty database, then reindexed the same tree. The wall clock includes process startup, database setup, writing and shutdown. We left the filesystem cache alone. The table shows medians. Peak memory is the maximum resident set size reported by `/usr/bin/time -l`, sampled once per invocation.

| Tree and operation | Previous | Optimized | Time saved | Previous peak | Optimized peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| SDKs · first scan | 5,892.5 ms | 1,019.5 ms | 83% | 48.20 MiB | 50.56 MiB |
| SDKs · reindex | 812.4 ms | 512.1 ms | 37% | 25.34 MiB | 26.07 MiB |
| Frameworks · first scan | 2,208.6 ms | 434.6 ms | 80% | 25.99 MiB | 26.75 MiB |
| Frameworks · reindex | 378.3 ms | 273.5 ms | 28% | 16.08 MiB | 16.51 MiB |

The Command Line Tools SDKs contained 102,504 entries and the system frameworks contained 42,512. Neither engine skipped an item. Two readers can discover sibling folders in different orders, so a fresh database can assign different row IDs. The script compares a digest of every path and its metadata across scans, then separately requires stable row IDs and parent IDs on reindex. It runs these checks outside the timer.

These tests cover repeatable system folders. They don’t predict the time for a whole drive that also contains protected locations, active downloads and other changing files. [Indexing graph](mac-index-overview.svg)

### First page across the index

We opened a separate snapshot of **3,151,723 entries** and searched without a folder filter. For each of two fresh pairs of readers, we ran one warm-up round followed by ten measured rounds. Each round shuffled the same 16 terms with a seeded generator and alternated which engine went first. The timer covered sending a request and receiving its entire response. It excluded process startup, JSON decoding, verification and drawing the results.

| Queries | Requests per build | Previous median | Optimized median | Previous 95th | Optimized 95th | Previous maximum | Optimized maximum |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Common words | 160 | 0.2805 ms | 0.2730 ms | 0.441 ms | 0.469 ms | 0.942 ms | 1.132 ms |
| Filenames | 160 | 0.2335 ms | 0.2335 ms | 0.388 ms | 0.375 ms | 0.800 ms | 0.796 ms |
| All terms | 320 | 0.2545 ms | 0.2530 ms | 0.431 ms | 0.438 ms | 0.942 ms | 1.132 ms |

The median changed little. The 95th percentile for common words rose by 0.028 ms. Both builds returned the same bytes on every request. We also checked the IDs and order of each 101-row page using a separate SQLite scan of the entries table. Each term had enough matches to fill the first page. Short queries, filters and later pages can take longer.

- **Common words** include `readme`, `config`, `icon`, `report`, `notes`, `project`, `data` and `test`.
- **Filenames** include `.gitignore`, `readme.md`, `package.json`, `cargo.toml`, `license`, `makefile`, `info.plist` and `index.html`. The engine still matches substrings.

Run the [first-page test](first_page.py) with all indexed drives online. It makes a temporary SQLite backup and reports timings and counts. Its checks require at least one match per term. The [first-page graph](mac-first-overview.svg) shows medians and 95th percentiles rounded to hundredths of a millisecond.

```sh
python3 docs/benchmarks/first_page.py \
  --before /path/to/previous/jffi-engine \
  --after indexer/zig-out/release/jffi-engine \
  --database "$HOME/JFFI/index.sqlite"
```

### Search pages from a running reader

Both engines read the same private snapshot of **3,151,621 entries**. After a warm-up, we sent each request 40 times to each reader, alternating the order. The clock starts when the request is sent and stops when the whole response arrives. Process startup, JSON decoding and drawing the results are excluded. The script rejects differences in the returned rows or their order. The 95th percentile is the 38th sorted sample out of 40.

| Request | Rows | Previous median | Optimized median | Previous 95th | Optimized 95th |
| --- | ---: | ---: | ---: | ---: | ---: |
| All indexed images | 101 | 5.580 ms | 5.585 ms | 5.897 ms | 6.374 ms |
| Home folder · `README` | 101 | 0.714 ms | 0.712 ms | 0.804 ms | 0.809 ms |
| Home folder · `a` after 5,000 matches | 101 | 12.353 ms | 11.029 ms | 13.847 ms | 12.725 ms |
| Home folder · `a` after 18,000 matches | 101 | 833.357 ms | 17.593 ms | 993.717 ms | 18.830 ms |
| Startup drive root · largest first | 21 | 0.140 ms | 0.146 ms | 0.158 ms | 0.170 ms |

We added the 18,000 offset after profiling a jump that exceeded the old candidate limit. It illustrates the benefit when many names start with the query inside the selected folder. Sparser searches and very deep offsets can still require the complete ranked query. The first page of `README` and the size sort changed little. [Search page graph](mac-pages-overview.svg)

### Consecutive pages

The optional `--deep-pages` test needs at least 100,505 matches for `a` in the home folder. Each of eight pairs used fresh readers and alternated which build ran first. We warmed the first page at offset zero, then timed five consecutive pages of 101 matches starting at offset 100,000. The readers had to agree byte for byte and return full pages. There were no writes during the test.

| Request | Previous median | Optimized median |
| --- | ---: | ---: |
| Jump to offset 100,000, eight samples | 2,193.77 ms | 1,769.83 ms |
| Next four pages, per page, 32 samples | 1,747.96 ms | 0.33 ms |
| Five requests combined, eight samples | 9,421.79 ms | 1,771.34 ms |

The combined result is the median of the five-request sum for each run. It excludes time spent looking at a page. The first jump still requires a full ranking. The reader retains ordered IDs for nearby pages and fetches their current metadata as needed. Changing the query, scope, filters or index invalidates that order. [Consecutive pages graph](mac-sequence-overview.svg)

### Earlier comparison from 16 December

We compared `52ab9bc` with `700b64a` in five paired rounds, alternating which engine went first. The [chart](comparison.svg) compares the medians and shows the share of the earlier time saved on each task. A value above 99% still represents a measurable wait.

- **Indexing.** Each engine scanned `/Library/Developer/CommandLineTools/SDKs` into an empty database, then reindexed it unchanged. All 102,504 entries matched, including IDs, parent relationships, names and metadata. No entries were skipped. Use `--folder` to substitute another stable tree.
- **Memory.** The median maximum resident set size from `/usr/bin/time -l` went from 12.8 to 45.3 MiB for the first scan and from 11.3 to 23.3 MiB for a repeat scan. The scanner uses a larger temporary cache and overlaps directory reads with database writes during the first scan.
- **Progress.** The first 128 entries become searchable after the first commit. The scanner publishes subsequent batches every 16,384 entries or about half a second, whichever comes first. SQLite starts a checkpoint at 16,384 pages in the write-ahead log, about 64 MiB with 4 KiB pages. The log can grow beyond this threshold.
- **Queries.** After one warm-up per request, two persistent readers served the same four requests against a 3,042,624-entry snapshot. We measured from writing a request through receiving the complete response, excluding process startup and JSON decoding. The script rejects any difference in returned rows or order.
- **Scope.** The image filter covers all indexed locations. The home-folder queries request 101 matches for `README` and 101 matches for `a` after skipping 5,000. The size sort covers the 21 entries at the top of the startup drive and includes recursive folder totals. These cases exercise large searches and sorting. Smaller subtrees can take about the same time in both builds.

## Filename search

For the 17 December test, we used a temporary copy of the same drive index as the paired search tests. Each run uses eight application names under `/System/Applications`. The script shuffles the names and the command order with seed 926, warms up for one round, then records five rounds. The published results pool two runs of 40 searches per tool. No queries were excluded.

The clock starts just before launching each process and stops after decoding and sorting its absolute paths. The operating system's file cache stays warm. A sample counts only when the four sorted path lists match, include at least one result and contain at most 100 results. The engine requests 101 to detect overflow.

| Tool | Work per query | Median | 95th percentile |
| --- | --- | ---: | ---: |
| JFFI | Search the existing drive index in the selected subtree | 12.7 ms | 34.6 ms |
| Spotlight | Ask `mdfind -onlyin` for a `kMDItemFSName` substring | 40.1 ms | 96.9 ms |
| fd | Walk the tree including hidden entries, without applying ignore rules | 82.1 ms | 126.1 ms |
| find | Walk the tree with `-iname` | 561.3 ms | 1122.9 ms |

The median averages the two middle observations. The 95th percentile is the 76th value out of 80 after sorting. The [combined search chart](search-overview.svg) pairs median search times with a separate [file coverage test](#file-coverage). The [detailed search graph](search.svg) compares JFFI with Spotlight. Both columns start at zero and use the same scale. The percentages divide the difference in elapsed time by Spotlight’s time at the same percentile, using the unrounded measurements. An interactive app can keep a process alive, render results incrementally or search a different scope.

## Time until new files appear

The `sync` test writes four batches of eight small text files directly inside the profile folder. Batches start 16 seconds apart. Each stays on disk for 12 seconds. The clock starts when the last file in that batch closes.

Two readers poll independently at 250 ms intervals. One sends a query to JFFI's warm search process on the startup drive. The other launches `mdfind` scoped to the profile directory. Both check all eight expected paths. The times include the wait until the next poll and the cost of retrieving the results. A timeout is recorded as `null`.

For Raycast, open **Search Files**, enter the printed prefix during the 15-second countdown and leave it in place. Record the last time the list was incomplete and the first time all eight distinct filenames were visible, relative to the batch timestamp printed by the script. Ignore duplicates in the preview. If the first check is complete, use zero as the lower bound. These observations give a window for each batch, so we do not calculate a Raycast median.

| Batch | JFFI | Spotlight | Raycast observation window |
| --- | ---: | ---: | ---: |
| 1 | 0.513 s | 5.329 s | 0–1.385 s |
| 2 | 1.018 s | 5.013 s | 2.343–5.912 s |
| 3 | 1.023 s | 4.509 s | 3.457–8.100 s |
| 4 | 0.770 s | 5.283 s | 0–2.834 s |

The graph uses the four batches observed in all three tools. A separate four-batch repeat without Raycast ranged from 0.254 to 2.094 seconds for JFFI and 4.495 to 5.520 seconds for Spotlight. Both sets are in [results.json](results.json).

## File coverage

The `coverage` test creates two files in each of four locations under one temporary directory. The folder contains a `.gitignore` with the line `Exports/` and no Git repository. The files share the unique prefix printed by the script.

1. Let indexing settle. For the published run we waited about four minutes.
2. In [Finder](https://support.apple.com/guide/mac-help/narrow-search-results-in-finder-mh15155/mac), search **This Mac** by filename. In [Raycast](https://manual.raycast.com/file-search), use **Search Files** with all file types. Count distinct filenames by group before pressing Return in the terminal.
3. Compare those counts to the command results. Here `fd` uses its ordinary filtering rules, unlike the timed tree walk.

| Reader | Top level | `Projects/Spring` | `.Drafts` | `Exports` |
| --- | ---: | ---: | ---: | ---: |
| JFFI | 2 | 2 | 2 | 2 |
| Finder | 2 | 2 | 0 | 2 |
| Raycast | 2 | 2 | 0 | 0 |
| mdfind | 2 | 2 | 0 | 2 |
| fd | 2 | 2 | 0 | 2 |
| find | 2 | 2 | 2 | 2 |

These are observations with the settings on this Mac. Hidden files and ignored folders are intentional exclusions in some tools. The [Windows tests](windows.md) cover Files and File Explorer.

## Folder reads and recursive sizes

The listing columns come from 16 December. We repeated the size tests on 17 December with the optimized engine and the same index snapshot used for search. No Finder windows were timed. Each pair had one warm-up and eight measured rounds. The two readers alternated going first, and all 56 pairs returned matching results.

| System folder | List with JFFI | List directly | Size with JFFI | Size directly |
| --- | ---: | ---: | ---: | ---: |
| `/System/Applications` | 106.5 µs | 81 µs | — | — |
| `/System/Applications/Utilities` | 62 µs | 42 µs | 4.90 ms | 29.00 ms |
| `/System/Library/Fonts` | 148.5 µs | 255.5 µs | 4.72 ms | 1.32 ms |
| `/System/Library/Sounds` | 55 µs | 52.5 µs | 4.64 ms | 0.07 ms |

For listing, a release Rust test requested the first 1,000 entries from JFFI’s running search process and compared them to `std::fs::read_dir` plus metadata. Each complete folder fit in one page. Both sides sorted the names, directory flags and regular-file lengths before the timer stopped.

For sizes, the standalone `sizes` command launched `jffi-engine folder-sizes` once per folder and decoded its total. The compiled Rust walker timed its traversal internally and summed the logical byte lengths of regular files without following symlinks. The script checked every byte total. The chart includes process startup on the JFFI side. The app normally reuses a running reader.

## Initial drive scan

This is the earlier whole-drive measurement, recorded before the APFS changes. The first-scan graph uses the elapsed time between starting the initial Macintosh HD scan in setup and its completion. The scanner processed 2,984,175 entries in 223.683 seconds, skipped 840 items and produced an 860,512,256-byte database. One skipped directory can hide many entries. Permissions, cache state and the directory structure all affect the result.

For a comparable measurement, use a fresh profile and record cumulative entries against elapsed time during setup. Keep access permissions fixed. The published series retains every eighth progress sample and the final count. The search tests above reuse the existing index and require no reset.

## Rebuild or check the graphs

```sh
python3 docs/benchmarks/charts.py
python3 docs/benchmarks/charts.py --check
```

The generator uses the Python standard library. It reads [macos-apfs.json](macos-apfs.json) for the new Mac measurements, [results.json](results.json) for earlier observations and the [Windows datasets](windows.md) for the PC panels. The test script reports new measurements separately. To update the published comparison, review matching results and exclusions, place the measured samples in the same column order, update the manual observations, regenerate the SVGs and check the text and tables against the new results.
