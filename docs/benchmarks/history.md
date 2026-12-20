# JFFI performance archive

[Latest Windows comparison](comparison.md) · [Back to JFFI](../../README.md)

## Benchmarks

The charts use the JFFI name for builds measured before the rename. The [Mac](README.md) and [Windows](windows.md) reports give the original build IDs, test conditions and timings.

### Everyday tasks on Windows

Going from 100 to 50,000 files changed the median time to see the first eight filenames by **0.48 ms** in indexed JFFI. The 100-file folder took **11.1 ms** and the folder with **500×** as many files took **11.6 ms**.

<picture>
  <source media="(max-width: 640px)" srcset="daily-overview-compact.svg">
  <img src="daily-overview.svg" width="864" alt="Median time to show eight filenames on Windows 11. For folders with 100, 10,000 and 50,000 files, indexed JFFI took 11.1, 11.6 and 11.6 ms. Without an index it took 12.0, 24.5 and 75.8 ms. File Explorer took 197.3, 233.6 and 434.2 ms. Files took 541.9, 437.9 and 433.6 ms. Filename search took 31.8 ms in indexed JFFI, 851.8 ms in Explorer and 375.3 ms for Files suggestions.">
</picture>

- **Opening a 50,000-file folder.** File Explorer took **434.2 ms** and Files took **433.6 ms**. Explorer took **37.5× as long** as indexed JFFI and **5.7× as long** as JFFI without an index (**75.8 ms**).
- **Searching by name.** In an 8,201-file folder, JFFI showed all eight matches in **31.8 ms**. Files suggestions took **375.3 ms** and File Explorer took **851.8 ms**, or **26.8× as long** as JFFI.

We ran 24 trials per task on one Windows 11 PC on 17 December 2026. All apps were open and warmed up. JFFI indexed only the test folders with sync paused. We also opened the folders without an index in a separate run. Timing started at the first keypress and stopped when a window capture showed all eight expected names. Other rows and thumbnails could load later. Ratios and differences use unrounded medians.

[Test method and app versions](windows.md#everyday-tasks-in-windows) · [Raw timings](windows-release.json)

<details>
<summary><strong>See all 24 filename searches per app</strong></summary>

The slowest JFFI search took **42.0 ms**. The fastest File Explorer search took **826.6 ms**. We sent each word in one burst and let the apps search automatically, so the timings include each app’s delay before it starts searching.

<picture>
  <source media="(max-width: 640px)" srcset="filename-search-compact.svg">
  <img src="filename-search.svg" width="864" alt="Time to show eight matches in 24 searches per app on Windows 11. Median and 95th percentile times were 31.8 and 39.0 ms for indexed JFFI, 375.3 and 396.4 ms for Files suggestions, and 851.8 and 869.5 ms for File Explorer.">
</picture>

We checked the main results in JFFI and File Explorer and the suggestions in Files. With 24 trials per app, the 95th percentile is the second-slowest search.

</details>

### How other tools compare

On Windows, we timed filename lookups in running search processes. On macOS, we started a new command for every search. Compare results **within each panel**.

<picture>
  <source media="(max-width: 640px)" srcset="search-overview-compact.svg">
  <img src="search-overview.svg" width="864" alt="Windows lookup medians were 0.96 ms for JFFI, 5.15 ms for Windows Search and 14.21 ms for a folder walk. The first successful check for eight new files took 251 ms for JFFI and 756 ms for Windows Search. Mac command medians were 12.7 ms for JFFI, 40.1 ms for Spotlight and 82.1 ms for fd. Mac file coverage was 8 of 8 for JFFI, 6 for Finder and 4 for Raycast.">
</picture>

- **Windows 11.** In an [8,201-file folder](windows.md#searching-the-saved-index), JFFI’s drive index returned the same eight paths as Windows Search’s prefix query in **81% less time** at the median. Each reader ran 160 searches.
- **Just saved a file?** We [checked every 250 ms](windows.md#new-files) after saving eight files. The first check that found all eight took **251 ms** in JFFI and **756 ms** in Windows Search at the median. Both indexes could have updated between checks.
- **macOS.** In [80 searches per command](README.md#filename-search) under `/System/Applications`, JFFI took **68% less time** than Spotlight via `mdfind` at the median. All four commands returned matching paths.
- **Finder and Raycast.** The [Mac coverage test](README.md#file-coverage) counts matches. Both apps omitted a hidden folder on that Mac. Raycast also omitted the folder listed in `.gitignore`. We have no timing for the Finder window.

### Indexing and searching on Windows

On this PC, JFFI indexed **2.12 million entries** in **53.7 s** at the median. Across 320 whole-drive searches, a lookup in the saved index took **1.30 ms** at the median, before drawing the results. Scrolling through 3,000 search results reached **269 FPS** on a 360 Hz display.

<picture>
  <source media="(max-width: 640px)" srcset="drive-overview-compact.svg">
  <img src="drive-overview.svg" width="864" alt="Three first scans took 53.4, 53.7 and 64.1 seconds. Reindexing took 15.4, 13.8 and 14.2 seconds. Whole-drive lookups took 1.30 ms at the median, 2.04 ms at the 95th percentile and 2.57 ms at the slowest. Median displayed frame rate was 269 FPS.">
</picture>

- **Setup.** The first 128 entries became searchable within 42 ms. Sync keeps the index up to date. A full reindex took **14.2 s** at the median. The [standard-permission scans](windows.md#drive-timing-and-coverage) reported 1,129 skips each.
- **Whole-drive search.** Each [warm query](windows.md#searching-the-saved-index) returned up to 101 paths. The 95th percentile was **2.04 ms**. Even the slowest lookup (**2.57 ms**) took less than one refresh interval on a 360 Hz display (2.78 ms). These timings exclude rendering.
- **Scrolling.** Across three runs per workload, the [3,000 search results](windows.md#drawing-results-and-scrolling) scrolled at a median **268.7 FPS**, within **1.2%** of the 10,000-row in-memory list (**271.8 FPS**). A folder with 3,000 indexed files reached **275.3 FPS**. The search list drew up to 19 rows at once and held at most 546 rows in memory. Loading another batch took **1.13 ms** at the median.
- **Access.** An earlier [elevated NTFS scan](windows.md#drive-timing-and-coverage) at `1e5f976` indexed 2,257,897 entries with 35 skips in **151.8 s**. It had wider access and is excluded from this graph.

<details>
<summary><strong>How quickly JFFI draws search results and folder changes</strong></summary>

With a folder open, JFFI prepared the first frame showing all eight new files in **47.2 ms** at the median for an indexed folder and **32.3 ms** for an unindexed folder. The indexed test includes writing changes to SQLite.

<picture>
  <source media="(max-width: 640px)" srcset="refresh-overview-compact.svg">
  <img src="refresh-overview.svg" width="864" alt="Median and 95th percentile times in milliseconds for eight files. Indexed additions took 47.2 and 51.8, removals 34.2 and 67.3. Unindexed additions took 32.3 and 35.0, removals 32.3 and 36.0.">
</picture>

In a separate [search box test](windows.md#drawing-results-and-scrolling), preparing the frame with all eight results took **4.05 ms** at the median over 240 edits. Both paint tests stop before GPU presentation. The [scrolling test](windows.md#displayed-frames-while-scrolling) counts displayed frames.

In the [earlier filename and extension filter test](windows.md#names-with-an-extension-filter), 640 requests took **0.66 ms** at the median.

</details>

<details>
<summary><strong>Mac benchmarks from 17 December 2026 on an Apple M5</strong></summary>

### Indexing on macOS

On an Apple M5, the first scan of the Command Line Tools SDKs (**102,504 entries**) fell from **5.89 s to 1.02 s**. For the system frameworks (**42,512 entries**), it fell from **2.21 s to 0.43 s**. Both builds indexed the same paths and metadata with zero skips.

<picture>
  <source media="(max-width: 640px)" srcset="mac-index-overview-compact.svg">
  <img src="mac-index-overview.svg" width="864" alt="SDK scans fell from 5.89 to 1.02 seconds. Frameworks fell from 2.21 to 0.43 seconds. Repeat scans fell from 0.81 to 0.51 seconds and from 0.38 to 0.27 seconds, respectively.">
</picture>

We compared the optimized engine with `c9a3085` on 17 December 2026. Each first scan started with an empty database. Median peak memory for that scan rose by **2.4 MiB** on the SDKs and **0.8 MiB** on the frameworks. An earlier build indexed 2.98 million entries in **3 min 44 s** on Macintosh HD. We haven’t repeated that whole-drive test with this build.

### Searching 3.15 million entries

With the index already open, both builds returned the first 101 matches in about **0.25 ms** at the median. We tried [16 searches](README.md#first-page-across-the-index), including `config` and `index.html`, 20 times each. The optimized engine returned **319 of 320 pages in under 1 ms**. An independent check confirmed the order and IDs for all 320 pages per build.

<picture>
  <source media="(max-width: 640px)" srcset="mac-first-overview-compact.svg">
  <img src="mac-first-overview.svg" width="864" alt="Common words took 0.28 ms before and 0.27 ms after at the median. Filename queries took 0.23 ms on both builds. The 95th percentiles moved from 0.44 to 0.47 ms and from 0.39 to 0.38 ms, respectively.">
</picture>

The timer stops when the search results arrive. Opening the index and drawing the results take additional time.

### Jumping to a page of search results

The largest search improvement came when skipping ahead. A search for `a` inside the home folder returned the page after 18,000 matches in **17.6 ms**, down from **833.4 ms** at the median. Both builds returned the same 101 results in the same order.

<picture>
  <source media="(max-width: 640px)" srcset="mac-pages-overview-compact.svg">
  <img src="mac-pages-overview.svg" width="864" alt="After 5,000 matches the median went from 12.4 to 11.0 ms and the 95th percentile from 13.8 to 12.7 ms. After 18,000 matches the median fell from 833.4 to 17.6 ms and the 95th percentile from 993.7 to 18.8 ms.">
</picture>

The gain depends on where matches fall in the index. The first page for `README` in the same folder took **0.71 ms** on both builds. [How we compared the builds](README.md#compare-two-builds)

<details>
<summary><strong>What happens after 100,000 matches?</strong></summary>

Across eight paired runs, the median time to fetch five consecutive pages fell from **9.42 s to 1.77 s**. Almost all of that time went into the first jump. The next four pages reused the sorted matches and took **0.33 ms per page** at the median. An index change clears that saved order.

<picture>
  <source media="(max-width: 640px)" srcset="mac-sequence-overview-compact.svg">
  <img src="mac-sequence-overview.svg" width="864" alt="The initial jump took 2.19 seconds before and 1.77 seconds after. The combined median for five different pages fell from 9.42 to 1.77 seconds.">
</picture>

[See the individual requests and test method](README.md#consecutive-pages)

</details>

</details>

[All graphs and previous builds](details.md) · [Mac measurements](macos-apfs.json) · [Windows tests](windows.md) · [macOS tests](README.md)
