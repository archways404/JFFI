# Benchmark results

[Back to JFFI](../../README.md#benchmarks) · [Windows](#windows-benchmarks) · [macOS](#macos-benchmarks) · [Reproduce the Windows tests](windows.md) · [Reproduce the Mac tests](README.md)

## Windows benchmarks

[Everyday tasks](history.md#everyday-tasks-on-windows) · [How we timed the windows](windows.md#everyday-tasks-in-windows) · [Scan, search and scrolling](history.md#indexing-and-searching-on-windows) · [Release measurements](windows-release.json)

The comparisons below preserve earlier builds and their original test conditions.

We searched 8,201 files and watched an open folder as eight new files arrived. **JFFI showed all eight names in every early screenshot** on this Windows 11 PC. All three apps showed all eight in the later checks.

We requested screenshots **300 ms** after typing and **200 ms** after adding files. We checked suggestions in [Files 4.4](https://files.community/) and result lists in JFFI and File Explorer. Capture durations varied, so these checks can’t tell us exactly when the first results appeared.

<details>
<summary><strong>See all the screenshot checks</strong></summary>

**Search as you type.** Each square represents a different query. Files changed during two captures, with the old results in the window and the new names in its suggestions. In a separate pass, all three apps eventually found every expected name for all eight queries.

![All four searches per app showed the expected names in captures requested at 900 ms.](windows-apps.svg)

**New files in an open folder.** Each square gives the number of new names visible. The two early Files captures showing all eight names finished at 784 and 821 ms. The others in that column finished within 333 ms.

![At the 850 ms request, JFFI and Files showed all eight new files in every batch. File Explorer still showed an empty folder. All apps showed all eight in the last checks.](windows-folders.svg)

[Search observations](windows.md#what-appeared-on-screen) · [Folder observations](windows.md#visible-changes-in-an-open-folder)

</details>

### Filename lookup before the long-name optimization

For the latest build see the [new comparison](../../README.md#benchmarks). This graph covers `2072f30`.

JFFI returned eight paths in **3.23 ms** at the median, **1.80 ms** sooner than Windows Search at **5.03 ms**. Windows Search led on the slower queries. It finished 95% of requests within **5.66 ms**, compared with **6.63 ms** for JFFI.

<picture>
  <source media="(max-width: 640px)" srcset="windows-search-compact.svg">
  <img src="windows-search.svg" width="864" alt="For 160 lookups per reader, JFFI’s drive index took 36% less time at the median and 17% more time at the 95th percentile than Windows Search with a prefix query.">
</picture>

Both readers searched the same folder and returned the same paths. JFFI searched a drive index of 2.11 million entries. Windows Search used a filename prefix. These times cover the running search services and exclude typing, startup and drawing the window.

<details>
<summary><strong>Compare other ways to find the same eight paths</strong></summary>

| Method | Median | 95th percentile |
| --- | ---: | ---: |
| JFFI with only the test folder indexed | 0.76 ms | 1.05 ms |
| Direct folder walk | 13.07 ms | 14.97 ms |
| Windows Search with a substring query | 104.70 ms | 121.27 ms |

A prefix and a substring can match different names. All five methods returned identical paths for these searches. [Query methods and all timings](windows.md#filename-queries)

</details>

### What changed in JFFI?

On this PC, JFFI indexed roughly **2.1 million entries in 52 seconds** at the median. That’s about **1 minute 16 seconds less** than the earlier build took. In an open folder, preparing the view after eight new files arrived went from **241.7 ms** to **31.7 ms**.

<picture>
  <source media="(max-width: 640px)" srcset="windows-improvements-compact.svg">
  <img src="windows-improvements.svg" width="864" alt="Compared with earlier JFFI builds, median time fell 59% for a fresh drive index, 73% for a reindex, 87% for painting eight new files and 88% for reading 8,192 filenames across 82 pages.">
</picture>

Each row compares JFFI builds before and after the change for that task. The folder test ends when JFFI prepares the new frame for display. We timed all 82 pages of filenames without counting scrolling or drawing time. [Builds and timing method](windows.md#reading-the-graphs)

<details>
<summary><strong>How long does it take to index the Windows drive?</strong></summary>

All three fresh scans of this build finished in under a minute. Across [six scans of this PC](windows.md#searching-a-saved-drive-index), timings ranged from 49 to 85 seconds. Indexing `C:\` took **52.24 s** at the median, down from **127.92 s**. Reindexing took **13.68 s**, down from **50.15 s**. Each new database held about 2.11 million entries and occupied 692–693 MiB.

![Entries processed over time. Earlier fresh scans took 152.4, 127.9 and 110.8 seconds. Updated scans took 52.2, 55.6 and 51.1 seconds. Reindexing took 12.6, 14.2 and 13.7 seconds.](windows-indexing.svg)

We used standard permissions and the directory scanner. Each updated scan recorded 1,127 skips. A skipped directory can contain many files. We left the filesystem cache intact, and file counts varied as the PC stayed in use. [Drive scans and limitations](windows.md#drive-scans)

</details>

<details>
<summary><strong>When did newly created files become searchable?</strong></summary>

We added four batches of eight files and checked both indexes every 250 ms. Median first-complete responses were **0.63 s** for JFFI and **0.51 s** for Windows Search. The difference was smaller than one polling interval.

![In four batches, JFFI returned all eight new paths after 0.752, 0.251, 0.501 and 1.002 seconds. Windows Search returned them after 1.007, 0.255, 0.256 and 0.756 seconds.](windows-visibility.svg)

Both indexes covered a new local folder under Documents. [Search visibility and folder refresh](windows.md#new-files)

</details>

<details>
<summary><strong>Did the apps find hidden and ignored files?</strong></summary>

| App | Direct | Nested | Hidden folder | Folder in `.gitignore` | Found |
| --- | ---: | ---: | ---: | ---: | ---: |
| JFFI | 2 | 2 | 2 | 2 | **8/8** |
| Files 4.4 | 2 | 2 | 2 | 2 | **8/8** |
| File Explorer | 2 | 2 | 2 | 2 | **8/8** |

The test used the Windows Hidden attribute on a directory. The ignored folder was listed in a local `.gitignore` outside a Git repository. The results reflect this PC’s existing settings.

</details>

<details>
<summary><strong>How much did the Windows folder optimizations help?</strong></summary>

We timed eight files appearing and disappearing in an open, unindexed folder. Waiting for Windows change notifications and reusing the pane’s reader reduced the median time to paint new files from **241.7 ms** to **31.7 ms** across 36 batches per build.

![Time to paint file changes in JFFI. The median after adding eight files was 241.7 ms with polling, 65.2 ms with Windows notifications and 31.7 ms with notifications and reader reuse.](windows-refresh.svg)

Each small dot is one measurement. The larger markers show the median and 95th percentile. The timer stops at GPUI’s CPU paint marker, before the display presents the frame. [Reproduce the three builds](windows.md#time-from-a-directory-change-to-paint)

</details>

<details>
<summary><strong>Paging through large Windows folders</strong></summary>

We read all 8,192 filenames in 82 pages with a fresh reader for each pass. Reusing the folder’s sort order cut the median total from **263.51 ms** to **31.75 ms**. The first page took about the same time. A few pages took longer as the reader extended the saved order.

![Median read times over 48 passes per build. Page 2 rose from 1.84 to 1.96 ms, page 3 fell from 1.85 to 0.21 ms and page 82 fell from 3.78 to 0.19 ms.](windows-paging.svg)

These times include the requests and returned rows. They exclude scrolling, drawing and the user’s time between pages. [First pass and repeat reads](windows.md#reading-large-folders)

</details>

<details>
<summary><strong>Indexed folder sizes and direct disk reads on Windows</strong></summary>

For 8,192 files spread across 64 subfolders, JFFI summed the indexed sizes in **1.32 ms** at the median. A recursive filesystem walk took **6.28 ms**. In a 16-file folder the two were within 0.01 ms. All byte counts matched.

![Median times for folder totals. One folder of 8,192 files took 1.43 ms using the index and 3.31 ms walking the filesystem. Splitting the files among 64 folders increased the walk to 6.28 ms.](windows-sizes.svg)

The JFFI reader was already running. A direct walk reads filesystem metadata and does no rendering. [Folder layouts and timings](windows.md#repeat-reads-and-folder-sizes)

</details>

<details>
<summary><strong>What changed on an identical folder tree?</strong></summary>

We alternated builds for 12 pairs of runs on **77,802 entries**. Each line connects two runs on the same files. We checked names, metadata and IDs after every pass. The updated engine finished both tasks sooner in 12 of 12 pairs. Its median peak memory for the first scan rose from **16.06 MiB** to **24.41 MiB**. The amount of data it asked Windows to write fell from **278.50 MiB** to **38.72 MiB**.

![Median initial scan time went from 1.364 to 0.945 seconds. Reindexing unchanged files went from 1.107 to 0.817 seconds. Peak memory during initial indexing went from 16.06 to 24.41 MiB.](windows-comparison.svg)

Write requests include temporary files and pipes. Windows can combine or cache them before writing to disk. [Compare two Windows engines](windows.md#compare-two-windows-engines)

</details>

Windows 11 Pro 26H2 · Ryzen 7 7800X3D · 32 GiB RAM · NVMe SSD · [Scrolling tests](windows.md#scrolling-in-jffi) · [Windows measurements](windows.json)

## macOS benchmarks

### APFS indexing and search pages

On 17 December we compared `c9a3085` with the optimized engine on the same Apple M5. Both builds indexed the same paths and metadata. The first scan took **83% less time** for the SDKs and **80% less time** for the frameworks. Median peak memory rose by 2.4 MiB and 0.8 MiB respectively.

<picture>
  <source media="(max-width: 640px)" srcset="mac-index-overview-compact.svg">
  <img src="mac-index-overview.svg" width="864" alt="SDK scans fell from 5.89 to 1.02 seconds. Frameworks fell from 2.21 to 0.43 seconds. Repeat scans fell from 0.81 to 0.51 seconds and from 0.38 to 0.27 seconds, respectively.">
</picture>

Across the whole saved index, [320 warm searches per build](README.md#first-page-across-the-index) returned 101 results each. The overall median stayed around **0.25 ms**. For common words the 95th percentile rose slightly, while for filename queries it fell slightly.

<picture>
  <source media="(max-width: 640px)" srcset="mac-first-overview-compact.svg">
  <img src="mac-first-overview.svg" width="864" alt="Common words took 0.28 ms before and 0.27 ms after at the median. Filename queries took 0.23 ms on both builds.">
</picture>

When we limited the search to the home folder, the larger gain came from an offset that previously forced a full ranking. The first page of a more specific query, `README`, took 0.71 ms on both builds.

<picture>
  <source media="(max-width: 640px)" srcset="mac-pages-overview-compact.svg">
  <img src="mac-pages-overview.svg" width="864" alt="After 5,000 matches the median went from 12.4 to 11.0 ms and the 95th percentile from 13.8 to 12.7 ms. After 18,000 matches the median fell from 833.4 to 17.6 ms and the 95th percentile from 993.7 to 18.8 ms.">
</picture>

Past 100,000 matches, the first page still needs a full ranking. The optimized reader can reuse that order for the next four pages. Each run started fresh. The right panel sums all five requests in each run before taking the median.

<picture>
  <source media="(max-width: 640px)" srcset="mac-sequence-overview-compact.svg">
  <img src="mac-sequence-overview.svg" width="864" alt="The initial jump took 2.19 seconds before and 1.77 seconds after. The combined median for five different pages fell from 9.42 to 1.77 seconds.">
</picture>

[All five paired queries and peak memory](README.md#compare-two-builds) · [Measurements](macos-apfs.json)

### Filename search with command startup

Across **80 filename searches**, JFFI’s median was **12.7 ms** compared with Spotlight’s **40.1 ms**. That saved **27 ms per search** at the median on an Apple M5 Mac.

<picture>
  <source media="(max-width: 640px)" srcset="search-compact.svg">
  <img src="search.svg" width="864" alt="JFFI took 68% less time than Spotlight at the median and 64% less at the 95th percentile. The 95th percentile was 34.6 ms for JFFI and 96.9 ms for Spotlight.">
</picture>

These Mac timings include launching each command and reading the results under `/System/Applications`. Both tools used existing indexes. The Windows test used running readers and a different folder, so compare tools within each platform.

<details>
<summary><strong>Compare with fd and find</strong></summary>

All four tools returned the same paths. The two commands below walked the folder tree on every query.

| Command | Median | 95th percentile |
| --- | ---: | ---: |
| `fd` | 82.1 ms | 126.1 ms |
| `find` | 561.3 ms | 1122.9 ms |

[Commands, queries and timing method](README.md#filename-search) · Apple M5 · 16 GiB RAM · macOS 27.2.1

</details>

### How quickly do new files appear?

In the earlier 16 December sync test, all eight new files became searchable **about 4.3 seconds sooner** in JFFI at the median. Across four batches, JFFI took **0.89 s** and Spotlight took **5.15 s**. We checked both every 250 ms.

<details>
<summary><strong>See each batch and the Raycast checks</strong></summary>

![Time until each search found all eight new files. JFFI took 0.51 to 1.02 seconds and Spotlight took 4.51 to 5.33 seconds. Gold bars show intervals between manual checks in Raycast.](visibility.svg)

The manual checks in Raycast were too far apart to rank it by speed. [Timing details and repeat run](README.md#time-until-new-files-appear)

</details>

<details>
<summary><strong>Which files did JFFI, Finder and Raycast find?</strong></summary>

Eight files shared a unique filename prefix. We placed two in each location and waited for indexing to settle.

| App | Top level | Nested | Hidden folder | Ignored folder | Found |
| --- | ---: | ---: | ---: | ---: | ---: |
| JFFI | 2 | 2 | 2 | 2 | **8/8** |
| [Finder](https://support.apple.com/guide/mac-help/narrow-search-results-in-finder-mh15155/mac) | 2 | 2 | 0 | 2 | **6/8** |
| [Raycast Search Files](https://manual.raycast.com/file-search) | 2 | 2 | 0 | 0 | **4/8** |

The ignored folder was listed in `.gitignore`. Results reflect the search settings on this Mac, including each tool’s rules for hidden and ignored files. See the [Windows comparison](#windows-benchmarks) for Files and File Explorer.

</details>

<details>
<summary><strong>Initial drive scan and index size</strong></summary>

An earlier build indexed **2,984,175 entries in 3 min 44 s** on Macintosh HD. The database took **821 MiB**. The scanner skipped 840 items. A single skipped directory can contain many files. This run predates the optimizations measured below.

![Cumulative entries during the initial drive scan, averaging 13,341 entries per second.](indexing.svg)

</details>

<details>
<summary><strong>Earlier builds from 16 December · 52ab9bc and 700b64a</strong></summary>

Over five paired runs on the same 102,504 SDK entries, median indexing time fell from **1.93 s to 0.96 s**. Reindexing the unchanged tree fell from **1.22 s to 0.85 s**. Peak memory for the first scan rose from 12.8 to 45.3 MiB. The smaller SDK workload cannot predict a full-drive time.

![Five paired runs show faster scans, filtered searches and folder-size sorting.](comparison.svg)

The last four rows compare two running readers using the same 3,042,624-entry snapshot. Both returned the same rows in the same order. These queries exercise large searches and sorting. Smaller searches can be closer in speed. [Compare two builds →](README.md#compare-two-builds)

</details>

<details>
<summary><strong>Indexed folder sizes and direct disk reads</strong></summary>

Summing file sizes in Utilities took **4.90 ms** with the index and **29.00 ms** with a recursive filesystem walk. Direct reads were faster for Fonts and Sounds. All byte counts matched. The indexed measurements include starting the size helper.

![Median folder size lookup times for Utilities, Fonts and Sounds.](sizes.svg)

</details>

[Reproduce the benchmarks](README.md) · [New Mac measurements](macos-apfs.json) · [Earlier measurements](results.json)
