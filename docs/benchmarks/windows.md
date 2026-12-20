# Measuring JFFI on Windows

These runs predate the rename from pHiLr. The charts and data files use the JFFI name. The sample values, dates and build identifiers are unchanged.

[Earlier graphs](history.md) · [Latest Windows comparison](comparison.md) · [Detailed graphs](details.md#windows-benchmarks) · [Current measurements](windows-release.json) · [Earlier builds](windows.json) · [Windows scripts](windows.py) · [macOS tests](README.md)

The PC ran Windows 11 Pro 26H2 (26300.9974) on a Ryzen 7 7800X3D with 32 GiB of RAM and a 1 TB WD Green SN350 NVMe drive formatted as NTFS. The tests used File Explorer 10.0.26100.9818 and [Files by Files Community](https://files.community/) 4.4.0.0. The earlier series started on 16 December 2026 at `c6981ca`. We ran with standard permissions and left Windows Search and the filesystem cache alone.

The earlier app checks show which names were visible [while typing](#what-appeared-on-screen) at `c6981ca` and [after adding files](#visible-changes-in-an-open-folder) at `8505879`. We repeated the [filename queries](#filename-queries) with `43a2a00` and measured [displayed FPS](#displayed-frames-while-scrolling) with `96f10a2` on 17 December. The [Mac command comparison](README.md#filename-search) uses different files and includes process startup.

## Current Windows release

We tested the Windows release at `4193a2f` on 17 December 2026 on the same PC. The [measurements](windows-release.json) include three standard-permission scans, searches, scrolling and folder updates. Each scan created a separate database on C: and verified the entry counts against SQLite. The benchmark never queried the user’s index. The earlier elevated run is identified by its own revision.

### Drive timing and coverage

| Run | Entries | First scan | First 128 searchable | Reindexed entries | Reindex | Skips per walk |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,115,750 | 53.419 s | 41.9 ms | 2,116,287 | 15.429 s | 1,129 |
| 2 | 2,116,288 | 53.709 s | 39.6 ms | 2,116,287 | 13.774 s | 1,129 |
| 3 | 2,108,075 | 64.132 s | 38.1 ms | 2,108,074 | 14.212 s | 1,129 |

All six walks used the directory scanner. First scans took **53.7 s** at the median, and repeat scans took **14.2 s**. The first 128 entries became searchable within 42 ms on all three runs. The fresh databases occupied 776–777 MiB. Peak working sets were about 283 MiB.

We found two copies of the generated test tree during the first attempt at the whole-drive check. The verifier rejected that run. We removed one copy, verified the other and repeated the full scan, reindex and search for run 3. This accounts for most of the difference in entry counts.

At these rates, five million entries would take roughly **126–152 seconds** to index. This estimate scales the three observed rates by entry count. It assumes a similar directory structure, storage speed, cache state and system load. A skipped folder can hide many files.

In a separate **elevated** test at `1e5f976`, the NTFS Master File Table (MFT) reader supplied all **2,257,897 entries** in **151.8 s** with **35 skips**. Preparing the scanner took 34.13 s and the first 128 entries became searchable after 34.16 s. The database occupied 830 MiB. Elevation exposed more of the drive. The different permissions, revisions and drive contents prevent a direct speed comparison. The archived comparison uses ordinary permissions for its scan and search charts.

### Searching the saved index

In runs 1 and 2, each reader searched the same 8,201-file folder after reindexing. All five returned the same eight paths for every timed query. The [comparison graph](search-overview.svg) uses JFFI’s drive index and the faster Windows Search query. These are measurements of **running search processes**. The [everyday tasks](#everyday-tasks-in-windows) include the time to display filenames in the app.

| Reader | Median | 95th percentile |
| --- | ---: | ---: |
| JFFI, drive index | 0.96 ms | 1.47 ms |
| Windows Search, prefix | 5.15 ms | 5.85 ms |
| Direct folder walk | 14.21 ms | 15.96 ms |
| Windows Search, substring | 97.76 ms | 106.64 ms |
| JFFI, folder index | 0.59 ms | 0.76 ms |

In run 3, two new readers searched all **2,108,074 entries** with no folder filter. The [whole-drive method](#searching-a-saved-drive-index) checks the eight generated paths or verifies the first 101 ordered IDs by independently querying the entries table. Each reader measured ten rounds after warming up. All 320 requests are included. Timings cover the request, reply, JSON decoding and path sorting. The clock excludes startup and drawing the window.

| Whole-drive queries | Requests | Median | 95th percentile | Slowest |
| --- | ---: | ---: | ---: | ---: |
| Distinctive names | 160 | 0.67 ms | 1.04 ms | 1.31 ms |
| Common words | 160 | 1.75 ms | 2.21 ms | 2.57 ms |
| All terms | 320 | 1.30 ms | 2.04 ms | 2.57 ms |

To repeat these measurements, [prepare one test folder](#prepare-a-test-folder) in a local directory covered by Windows Search. Remove previous copies of the fixture first. Run the first command twice and the second once. Each command builds a fresh temporary index and reindexes it before querying.

```powershell
python docs/benchmarks/windows.py drive C:\ --reindex --search-in $fixture
python docs/benchmarks/windows.py drive C:\ --reindex --whole-drive $fixture
```

### Drawing results and scrolling

The [input test](#from-search-box-to-results) ran in three separate release windows at `4193a2f`. After each window’s 80 edits we checked that the 8,064-result search showed the right total, last filename and first filename. The timer stops at the first correct CPU paint. The [display test](#displayed-frames-while-scrolling) measures displayed frames separately with PresentMon 2.6.0 on a 360 Hz display. No wheel steps stalled in the nine runs.

| Search box edits | Median | 95th percentile | Slowest | Under 10 ms |
| ---: | ---: | ---: | ---: | ---: |
| 240 | 4.05 ms | 6.89 ms | 8.54 ms | 240 |

| Scrolling workload | Run 1 | Run 2 | Run 3 | Median displayed FPS |
| --- | ---: | ---: | ---: | ---: |
| 10,000 rows in memory | 273.3 | 271.8 | 266.3 | 271.8 |
| 3,000 files in one indexed folder | 275.8 | 268.5 | 275.3 | 275.3 |
| 3,000 search results | 252.7 | 268.7 | 270.8 | 268.7 |

Each run covered about 37,480 pixels. Layout requested at most 19 rows at a time. Both indexed workloads fetched 12 additional batches per run. The list released distant rows as it moved.

| Workload | Peak rows held | Rows held at finish | Median batch time | Slowest batch |
| --- | ---: | ---: | ---: | ---: |
| Indexed folder | 546 | 348 | 0.93 ms | 2.07 ms |
| Search results | 546 | 348 | 1.13 ms | 4.21 ms |

These counts cover the list and its read-ahead buffer. Explicit selections can retain additional entries. The in-memory control deliberately held all 10,000 rows. The previous measurements at `fcc2264` recorded 285 displayed FPS in search and 3.90 ms per search edit at the median.

In the same 3,000-file indexed folder test, the earlier build `1e5f976` averaged **302.5, 301.8 and 300.2 displayed FPS** across three runs. The median was **301.8 FPS**. We tested `1e5f976` and `4193a2f` with a 1,120 × 716 viewport on a Radeon RX 9070 XT driving a 2,560 × 1,440 display at 360 Hz. System load can vary between runs.

To reproduce the rates from the [recorded samples](windows-release.json), use `previous_ui.display.runs` for `1e5f976` and `display.runs` for `4193a2f`. Select runs with `mode` set to `indexed`, sum each run’s six `displayed_per_second` counts and divide by six. Take the median of those three rates before rounding. PresentMon counts frames that reached the display. The app’s render callbacks are recorded separately.

For the [folder refresh graph](refresh-overview.svg) at `4193a2f`, we ran [the two folder workloads](windows_changes.py) three times each. We alternated which one ran first. Each run added and removed batches of eight files, discarded one warm-up pair and recorded 12 pairs. The clock starts when the last file closes or is removed. It stops at the first correct CPU paint. Indexed folders went through the sync worker and SQLite. These were folder-level tests with standard permissions. They do not measure journal replay after downtime.

| Folder | Added, median | Added, 95th | Removed, median | Removed, 95th |
| --- | ---: | ---: | ---: | ---: |
| Indexed | 47.2 ms | 51.8 ms | 34.2 ms | 67.3 ms |
| Unindexed | 32.3 ms | 35.0 ms | 32.3 ms | 36.0 ms |

## Everyday tasks in Windows

The [everyday chart](daily-overview.svg) measures **time until eight matching filenames appear in a window capture**. We used the `4193a2f` release, Windows 11 File Explorer 10.0.26100.9818 and Files 4.4.0.0 on the PC above. These are warm interactions in running windows. App launch, initial indexing and time spent choosing a folder are outside the clock.

Each timing shows the **median / 95th percentile in milliseconds** over 24 trials. The JFFI column uses its prepared index. The Files search row measures suggestions.

The [search comparison](filename-search.svg) plots each of the 24 captures per app below its median. The time axis is logarithmic so equal distances represent equal ratios. Some ticks overlap. The headline subtracts JFFI’s median from File Explorer’s before rounding. Regenerate the charts from the [recorded trials](windows-release.json) with `python3 docs/benchmarks/charts.py` from the repository root.

| Action | JFFI | File Explorer | Files 4.4 | JFFI without an index |
| --- | ---: | ---: | ---: | ---: |
| Find eight files by name | 31.8 / 39.0 | 851.8 / 869.5 | 375.3 / 396.4 | — |
| Open a folder with 100 files | 11.1 / 14.3 | 197.3 / 218.3 | 541.9 / 630.2 | 12.0 / 13.7 |
| Open a folder with 10,000 files | 11.6 / 13.9 | 233.6 / 263.0 | 437.9 / 485.5 | 24.5 / 30.7 |
| Open a folder with 50,000 files | 11.6 / 15.9 | 434.2 / 474.7 | 433.6 / 476.5 | 75.8 / 84.3 |

Across the **96 measured actions** per app, the recorded waits added up to **1.61 s** for indexed JFFI, **41.51 s** for File Explorer and **43.09 s** for Files. These sums count only the timed parts of 24 searches and 72 folder opens. Your mix of actions will vary.

For the unindexed control, launch JFFI with `--benchmark-folder` pointing to a separate empty directory. Use F4 to navigate to the test parent outside that index. Repeat the same sequence of 72 opens after warming up all three sizes. The control ran separately and its timings are in `daily.unindexed_ms`, aligned with the folder rows in each round. Filename search in JFFI needs a search index.

### Search as you type

Use the [generated search tree](#prepare-a-test-folder) in a local directory covered by Windows Search. Launch `jffi.exe --benchmark-folder $fixture` for a disposable index containing only that tree. Open the same folder in both other apps. Verify Windows Search coverage before collecting samples.

Start in the root with an empty, focused search field. Send the entire lowercase word in one burst of key-down and key-up messages. Let each app search automatically without pressing Enter. Check all eight expected suffixes, `-01.txt` through `-08.txt`. We checked the main result lists in JFFI and File Explorer and the **suggestions** in Files. A full results page in Files or a manually submitted search is a different interaction. App-specific delays before the automatic search starts count toward the time.

### Open a folder

Create the [navigation fixture](windows_folders.py) separately on the same local NTFS drive. Use a new directory for the files. The test writes 60,100 small text files.

```powershell
$folders = Join-Path $env:TEMP ("JFFI-Navigation-" + [guid]::NewGuid())
python docs/benchmarks/windows_folders.py $folders
.\gpui\target\release\jffi.exe --benchmark-folder $folders
```

Open the same parent in File Explorer and Files. Use the details list sorted by name ascending. Select one of the three subfolders with Home and the arrow keys. Start timing with Enter. Look for the first eight filenames in the list, numbered `00001` to `00008`. Wait for the view to settle, go back to the parent and select the next folder. The test measures when the list becomes readable. Loading remaining rows, thumbnails and metadata can take longer. The JFFI index is ready before timing and the other apps use their normal folder views.

### Timing and verification

1. Keep all three test windows open and restored at the same size. We used background windows with 1,236 × 893 captured pixels and sent messages directly to each test window’s focused control. Windows Graphics Capture observed one window at a time through `windows-capture` 2.0.1. We enabled secondary windows to include suggestions and excluded the cursor. No desktop screenshots or accessibility queries were needed in the timed path.
2. Warm up each query and folder in each app. Check the names visually. Save a reference strip for each of the eight labels, excluding icons, dates, selection borders and the search field. Capture a baseline frame before each action. Start the high-resolution timer immediately before posting the first key (`WM_KEYDOWN`, followed by `WM_KEYUP`). Timestamp each callback on entry with the same clock (`time.perf_counter_ns()`).
3. Rotate the first app each round. We measured searches and folder opens in separate sessions. Each of three rounds used the same shuffled query order for all apps and eight blocks of the three folder sizes. Adjacent opens within a round always change folders. The [data](windows-release.json) records the trial order under `daily.rounds`. In each row, the first value is the word or folder size. The remaining times follow `daily.apps`, regardless of run order.
4. The [offline check](windows_visible.py) subtracts each strip’s mean brightness, then matches it to the most similar reference label. All eight labels must be distinct, reach 0.99 normalized correlation and retain at least 65% of the reference contrast. The order can change. Reject an already complete baseline or a final frame that fails the check. Report the first matching callback. We compared images after the timed action. Lowering the threshold to 0.95 returned the same first matching frame in all 360 trials, including the unindexed control.
5. The median averages the two middle values. The 95th percentile is the 23rd sorted value out of 24. Every bar uses the same linear scale from zero. The chart compares unrounded medians against File Explorer. These measurements include application delays, rendering and capture overhead. They can miss frames between callbacks and do not measure physical monitor latency.

To replay the label check on your own captures, use NumPy and save a `.npz` per action. Store `ns` as signed nanoseconds relative to the action and `samples` as 8-bit green-channel crops shaped `(frames, 8, 24, width)`. Use the same positions and width for a task and its warm-up. The last warm-up frame supplies the verified labels. Only timings and workload descriptions are published. At our window size the label crops used the following pixel offsets from the top left. Recheck them when the DPI, theme or layout changes.

| View | Left | First row center | Width | Row spacing |
| --- | ---: | ---: | ---: | ---: |
| JFFI search | 233 | 130 | 148 | 32 |
| Explorer search | 356 | 158 | 160 | 48 |
| Files suggestions | 202 | 152 | 152 | 40 |
| JFFI folder | 233 | 130 | 214 | 32 |
| Explorer folder | 307 | 180 | 228 | 28 |
| Files folder | 317 | 206 | 222 | 36 |

```powershell
python docs/benchmarks/windows_visible.py warmup.npz trial1.npz trial2.npz
```

## Testing the new NTFS scanner

For a separate MFT measurement, use an elevated PowerShell window and omit `--reindex`. The app normally runs with standard permissions.

From the repository root in PowerShell, save each run outside the checkout. The command creates a temporary database and removes it after the scan. Use the same drive, account permissions and power settings for both builds.

```powershell
python jffi.py build
python docs/benchmarks/windows.py drive C:\ --reindex > "$env:TEMP\jffi-drive.json"
```

- **Identify the scanner.** Check `scanner`, `mft_entries` and `directory_entries`. If Windows denies volume access, the directory scanner works with ordinary permissions. A directory-only run measures the fallback. Keep those results separate from MFT runs.
- **Check the first results.** `prepare_ms` covers scanner setup. `first_batch_ms` measures from launching the process until the first progress message after 128 rows become searchable. Small scans and reindexes may omit it. The total includes closing the database. Compare counts, skips and peak working set as well as elapsed time.
- **Measure search separately.** [Search a saved drive index](#searching-a-saved-drive-index) for comparable warm reads. When using `windows_drive.py --before`, the older engine creates the index for both readers. That mode does not time the new scanner.
- **Check recovery in a separate profile.** After a whole-drive scan, pause sync, create a file in a disposable folder, rename a second file and delete a third. Resume sync and verify all three results. Check that the [worker](../development.md#windows-change-journal) catches up from its saved position when the journal is available and checks the drive if history is missing. This is separate from the scan timer.

### Repeat the Mac first-page test on Windows

To compare two readers using the [same 16 search terms as the Mac](README.md#first-page-across-the-index), put the earlier engine in a separate folder and substitute its path below. Both engines must support the saved database schema. Connect all indexed drives and allow space for a temporary copy of the database.

```powershell
python docs/benchmarks/first_page.py --before C:\previous\jffi-engine.exe --after gpui\target\release\jffi-engine.exe --database "$env:USERPROFILE\JFFI\index.sqlite" > "$env:TEMP\jffi-first-page.json"
```

Check `results_per_query` before comparing timings. A page with fewer than 101 matches measures a different workload. The script stops if a term has no matches, the two engines disagree or the independent ranking check fails. For a test with generated files, use the [Windows drive fixture](#searching-a-saved-drive-index).

## Reading the graphs

The [everyday chart](daily-overview.svg) measures app windows. The [combined search chart](search-overview.svg) compares filename lookups, how quickly new files become searchable and Mac file coverage. Each panel has its own scale starting at zero. The [earlier screenshot checks](details.md#windows-benchmarks) are separate from these results.

The [filename comparison](windows-search.svg) uses the drive index and the faster of the two measured Windows Search queries, the token prefix. Each bar starts at zero. Both columns use the same millisecond scale. The median is the middle result. The 95th percentile is the time by which 95% of requests finished.

The [JFFI updates](windows-improvements.svg) compare one task per row. The scanner, folder view and reader changed at different times, so each row uses the builds measured for that task.

| Task | Earlier | Updated | What we timed |
| --- | --- | --- | --- |
| [Index the drive](#drive-scans) | `c6981ca` | `2072f30` | Three fresh databases per build, process launch to exit |
| [Reindex the drive](#current-drive-results) | `627e619` | `2072f30` | Three more walks per build, each immediately after a fresh scan |
| [Show eight new files](#time-from-a-directory-change-to-paint) | `93a0e45` | `8505879` | 36 batches per build, last file closed to the app preparing the new frame |
| [Read 8,192 filenames](#reading-large-folders) | `b3b4899` | `35f9485` | 48 passes per build, total request time across 82 pages per pass |

For each percentage, we divide the difference in elapsed time by the reference time before rounding. For example, the fresh scan saved 75.685 seconds out of 127.923, or **59%**. The build comparison shows the percentage of the earlier median saved on a scale from zero to 100%. The query comparison uses Windows Search as the reference for each percentile separately.

## Prepare a test folder

[Build the release app](../../README.md#development-setup) and run these commands from the repository root in 64-bit PowerShell. Use Python 3.10 or later. The readers use the .NET Framework compiler bundled with Windows and the Windows Search OLE DB provider. Choose a **local** folder covered by Windows Search. Replace `$parent` if Documents is redirected or synced to the cloud.

```powershell
$parent = [Environment]::GetFolderPath('MyDocuments')
$fixture = Join-Path $parent ("JFFI-Measurements-" + [guid]::NewGuid())
python docs/benchmarks/windows.py fixture $fixture
python docs/benchmarks/windows.py search $fixture
```

[The generator](windows_fixture.py) requires a new directory. Each of eight subfolders has 1,024 small text files. Every search term matches one filename per subfolder with suffixes `-01` through `-08`. Eight extra files and a `.gitignore` bring the total to 8,201 files in 13 directories. The scripts use temporary databases and write measurements to standard output. The fixture stays in place for the app and drive tests. Remove it after closing the test windows.

## What appeared on screen

```powershell
.\gpui\target\release\jffi.exe --benchmark-folder $fixture
```

Open the same folder separately in File Explorer and Files. The scripts leave these apps under your control. JFFI opens with a temporary profile containing only this indexed folder and sync paused. File operations still affect the real test files. Leave Windows Search running and wait until the reader checks pass.

1. Work with one foreground app at a time. Start in the generated folder and make room for eight visible names. Use **Ctrl+F** and search for `ambercedar` to warm up. JFFI searches its single indexed location. The other apps search from the open folder.
2. Select the search text with **Ctrl+A**. Start the clock immediately before entering the next word in one input action. Leave the automatic search active without pressing Enter. Let each query settle before moving on.
3. Use `cobaltbay`, `emberline`, `ivorypine`, `mapleleap`, `quartzsun`, `riverstone`, `velvetmoon`, then `ambercedar`. Check the distinct filenames in the result lists in JFFI and File Explorer and in the suggestions popup in Files. Ignore the input field, recent searches and duplicate names.
4. In a separate pass, repeat the same sequence and request **one** screenshot per query. Alternate 300 ms and 900 ms from the start of input. Log both ends of each capture. In [the data](windows.json), `visual` gives the requested delay, input duration, capture interval and the number of current matches. Each column covers four different words.

| App | Requested at 300 ms | Requested at 900 ms | Settled in the first pass |
| --- | --- | --- | --- |
| JFFI | 4 complete | 4 complete | 8 of 8 queries |
| Files 4.4 | 1 complete, 2 changing, 1 previous | 4 complete | 8 of 8 queries |
| File Explorer | 4 previous | 4 complete | 8 of 8 queries |

A complete capture showed all eight current names. In two early Files captures, the window image showed the previous names and the separately captured popup showed all eight new ones. The half-filled marks preserve both observations. The early requests started 300–315 ms after input began and finished 362–768 ms after it began. The later requests started at 900–914 ms and finished at 959–1,397 ms. Capture times vary by app. These small samples cannot establish the exact time of the first frame or a general speed ratio.

**Coverage.** Search for `foxprobe`. In Files, also press Enter to check the full results. Each app found two files directly under `Coverage`, two in `Projects\Spring`, two in a folder with the Windows Hidden attribute and two in `Exports`. A local `.gitignore` lists `Exports/`. There is no Git repository in the fixture. The five readers also returned all eight paths.

## From search box to results

How quickly does JFFI prepare the next frame after the search text changes? We ran the [release app at `609ac5a`](../../gpui/src/benchmark/input.rs) on the same PC and the same 8,201-file workload on 17 December 2026. A [separate measurement](#what-appeared-on-screen) uses Windows accessibility to read results from all three apps.

| Search box edits | Median | 95th percentile | Slowest | Under 10 ms |
| ---: | ---: | ---: | ---: | ---: |
| 240 | 4.65 ms | 7.50 ms | 29.94 ms | 236 |

Use the [generated test folder](#prepare-a-test-folder) and keep each of the three windows in the foreground until it closes.

```powershell
python docs/benchmarks/windows.py input $fixture
```

The script checks every test file before starting. Each window uses its own temporary index of 8,201 files and 13 folders, with sync paused. It warms up each of the eight words once, then repeats the sequence ten times. Each [row of samples](windows-input.json) contains eight timings in milliseconds, one per word in `columns`. We pooled the three runs and used the middle pair for the median and the 228th sorted value for the 95th percentile.

Current builds also run an untimed check after the last edit. They search for `Document ext:txt`, load the next page and wait for the footer to report all 8,064 matching files. They then jump to the last and first matches and verify the selected filenames. These checks leave the measured sequence unchanged.

The clock starts immediately before the app replaces the entire text in the focused search box in one edit. The normal change event triggers an asynchronous search. A marker at the end of the GPUI scene records the time of the first paint with the new term and all eight correct relative paths. An incomplete list, a duplicate or a stale result cannot finish the sample. The app reads that timestamp later, so the gap between probes adds no time to the measurement.

This includes the search, layout and CPU work to prepare the frame. It excludes physical keystrokes, Windows accessibility queries, GPU presentation and monitor refresh. Only JFFI exposes this marker. The times in the cross-app chart use the same external check for each app.

### Two edits in quick succession

Use the same fixture to measure a search that replaces a pending edit. The app enters the first letter, checks that the search is still pending, then replaces it with the complete word. The timer starts with that second edit and stops at the same correct CPU paint as the single-edit test. This measures two queued change events. The first query may still be waiting for dispatch when the second arrives.

```powershell
python docs/benchmarks/windows.py input-burst $fixture
```

The report includes `"mode": "input-burst"`. Keep these samples separate from single edits.

## Filename queries

The standalone `search` command above runs four readers. To include JFFI’s whole-drive index, run the following command twice on the drive containing the fixture. Each invocation creates a temporary database, scans and reindexes the drive, performs the queries and removes the database on exit. Allow several GiB of working space.

```powershell
$drive = [IO.Path]::GetPathRoot($fixture)
python docs/benchmarks/windows.py drive $drive --reindex --search-in $fixture
```

The previous comparison used `43a2a00` and [two earlier runs on 17 December](windows-queries.json). We measured the same subtree with five methods after each reindex. Each method returned the same eight paths for every term. The JFFI drive search is a substring search scoped to the parent folder. The graph uses the faster Windows Search query, a token prefix.

| Reader | Median | 95th percentile |
| --- | ---: | ---: |
| JFFI, drive index | 0.95 ms | 1.40 ms |
| Windows Search, prefix | 6.06 ms | 6.79 ms |
| Direct folder walk | 13.33 ms | 15.24 ms |
| Windows Search, substring | 108.27 ms | 119.95 ms |
| JFFI, folder index | 0.58 ms | 0.82 ms |

The median difference of 5.11 ms is **84% of the Windows Search median**. The app observations come from an earlier build and measure a separate task. We have no equivalent Windows Search API timing for the unscoped [whole-drive queries](#searching-a-saved-drive-index).

| Run | Entries after scan | First scan | Entries after reindex | Reindex |
| --- | ---: | ---: | ---: | ---: |
| 1 | 2,103,956 | 48.676 s | 2,103,957 | 13.052 s |
| 2 | 2,103,959 | 52.402 s | 2,103,957 | 13.072 s |

### Earlier Windows searches

The [earlier graph](windows-search.svg) uses `2072f30`. Runs 1 and 3 of the [drive test](#drive-scans) each measured 80 queries per reader after a fresh scan and a reindex. The folder scope covered the same generated tree across builds.

| Reader | Query in the same subtree | Median | 95th percentile |
| --- | --- | ---: | ---: |
| JFFI, drive index | Filename substring scoped by parent ID in an index of 2.11 million entries | 3.23 ms | 6.63 ms |
| Windows Search, prefix | `CONTAINS` with a filename token prefix | 5.03 ms | 5.66 ms |
| Direct folder walk | Recursive `Directory.EnumerateFiles` with a wildcard | 13.07 ms | 14.97 ms |
| Windows Search, substring | `System.FileName LIKE '%term%'` | 104.70 ms | 121.27 ms |
| JFFI, folder index | Filename substring in a fresh 8,214-entry index | 0.76 ms | 1.05 ms |

For comparison, we also ran the same queries immediately after initial indexing in two earlier releases. Each pair of columns covers 160 requests per reader. The Windows Search service and direct walk also varied between runs.

| Reader | `c6981ca` median | 95th percentile | `120528f` median | 95th percentile |
| --- | ---: | ---: | ---: | ---: |
| JFFI, drive index | 3.23 ms | 8.03 ms | 3.04 ms | 7.19 ms |
| Windows Search, prefix | 5.20 ms | 6.25 ms | 5.09 ms | 5.99 ms |
| Direct folder walk | 14.66 ms | 20.07 ms | 13.05 ms | 14.47 ms |
| Windows Search, substring | 106.53 ms | 124.29 ms | 104.25 ms | 121.54 ms |
| JFFI, folder index | 0.87 ms | 1.45 ms | 0.83 ms | 1.23 ms |

The first release with concurrent reindexing (`627e619`) measured the queries after the second walk. It used the previous Windows directory format.

| Reader | Median | 95th percentile |
| --- | ---: | ---: |
| JFFI, drive index | 3.29 ms | 7.08 ms |
| Windows Search, prefix | 5.07 ms | 5.82 ms |
| Direct folder walk | 13.16 ms | 14.39 ms |
| Windows Search, substring | 109.84 ms | 126.39 ms |
| JFFI, folder index | 0.76 ms | 0.99 ms |

Both Windows Search queries use [the system index](WindowsReader.cs) with a folder scope. Token prefixes and substrings can match different filenames in general. Here, all eight search terms start a token and all five readers returned the same eight absolute paths for each query. Windows Search API timing alone cannot predict when either app will display results.

[The harness](windows.py) verifies the directory structure, hidden attribute and file contents, then checks Windows Search coverage. It keeps the reader processes and database connections open. Each run shuffles term and reader order with seed 926, warms up once per term and measures ten rounds. We pooled both runs for **160 samples per reader**. The first column holds the term. The remaining columns follow the reader names in `columns`. The current runs are under `search` in [windows-release.json](windows-release.json). The `43a2a00` runs remain in [windows-queries.json](windows-queries.json). The four earlier sets in [windows.json](windows.json) are under `search`, `windows_update.journal_search`, `windows_update.search` and `directory_info.search` in chronological order.

Timing starts before encoding the request and ends after reading, decoding and sorting every returned path. The path comparison follows timing. The indexed readers request up to 101 rows to detect more than 100 matches. Any missing, extra or duplicate path fails the run. The median averages the middle pair and the 95th percentile uses the 152nd sorted value. Startup, index preparation, text entry and window rendering are outside this measurement.

## New files

```powershell
python docs/benchmarks/windows_changes.py sync $parent
```

[The sync test](windows_changes.py) makes an empty folder under the selected parent and a separate temporary JFFI profile. It starts a worker restricted to that folder, verifies both readers with a warm-up batch and then writes four batches of eight files, 16 seconds apart. Each batch stays for 12 seconds. The worker exits and the test folder is removed when the run finishes.

The clock starts when the last file closes. Independent readers poll JFFI and Windows Search every 250 ms until each returns all eight expected paths. The elapsed time includes waiting for a poll and reading the response. A timeout is recorded as `null`.

We repeated this test three times at `4193a2f`. The [comparison graph](search-overview.svg) uses the median **first successful check** across all 12 batches. This includes up to one polling interval of waiting before a check, plus the time to read the response. A result near 250 ms means the files were available at the first scheduled retry. The index may have updated earlier.

| Run | JFFI, four batches (ms) | Windows Search prefix, four batches (ms) |
| --- | ---: | ---: |
| 1 | 251 · 251 · 251 · 251 | 756 · 1,010 · 756 · 255 |
| 2 | 251 · 251 · 251 · 251 | 505 · 255 · 255 · 1,005 |
| 3 | 251 · 251 · 251 · 251 | 755 · 756 · 1,006 · 1,006 |
| **Median** | **251 ms** | **756 ms** |

[All 12 pairs](windows-release.json) are under `new_files`. These are measurements on temporary test folders. A full drive or a busy sync worker can give different results.

### Earlier new-file checks

| Batch | JFFI | Windows Search prefix |
| --- | ---: | ---: |
| 1 | 0.752 s | 1.007 s |
| 2 | 0.251 s | 0.255 s |
| 3 | 0.501 s | 0.256 s |
| 4 | 1.002 s | 0.756 s |
| **Median** | **0.627 s** | **0.506 s** |

The difference between medians was smaller than the polling interval. The test measures when new files become searchable. An open folder can pick up changes independently.

### Reading an open folder

```powershell
$live = New-Item -ItemType Directory -Path (Join-Path $parent ("JFFI-Live-" + [guid]::NewGuid()))
python docs/benchmarks/windows_changes.py refresh $live.FullName 1
```

Open the empty sibling folder in the app before the `refresh` command runs. In JFFI use **Ctrl+L** from the test window so the folder is outside its index. Run batches 1 through 4 separately in each app. The command waits five seconds, writes eight files, reports the Unix timestamp in milliseconds when the last file closed and removes the unchanged test files after six seconds. Use `--at-ms` to schedule a specific start. Wait for the empty view between batches. Remove the empty folder when finished.

**Accessibility observations.** We recorded when Windows UI Automation returned all eight distinct names during the first search pass and during folder refresh. Each `steps` record contains the start and end times of a read in milliseconds and either a partial count or `true` for all eight names. Search times are relative to the start of input. Refresh times are relative to file closure, so checks before creation can be negative. We repeated one JFFI refresh check whose entire observation window ended before the files were created.

| Median end of first complete read | JFFI | Files 4.4 | File Explorer |
| --- | ---: | ---: | ---: |
| Search, eight queries | 173.7 ms | 740.0 ms | 1,320.7 ms |
| Open folder, four batches | 781.0 ms | 801.5 ms | 1,960.0 ms |

The observer requested pauses of 20, 45, 95, 215 and 450 ms between search reads. The folder checks used a repeating sequence of reads with 20, 50, 100, 170 and 300 ms pauses. Reading an accessibility tree can itself take hundreds of milliseconds. Visible rows may precede the accessibility response, and the apps expose different controls. The current [everyday chart](#everyday-tasks-in-windows) uses window captures instead. The gaps include differences in the cost of reading each app. We cannot infer a ratio of time to first visible results from these measurements.

### Visible changes in an open folder

For this pass we used the updated JFFI release at `8505879`. We repeated the four batches above with each app in the foreground, starting with JFFI, then Files and File Explorer. Every batch started with an empty view. We kept each app’s window size. The captures measured 1,122 × 718 pixels for JFFI, 1,906 × 1,016 for Files and 1,364 × 905 for File Explorer. Eight rows fit in every window.

Request three window captures per batch at 200, 850 and 2,150 ms after the scheduled write. Count distinct new names in the listing. Ignore tooltips and the item count in the footer, which can lag behind the rows. The `folder_visual` section of [windows.json](windows.json) records the counts and each capture’s start and end relative to the **actual close of the last file**. The four numbers in each cell follow batch order.

| App | Requested at 200 ms | Requested at 850 ms | Requested at 2,150 ms |
| --- | --- | --- | --- |
| JFFI | 8, 8, 8, 8 | 8, 8, 8, 8 | 8, 8, 8, 8 |
| Files 4.4 | 1, 8, 1, 8 | 8, 8, 8, 8 | 8, 8, 8, 8 |
| File Explorer | 0, 0, 0, 0 | 0, 0, 0, 0 | 8, 8, 8, 8 |

Early captures began at 196–212 ms. The two marked Files captures ran from 211 to 784 ms and from 201 to 821 ms. The other ten finished at 279–333 ms. Middle captures began at 848–863 ms and ended at 910–946 ms. Last captures began at 2,148–2,162 ms and ended at 2,209–2,271 ms. A capture shows the state at some point in its interval. The first appearance of a name can be earlier.

## Time from a directory change to paint

The first accessibility pass used `c6981ca`, before both changes to JFFI’s Windows folder view. The open-folder screenshot pass used `8505879`, which includes both. For the timing comparison we instrumented the same point in the GPUI scene in three builds. It measures the app’s response to changes in an open, unindexed folder. The earlier accessibility reads and the separate search visibility test use different endpoints.

Build each revision in release mode. The three historical builds below use `python phlr.py build`. Keep each original executable and its matching engine together in a separate directory. For current builds, use `python jffi.py build` and keep `jffi.exe` beside `jffi-engine.exe`. The following example assumes the three directories are named after the revisions. Use only builds supporting [`--benchmark-live`](../development.md#measuring-live-folder-refresh).

```powershell
python docs/benchmarks/windows_changes.py live .\93a0e45\phlr.exe .\98171f8\phlr.exe .\8505879\phlr.exe
```

The runner launches one visible window at a time with a fresh temporary profile. Leave it visible and untouched. The app opens an empty folder in Details view and creates and removes batches of eight files. Every run includes a warm-up pair and 12 measured pairs. The delay before each action varies from 200 to 566 ms to sample 12 positions across the original 400 ms polling cycle.

The timer starts just after the last file closes or the last removal completes. It ends at the GPUI paint marker for the first successful listing with all eight expected names in order or the first empty listing after removal. The normal watcher drives the redraw. No synthetic frames are requested. The metric includes the directory read and CPU scene build and excludes GPU presentation.

| Release build | Median add | 95th percentile add | Median remove | 95th percentile remove |
| --- | ---: | ---: | ---: | ---: |
| `93a0e45` · Timer every 400 ms | 241.7 ms | 424.1 ms | 238.5 ms | 408.7 ms |
| `98171f8` · Windows notifications | 65.2 ms | 68.4 ms | 66.6 ms | 69.0 ms |
| `8505879` · Notifications and reader reuse | 31.7 ms | 34.1 ms | 32.1 ms | 34.9 ms |

Three rounds rotated the build order so each build went first, second and third once. Each column pools 36 observations. The median averages the 18th and 19th sorted times. The 95th percentile is the 35th. The `live` section of [windows.json](windows.json) lists runs in execution order and identifies builds by their one-based position in `revisions`.

The notification-based watcher groups events for 16 ms after a quiet period. The last build also reuses a running engine process in the pane. These results cover small batches in an otherwise empty local folder. A continuously changing folder uses a longer delay to limit repeated work.

## Indexed folder refresh

On 17 December we timed how quickly an open indexed folder caught up with files created or removed outside the index. The earlier build checked for committed changes every two seconds. The updated build shares one revision watcher across windows and collects Windows notifications while the index writer is busy.

| Release build | Median add | 95th percentile add | Median remove | 95th percentile remove |
| --- | ---: | ---: | ---: | ---: |
| `d855fa0` · Periodic checks | 1,028.5 ms | 1,949.1 ms | 1,045.1 ms | 1,961.5 ms |
| `bd72349` · Notifications | 47.2 ms | 49.2 ms | 34.1 ms | 65.7 ms |

Build these two pre-rename revisions with `python phlr.py build` and keep each executable beside its matching engine in a separate directory. Leave the benchmark window active until it closes.

```powershell
python docs/benchmarks/windows_changes.py indexed .\d855fa0\phlr.exe .\bd72349\phlr.exe
```

Each run opens an empty folder in a temporary profile with its own sync worker. After startup recovery and one warm-up pair, the app writes eight files, waits for all eight names to appear and removes them. It repeats this 12 times with delays from 200 to 2,033 ms to sample different points in the polling cycle. Two rounds reverse the build order. Each column pools 24 observations per build. The median averages the 12th and 13th sorted times and the 95th percentile is the 23rd.

The timer starts when the last file closes or the last removal completes. It includes the SQLite commit, detection of that change, the new listing and the first CPU paint of the correct rows. It excludes GPU presentation. These small, isolated batches leave the worker idle between changes. Sustained writes can take longer. [Raw timings](windows-sync.json) · [Worker and timing details](../development.md#measuring-indexed-folder-refresh)

## Reading large folders

We reran the [Windows reader test](../../gpui/src/benchmark/readers.rs) at `4193a2f`. These are **data reads**. They exclude input, drawing the window and time spent choosing the folder. Each cell is the median of 24 operations in milliseconds after one warm-up.

| Layout | First page | All indexed | All live | Direct list | Indexed size | Walk size |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 16 files | 0.048 | 0.042 | 0.122 | 0.075 | 0.054 | 0.066 |
| 8,192 files | 0.132 | 13.142 | 13.109 | 5.793 | 0.079 | 3.278 |
| 64 × 128 files | 0.109 | 0.089 | 2.635 | 0.118 | 0.072 | 6.911 |

For 8,192 files the first request with a fresh reader took **1.74 ms** at the median. Reading all 82 pages took **29.01 ms** at the median and **31.90 ms** at the 95th percentile. A warm reader can reuse the sort order. The direct list retrieved all metadata faster than either complete JFFI listing in the flat folder. The first page in JFFI needed only 101 rows. [Raw timings](windows-release.json) are under `folder_reads` in microseconds.

### Earlier reader comparison

We compared the release engines at `b3b4899` and `35f9485` with the same [Windows reader test](../../gpui/src/benchmark/readers.rs). The changed engine remembers the natural filename order for one unfiltered folder per reader. It keeps at most 131,072 entry IDs (1 MiB) and checks the database version inside each read transaction. A commit invalidates the order. The first page in a new folder uses the existing query. No index rebuild is needed.

[Build each release](../../README.md#development-setup) and save its engine separately. Run the test from the current revision, which includes both phases as of `97595fa`. For each comparison run, set `JFFI_TEST_ENGINE` to the absolute path of the intended release engine. These commands use the locally built engine.

```powershell
Set-Location gpui
$env:JFFI_TEST_ENGINE = (Resolve-Path .\target\release\jffi-engine.exe).Path
cargo test --locked --release -- --ignored --exact benchmark::readers::windows_folder_reads --nocapture
```

The test creates disposable folders and indexes and prints a JSON record. Each file has a numbered name and a length cycling from 1 to 251 bytes. The two large layouts each contain 1,024,912 bytes. The small one holds 136 bytes. The test checks the name, position, kind and file length against a direct read. It checks both size totals against the lengths written. Indexing must report every item with zero skips.

### First pass through 82 pages

Each pass uses a fresh reader. It opens the index by listing the parent directory, then reads the 8,192 files inside the test folder. It requests 100 rows at a time plus one lookahead row, as when scrolling in the app. Timing starts at each Rust page request and ends after decoding the rows. It includes sorting and pipe traffic. It excludes process startup, row verification, drawing and gaps between pages. The OS cache stays warm.

| Engine | Page 1 | Page 2 | Page 3 | All 82 pages | 95th percentile total |
| --- | ---: | ---: | ---: | ---: | ---: |
| `b3b4899` | 1.82 ms | 1.84 ms | 1.85 ms | 263.51 ms | 275.67 ms |
| `35f9485` | 1.74 ms | 1.96 ms | 0.21 ms | 31.75 ms | 34.77 ms |

Each point in [the graph](windows-paging.svg) is the median for that page over 48 passes per build. For the totals we sum each pass first, then take the median and the 46th sorted value. The spikes on pages 2, 6, 11, 21 and 41 include the cost of building or extending the order. Page 41 took 3.80 ms after the change and 3.25 ms before it. This test assumes an unchanged index throughout each pass.

### Repeat reads and folder sizes

Each layout gets one untimed round, then 24 rounds of six operations. The starting operation rotates each round. The table gives median milliseconds over **96 observations per cell**. The first two columns of times are separate measurements even where the whole listing fits on one page.

| Layout | Engine | First page | All indexed | All live | Direct list | Indexed size | Walk size |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 16 files | `b3b4899` | 0.184 | 0.176 | 0.141 | 0.088 | 0.067 | 0.078 |
| 16 files | `35f9485` | 0.176 | 0.169 | 0.139 | 0.087 | 0.064 | 0.071 |
| 8,192 files | `b3b4899` | 1.794 | 46.171 | 19.917 | 6.092 | 1.454 | 3.471 |
| 8,192 files | `35f9485` | 0.269 | 12.905 | 18.948 | 5.870 | 1.434 | 3.309 |
| 64 × 128 files | `b3b4899` | 0.334 | 0.310 | 2.534 | 0.117 | 1.361 | 6.407 |
| 64 × 128 files | `35f9485` | 0.325 | 0.292 | 2.470 | 0.118 | 1.320 | 6.279 |

- **First page** asks an existing reader for at most 101 rows. **All indexed** restores the listing in batches of up to 900 plus one lookahead. Both can reuse the order from the warm-up.
- **All live** uses a separate running JFFI pane reader to browse the directory without its index. **Direct list** uses Rust’s `read_dir`, metadata and the same natural name comparison. It skips file classification, engine communication and rendering. Direct listing was faster than restoring every indexed row in all three layouts.
- Listings cover immediate children only. The nested layout lists 64 subfolders. **Indexed size** and **Walk size** sum file lengths recursively, covering all 8,192 files in that layout. The [size graph](windows-sizes.svg) uses the later release. The direct Rust measurements are independent of File Explorer and Files.

In [the data](windows.json), `folders.runs` records execution order. Build 1 is the earlier engine and build 2 the later one. The order was 1–2–2–1, then 2–1–1–2. All eight runs include `samples_us`, grouped by layout, then round, then operation in `columns` order. The last four also include `pages_us`, one row per first pass and one value per page. Both arrays use microseconds.

### Scrolling through filtered and sorted results

Opening a folder and scrolling through it have different costs. In a folder with 49,152 files, the first 100 images took about **9 ms** in both builds. Reading 11 pages took **25 ms** in the later build, down from **113 ms**. Sorting 1,200 albums by their combined file sizes took **22 ms** across those pages, down from **202 ms**.

The table gives median **milliseconds** over eight passes per build on 17 December 2026. A is `bd72349` and B is `5dc946a`. The last column shows the reduction in median time for the whole pass, calculated before rounding. Each pass total is the sum of its 11 requests.

| View | Page 1 A | Page 1 B | Page 2 A | Page 2 B | 11 pages A | 11 pages B | Saved |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Folder by name | 8.24 | 8.33 | 8.58 | 9.86 | 40.20 | 31.89 | 21% |
| Folder by date | 10.61 | 10.58 | 10.59 | 14.73 | 133.38 | 26.91 | 80% |
| Images in folder | 9.71 | 9.45 | 9.09 | 13.75 | 113.19 | 24.53 | 78% |
| JPEGs by size | 9.95 | 10.00 | 9.85 | 13.21 | 121.29 | 24.80 | 80% |
| Albums by size | 20.07 | 19.99 | 18.81 | 0.14 | 201.83 | 21.54 | 89% |
| All JPEGs | 11.91 | 12.24 | 10.70 | 0.50 | 118.03 | 16.51 | 86% |
| All images | 9.35 | 9.31 | 7.75 | 0.46 | 89.36 | 13.29 | 85% |
| Search by name | 22.26 | 22.30 | 21.71 | 27.23 | 256.75 | 51.04 | 80% |
| Search by date | 24.23 | 24.03 | 23.84 | 27.44 | 280.15 | 53.30 | 81% |
| Search by relevance | 0.42 | 0.42 | 0.45 | 0.38 | 5.33 | 5.16 | 3% |

Page two can cost more. For example, sorting a search by name took an extra 5.5 ms on that page while the engine saved the order for later pages. With the default relevance ranking the two builds performed similarly. Changing the filters, sort or underlying index can invalidate the saved order.

The [benchmark](windows_pages.py) creates a disposable 110,354-entry index. One folder contains 36,864 JPEGs and 12,288 text files. The JPEG size sort includes files of at least 8,000 bytes. A second folder contains the albums, each with 50 files. Searches use `photo`. Dates and sizes sort in descending order, names in ascending order. The two global filters use an empty search term.

Each pass launches a fresh reader, warms it on the two top-level folders, then requests offsets 0 through 1,000 in steps of 100. The clock runs from writing each request through reading its full response, including one lookahead row. It excludes process startup, Python result decoding and rendering. We verified that the lookahead became the next page’s first row, that no entry repeated, and that every response matched across both builds. This measures a static synthetic index. See [displayed frames](#displayed-frames-while-scrolling) for scrolling in the app.

The [raw samples](windows-pages.json) use microseconds. The script runs both builds in each pair and balances which runs first. Save the two release engines as described [below](#compare-two-windows-engines), then run this from the repository root.

```powershell
python docs/benchmarks/windows_pages.py --before .\before\jffi-engine.exe --after .\after\jffi-engine.exe
```

## Compare two Windows engines

Use 64-bit CPython on Windows. Save a copy of the earlier release engine outside the checkout, then build the later one. To build just the engine, run `python -c "import jffi; print(jffi.build_engine(True))"` from the repository root. For a revision before the rename, substitute `phlr` for `jffi` in that command and use the original engine filename. Choose a stable folder outside the temporary database directory.

```powershell
$source = Join-Path $env:USERPROFILE ".cargo\registry\src"
python docs/benchmarks/compare.py --before .\before\jffi-engine.exe --after .\after\jffi-engine.exe --folder $source --rounds 6
```

[The comparison script](compare.py) alternates which build runs first. It scans into a fresh temporary database and immediately reindexes the same folder. It rejects skips, incorrect counts and any change in IDs, parents, names, types, lengths, dates or ordering by ID across the entire comparison. It prints aggregate numbers only. Leave the folder unchanged throughout the test. For a Cargo source cache, wait for dependency downloads to finish.

Timing covers launch through process exit. Result verification runs outside the timer. The Windows benchmark reads [peak working set](https://learn.microsoft.com/windows/win32/api/psapi/nf-psapi-getprocessmemoryinfo) and write counters from each child process. [WriteTransferCount](https://learn.microsoft.com/windows/win32/api/winnt/ns-winnt-io_counters) includes temporary files and pipes. Windows can cache or combine these requests, so their total cannot determine physical SSD traffic.

### Same folder, successive changes

We scanned a local Cargo source cache containing 77,802 entries with no skips. For each comparison we ran the command above once for six pairs or twice for twelve pairs. Each invocation checked that every index contained the same IDs and metadata. No file names or folder paths are saved in the results. The table gives medians. Peak memory is the engine process’s peak working set and writes are the total requested by the process during the initial scan.

| Change tested | Engine | First scan | Unchanged reindex | Scan peak | Reindex peak | Scan writes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Journal · 6 pairs | `d4b0d78` | 1,373.29 ms | 1,090.50 ms | 16.23 MiB | 12.55 MiB | 278.50 MiB |
| Journal | `120528f` | 1,115.48 ms | 1,095.11 ms | 16.09 MiB | 12.64 MiB | 84.55 MiB |
| Batches · 12 pairs | `d4b0d78` | 1,345.55 ms | 1,082.61 ms | 16.20 MiB | 12.55 MiB | 278.50 MiB |
| Batches | `06d7a0c` | 961.38 ms | 1,119.28 ms | 24.41 MiB | 12.66 MiB | 38.72 MiB |
| Reindex · 6 pairs | `06d7a0c` | 1,243.94 ms | 1,146.24 ms | 24.45 MiB | 12.66 MiB | 38.72 MiB |
| Reindex | `627e619` | 1,234.33 ms | 897.24 ms | 24.46 MiB | 14.42 MiB | 38.72 MiB |
| Combined · 12 pairs | `d4b0d78` | 1,424.13 ms | 1,149.42 ms | 16.09 MiB | 12.55 MiB | 278.50 MiB |
| Combined | `627e619` | 1,014.55 ms | 851.57 ms | 24.45 MiB | 14.41 MiB | 38.72 MiB |
| Current · 12 pairs | `d4b0d78` | 1,363.81 ms | 1,106.66 ms | 16.06 MiB | 12.55 MiB | 278.50 MiB |
| Current | `2072f30` | 944.56 ms | 816.60 ms | 24.41 MiB | 14.46 MiB | 38.72 MiB |

- **Journal** compares the original SQLite statement journal threshold with the higher Windows threshold. The change reduced write requests by about 194 MiB on this folder.
- **Batches** includes the journal change, a larger page cache and fewer commits when scanning a single folder. The first scan was faster but peak memory increased. In this set the unchanged reindex took about 37 ms longer at the median.
- **Reindex** compares that build with a version that also reads directories while SQLite checks existing rows. It kept the previous snapshot available until the entire walk committed. The updated build finished the reindex sooner in all six pairs.
- **Combined** measures all of the above together, using the previous Windows directory query.
- **Current** also includes the smaller Windows directory query. Each line in [the graph](windows-comparison.svg) joins two timings from the same round. The x-axis is shared. Each build started half of the rounds.

Compare the two rows within each group. Background activity varied between groups, especially during the initial scans. The first four groups are in `windows_update.comparisons` in [windows.json](windows.json), under `journal`, `batches`, `queue` and `combined`. The current pair of builds is in `directory_info.comparison`. Each position in the two sample arrays refers to the same pair. Times are in milliseconds, memory in MiB and write totals in bytes.

## Drive scans

```powershell
python docs/benchmarks/windows.py drive C:\
```

We timed `jffi-engine scan-drive` from process launch through exit with an empty database on the same drive each time. The script checks the reported count against the committed rows in SQLite before deleting the temporary database. The graph samples cumulative progress about every two seconds and includes the final count. The size is the main SQLite file after the scan.

### Earlier release

The first set used `c6981ca`. Run 1 preceded fixture creation. Runs 2 and 3 included the test folder and ran the five-reader comparison after the scan timer stopped.

| Run | Entries | Skipped | Time | Database |
| --- | ---: | ---: | ---: | ---: |
| 1 | 2,083,295 | 1,127 | 152.393 s | 688 MiB |
| 2 | 2,091,866 | 1,127 | 127.923 s | 693 MiB |
| 3 | 2,091,889 | 1,127 | 110.778 s | 694 MiB |

A separate diagnostic scan at `d4b0d78`, with the original 64 KiB SQLite statement journal threshold, took **127.440 s** for 2,103,820 entries, recorded 1,127 skips and produced a 693 MiB database. This extra scan is in `windows_update.reference`.

### Intermediate release

The second set used `120528f`, which raises the in-memory statement journal threshold to 128 KiB on Windows. The scanner can finish more inserts without writing a temporary journal to disk. This set used four directory readers. Runs 1 and 3 included the five-reader comparison after timing.

| Run | Entries | Skipped | Time | Database | Peak working set | Process writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,107,800 | 1,127 | 72.348 s | 699 MiB | 287 MiB | 2.81 GiB |
| 2 | 2,107,804 | 1,127 | 74.083 s | 698 MiB | 285 MiB | 2.78 GiB |
| 3 | 2,107,805 | 1,127 | 73.619 s | 699 MiB | 284 MiB | 2.79 GiB |

### Concurrent reindex with the previous directory format

The release at `627e619` also overlaps directory reads and SQLite writes during a full reindex. We ran three pairs. Each pair starts in an empty temporary database. The second walk reuses that database and keeps the previous snapshot available until one final commit. The drive was in use, so files could change between walks.

```powershell
python docs/benchmarks/windows.py drive $drive --reindex --search-in $fixture
```

Omit `--search-in $fixture` for the middle pair. Search starts after all scan timings and row checks. `--reindex` applies only to the disposable database created by this command.

**Fresh scan**

| Run | Entries | Skipped | Time | Database | Peak working set | Process writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,107,926 | 1,127 | 75.274 s | 699 MiB | 288 MiB | 2.81 GiB |
| 2 | 2,107,928 | 1,127 | 76.210 s | 698 MiB | 287 MiB | 2.78 GiB |
| 3 | 2,107,929 | 1,127 | 74.590 s | 698 MiB | 288 MiB | 2.78 GiB |

**Reindex of the same drive**

| Run | Entries | Skipped | Time | Database | Peak working set | Process writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,107,924 | 1,127 | 50.237 s | 699 MiB | 234 MiB | 21.24 MiB |
| 2 | 2,107,929 | 1,127 | 50.148 s | 698 MiB | 234 MiB | 19.21 MiB |
| 3 | 2,107,934 | 1,127 | 49.376 s | 698 MiB | 234 MiB | 19.27 MiB |

At `627e619` the median initial scan took **75.274 s**, followed by a median **50.148 s** for reindexing. Each repeated walk used four readers and committed once. The engine reported 1,127 skips per walk. A skipped directory can contain many entries.

Across the three reindexes, the SQLite writer spent a total of 42.7–43.6 seconds per run waiting for batches from the readers. This includes time blocked behind the filesystem and thread scheduling. The wait overlaps other work by the readers. The initial scans spent 28.4–31.6 seconds in SQLite commits. These times are already part of the measured totals.

### Current drive results

At `2072f30` the Windows reader requests [a smaller directory record](../development.md#windows-drive-indexing). The response contains long filenames, lengths, attributes and timestamps. It omits 8.3 aliases and extended attribute sizes. We repeated the three pairs and the same two sets of searches on this PC.

**Fresh scan**

| Run | Entries | Skipped | Time | Database | Peak working set | Process writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,108,054 | 1,127 | 52.238 s | 692 MiB | 287 MiB | 2.78 GiB |
| 2 | 2,108,052 | 1,127 | 55.562 s | 693 MiB | 288 MiB | 2.78 GiB |
| 3 | 2,108,053 | 1,127 | 51.108 s | 693 MiB | 287 MiB | 2.78 GiB |

**Reindex of the same drive**

| Run | Entries | Skipped | Time | Database | Peak working set | Process writes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 2,108,052 | 1,127 | 12.574 s | 692 MiB | 234 MiB | 18.76 MiB |
| 2 | 2,108,055 | 1,127 | 14.158 s | 693 MiB | 234 MiB | 18.56 MiB |
| 3 | 2,108,055 | 1,127 | 13.677 s | 693 MiB | 234 MiB | 18.78 MiB |

The [drive graph](windows-indexing.svg) compares the original group at `c6981ca` with these three pairs. Median initial indexing went from **127.923 s** to **52.238 s**. Reindexing took **13.677 s** at the median. All six walks used four readers and recorded 1,127 skips each. During the reindexes, the median time the writer spent waiting for batches went from **43.52 s** to **6.40 s**.

All groups used the directory scanner under standard permissions. None used direct NTFS MFT access. We left filesystem caches intact. The groups ran at different times with slightly different file counts, so the change in drive times cannot isolate the effect of any one optimization. The [paired folder tests](#compare-two-windows-engines) use fixed contents and alternate builds.

In [the data](windows.json), `scans` holds the earlier runs. `windows_update.journal_scans` holds the intermediate runs and `windows_update.scans` holds the previous three pairs. The current three pairs are in `directory_info.scans`. Each pair includes a `reindex` record. Process counters cover the whole child process. The graph samples the engine’s progress reports, which can precede the commit.

## Searching a saved drive index

On 17 December we ran the release at `96f10a2` on the same PC. The [scan and query samples](windows-drive.json) use a separate database on the local NVMe drive. This test measures searches across the **entire index** with no folder, drive, category or extension filter. The platform comparison above uses a narrower folder so that Windows Search and JFFI can return identical paths.

```powershell
python docs/benchmarks/windows_drive.py C:\
```

[The script](windows_drive.py) creates the same 8,201 test files in the system temporary directory. Remove any previous copy of that fixture before testing. Allow space for the index and its write-ahead log. The script removes its temporary files on exit. Only timings, counts and predefined terms appear in the report.

The directory scan committed **2,080,546** entries in **85.225 s**, recorded 1,127 skips and wrote a 689 MiB database. A skipped directory can contain more files. The [three previous scans](#current-drive-results), this scan and [two later ones](#filename-queries) used the same directory scanner. The median was 52.32 seconds across all six. Rates ranged from 23.1 to 41.0 seconds per million entries. Extrapolating each rate to five million gives 116–205 seconds. This rough estimate assumes a similar mix of files and folders, cache state and disk activity. It uses entry count, since indexing a filename does not require reading the file contents.

After the scan exited, two successive search processes opened the saved database. Each ran one warm-up and ten measured rounds of 16 terms in shuffled order (seed 926). Timing begins before encoding a request and ends after decoding the rows and sorting the returned paths. It excludes process startup, the initial warm-up, correctness checks and UI work. We did not clear the filesystem cache.

| Search across all indexed folders | Requests | Median | 95th percentile | Slowest |
| --- | ---: | ---: | ---: | ---: |
| Eight distinctive terms, eight paths each | 160 | 2.83 ms | 6.36 ms | 7.185 ms |
| Eight common terms, first 101 paths each | 160 | 1.75 ms | 2.25 ms | 2.633 ms |
| All 16 terms | 320 | 1.94 ms | 6.06 ms | 7.185 ms |

Every distinctive term had to return exactly its eight generated paths. For the common terms, a separate SQLite scan of every entry verified both the IDs and order of the first page. Common prefixes can fill that page before the engine needs to look for matches in the middle of names. Deeper pages, shorter terms, extra filters or a different sort order can take longer. The 8 ms figure describes these 320 warm requests only.

### Two releases on the same saved index

The [paired measurements](windows-queries.json) use the saved 2,080,546-entry snapshot above. We compared `96f10a2` and `43a2a00` after the original single-build run. Both search processes opened that same database at the start of each of two runs. For each of the 16 terms, one engine ran immediately after the other. We switched which went first every round. The script checked the ordered IDs and paths from both builds and applied the independent checks above. No queries were dropped.

| Search group | Build | Median | 95th percentile | Slowest |
| --- | --- | ---: | ---: | ---: |
| Distinctive terms | `96f10a2` | 2.77 ms | 6.43 ms | 7.170 ms |
| Distinctive terms | `43a2a00` | 0.69 ms | 1.12 ms | 1.286 ms |
| Common terms | `96f10a2` | 1.73 ms | 2.16 ms | 3.295 ms |
| Common terms | `43a2a00` | 1.70 ms | 2.22 ms | 2.678 ms |
| All 320 requests | `96f10a2` | 1.90 ms | 5.95 ms | 7.170 ms |
| All 320 requests | `43a2a00` | 1.32 ms | 2.09 ms | 2.678 ms |

The largest gain came from distinctive names. For a long query, JFFI can check two three-character fragments first and then verify the entire name against a small set of possible matches. It falls back to the full search if there are too many candidates. Common terms usually filled the page from the prefix index in both builds. Their 95th percentile rose by 0.06 ms.

To repeat, save the earlier release engine outside the checkout, build the newer release and run the following command. The script creates a fresh snapshot for the pair, so the file count and timings will vary. The `drive` section stores both sets of times in milliseconds, with one column per term.

```powershell
python docs/benchmarks/windows_drive.py C:\ --before "C:\bench\previous\jffi-engine.exe"
```

In a paired run, the earlier engine performs the scan. Both readers use the resulting database when their schema versions match. If the current engine needs a newer schema, it upgrades a temporary SQLite backup. This preserves the rows and entry IDs for both readers and leaves the original compatible with the earlier build. Allow space for a second copy in that case. The [page comparison](windows_pages.py) uses the same procedure. Backup and migration time are outside the search timer.

### Names with an extension filter

We tested queries such as `icon ext:png` on a separate saved index of **2,091,295 entries**. The first 32 requests asked for up to 101 results each. The next 32 used shorter and longer terms with either a size range at offset 100 or a modification date at offset 400. Each request ran ten times per build. [Queries and timings](windows-filtered.json)

| Requested page | Build | Requests | Median | 95th percentile | Slowest |
| --- | --- | ---: | ---: | ---: | ---: |
| First | `e00ebd9` | 320 | 1.11 ms | 6.11 ms | 10.63 ms |
| First | `6769f12` | 320 | 0.54 ms | 2.75 ms | 5.23 ms |
| Later, with bounds | `e00ebd9` | 320 | 4.26 ms | 147.74 ms | 394.35 ms |
| Later, with bounds | `6769f12` | 320 | 0.74 ms | 5.06 ms | 7.00 ms |
| All | `e00ebd9` | 640 | 1.96 ms | 34.21 ms | 394.35 ms |
| All | `6769f12` | 640 | 0.66 ms | 4.57 ms | 7.00 ms |

The new index groups each extension’s files in filename order. This lets the reader go straight to matching prefixes and skip earlier pages of prefixes before checking names that contain the term elsewhere. The median fell for **56 of 64** requests. The largest increase was 0.94 ms for `new ext:js` with a size range at offset 100. Upgrading a copy of the saved index increased its size from **691.25 MiB to 746.47 MiB**. The baseline drive scan recorded 1,131 skips.

[The script](windows_filtered.py) shuffles the requests each round and alternates the first engine. After one warm-up round, it times each encoded request from the pipe write through the complete JSON reply. It excludes decoding, app rendering and startup. We compared the entire reply from each pair and checked every ordered ID against a separate table scan. We kept empty results. The [unfiltered drive comparison](#two-releases-on-the-same-saved-index) includes extra work to construct and sort paths, so the two tests have different timing boundaries.

```powershell
python docs/benchmarks/windows_drive.py C:\ --before "C:\bench\previous\jffi-engine.exe" --filtered
```

## Displayed frames while scrolling

[The frame runner](windows_frames.py) launches the release app in a temporary profile with one visible benchmark window at a time. Pass the path to the [Intel PresentMon](https://github.com/GameTechDev/PresentMon) 2.6.0 console executable. The Windows account needs permission to trace frame presentation. Keep the benchmark window visible and leave it untouched.

```powershell
python docs/benchmarks/windows_frames.py "C:\Program Files\Intel\PresentMon\PresentMonConsoleApplication\PresentMon-2.6.0-x64.exe"
```

The current runner also records the distance scrolled, time spent fetching each batch and the largest number of rows requested by layout. The peak row count includes newly arrived rows just before the list releases distant ones. It measures entries in the list, excluding decoded thumbnails, temporary copies and the engine’s ID caches. The in-memory workload deliberately keeps all 10,000 rows as a control. Earlier captures only include frame and wheel counters.

We used `96f10a2` on an AMD Radeon RX 9070 XT driving a 2,560 × 1,440 display at 360 Hz. The JFFI viewport measured 1,120 × 716. Each workload used the same wheel animation as the [callback tests](#scrolling-in-jffi). We rotated the starting workload each round. No wheel steps stalled in the nine runs.

| Scrolling workload | Run 1 | Run 2 | Run 3 | Median displayed FPS |
| --- | ---: | ---: | ---: | ---: |
| 10,000 rows in memory | 277.3 | 282.3 | 274.8 | 277.3 |
| 3,000 files in one indexed folder | 281.8 | 281.0 | 273.5 | 281.0 |
| 3,000 search hits across 30 folders | 273.0 | 276.0 | 271.2 | 273.0 |

The runner targets only the benchmark process and checks for one DXGI swap chain. It removes dropped presents and uses PresentMon’s display timestamp (`TimeInSeconds + msUntilDisplayed / 1000`). Each rate counts displayed frames in a six-second window starting 1.5 seconds after the first captured present. The [samples](windows-drive.json) include one count per second and separate full-trace totals. GPUI callback counts cover a different eight-second interval. Refresh rate, window size, system load and hardware all affect the result.

## Scrolling in JFFI

At `c6981ca`, the [native scrolling tests](../development.md#measuring-scroll-performance) ran three times each in a 1,120 × 716 viewport, rotating which workload went first. They feed the wheel animation 210 pixels at 20 steps per second. Each run measures about eight seconds after a one-second warm-up. These are medians of the three per-run summaries.

| View | GPUI callbacks/s | 95th percentile callback interval | 95th percentile CPU scene build |
| --- | ---: | ---: | ---: |
| 10,000 rows in memory | 244.2 | 5.97 ms | 1.39 ms |
| 3,000 files in one indexed folder | 243.0 | 5.98 ms | 1.41 ms |
| 3,000 search hits across 30 folders | 242.8 | 6.00 ms | 1.51 ms |

Each paged run loaded 1,300 rows, including 12 additional pages. All nine runs reported zero stalled wheel steps. The CPU timer ends at the final paint marker. GPU submission and presentation happen later, so the callback rate does not measure displayed frames per second.

## Rebuild or check the graphs

```powershell
python docs/benchmarks/charts.py
python -m unittest discover -s docs/benchmarks
python docs/benchmarks/charts.py --check
```

[The generator](charts.py) reads [release timings](windows-release.json), [earlier Windows samples](windows.json) and [macOS samples](results.json). The tests also check the search box timings against the text. Update the reviewed data, graph captions and tables together. Keep local paths, drive identifiers and screenshots containing personal information out of published measurements.
