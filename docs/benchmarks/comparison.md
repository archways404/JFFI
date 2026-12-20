# How fast is JFFI on Windows?

[Back to JFFI](../../README.md) · [Full listings](#full-listing-without-an-index) · [Indexed search](#indexed-filename-search) · [Reproduce the test](#reproduce-the-window-comparison)

We asked three different questions. How quickly can you read the first filenames after opening a folder? How long does it take to read and sort every file? How quickly does a running search engine return eight paths? Each question has its own timer.

## Opening a folder in the foreground

**With 100,000 files, indexed JFFI took 25.7 ms and File Explorer took 566.7 ms.** That’s 22.1× as long in Explorer. Files took 13.1× as long and Arke took 2.6× as long as indexed JFFI. rustyfiles displayed the eight names first at 11.3 ms. A prepared index reduced JFFI’s median from 65.1 ms to 25.7 ms.

<picture>
  <source media="(max-width: 600px)" srcset="windows-navigation-compact.svg">
  <img src="windows-navigation.svg" width="100%" alt="Median time until eight filenames were visible in a 100,000-file folder. Full measurements follow.">
</picture>

We opened each folder 12 times in each running configuration, with the selected window in front. The timer starts at Enter and stops at the first captured frame showing all eight expected filenames. The [288 foreground samples](windows-navigation.json) include every recorded open. Each cell below gives the **median / slowest open in milliseconds**.

| File manager | 1,000 | 10,000 | 50,000 | 100,000 |
| --- | ---: | ---: | ---: | ---: |
| JFFI, indexed | 12.2 / 14.2 | 13.6 / 15.3 | 17.7 / 23.1 | 25.7 / 27.5 |
| JFFI, no index | 12.8 / 14.4 | 15.7 / 18.0 | 30.7 / 32.3 | 65.1 / 69.8 |
| File Explorer | 179.4 / 212.0 | 196.7 / 220.8 | 329.4 / 354.6 | 566.7 / 592.4 |
| Files 4.4 | 428.4 / 535.7 | 330.0 / 400.8 | 341.1 / 391.3 | 337.6 / 365.6 |
| Arke 0.14 | 14.0 / 16.2 | 15.8 / 20.2 | 30.3 / 36.7 | 67.9 / 72.5 |
| rustyfiles 1.3.1 | 12.0 / 16.6 | 11.4 / 16.9 | 11.2 / 15.9 | 11.3 / 14.8 |

The app windows and filesystem cache were warm. JFFI `1260783` used either a prepared index or a direct folder read. The other apps used their normal folder views. This measures the first visible rows of a folder full of small text files. It excludes process startup, preparing an index, navigating to the parent and choosing the folder. Different file types, thumbnail work, hardware and display settings can change the ranking.

## Background windows

We ran the same test with the windows restored in the background. Each cell gives the **median / 95th percentile in milliseconds**, from 24 opens. The [576 background timings](windows-navigation-background.json) are separate from the active-window results.

| File manager | 1,000 | 10,000 | 50,000 | 100,000 |
| --- | ---: | ---: | ---: | ---: |
| JFFI, indexed | 15.7 / 48.6 | 45.3 / 48.3 | 46.0 / 49.4 | 47.8 / 50.1 |
| JFFI, no index | 44.5 / 48.2 | 47.2 / 52.1 | 46.9 / 49.3 | 76.4 / 87.7 |
| File Explorer | 187.3 / 244.2 | 225.8 / 264.9 | 447.6 / 503.5 | 706.7 / 852.8 |
| Files 4.4 | 493.8 / 585.1 | 372.1 / 420.3 | 362.6 / 439.7 | 362.3 / 427.6 |
| Arke 0.14 | 14.2 / 17.8 | 18.4 / 22.2 | 35.4 / 43.4 | 72.2 / 87.0 |
| rustyfiles 1.3.1 | 13.0 / 16.0 | 14.5 / 20.3 | 13.8 / 16.1 | 13.9 / 16.9 |

The background run came first. GPUI 0.3 defaults to a 33.33 ms minimum interval for some inactive-window redraws. Many JFFI observations cluster about one such interval apart. The runs also differed in settling delays and time of day, so the change cannot be attributed entirely to focus. The background numbers describe what an observer saw with the window inactive.

## Full listing without an index

Listing and sorting all **100,000 files** by name took **49.53 ms in JFFI** and **43.85 ms in Arke**. Arke was faster here. This task finishes when a running directory reader produces a complete sorted list. A window that displays the first page earlier can still take longer to read the whole folder.

The [12 paired runs](windows-listing.json) alternate which app goes first. We took the median of each group of nine warm measurements, then the median of those 12 values per app. JFFI’s [test](../../gpui/src/benchmark/readers.rs) uses the live pane reader, including engine communication, and checks every filename, type and size in order against an independent directory walk. Arke’s [built-in list benchmark](https://github.com/Koimsurai/Arke/blob/9b32d3f2f003e0d6b50d49cf118b2f1f237bfdfc/crates/app/src/bench_list.rs) reports `service_total_ms` and the item count. It exposes the group median to one decimal place. We cannot independently verify every returned name from that report. Neither timer includes process startup, row destruction or drawing a window.

To reproduce, [build JFFI](../development.md#build-and-test) and supply the official [Arke 0.14.0 executable](https://github.com/Koimsurai/Arke/releases/tag/v0.14.0). The [runner](windows_listing.py) generates a fresh folder because Arke fills smaller folders up to 100,000 items.

```powershell
python docs/benchmarks/windows_listing.py C:\Tools\Arke\arke.exe
```

## Indexed filename search

JFFI and [Everything 1.4.1.1032 x64](https://www.voidtools.com/downloads/) queried the same synthetic filenames in separate local indexes. Each reader returned the same **eight full paths** on every request. On 100,000 files Everything had the slightly lower median and JFFI the lower 95th and 99th percentiles. These differences are fractions of a millisecond on one machine.

| Files | Reader | Queries | Median | 95th | 99th |
| ---: | --- | ---: | ---: | ---: | ---: |
| 8,201 | JFFI | 800 | 0.432 ms | 0.597 ms | 0.778 ms |
| 8,201 | Everything | 800 | 0.248 ms | 0.407 ms | 0.639 ms |
| 100,000 | JFFI | 800 | 0.443 ms | 0.547 ms | 0.625 ms |
| 100,000 | Everything | 800 | 0.422 ms | 0.638 ms | 0.790 ms |

The [paired measurements](windows-everything.json) include one sample per reader per query, in nanoseconds. Each started with one unrecorded warm-up round followed by 50 shuffled rounds of 16 terms, alternating the first reader each round. Eight terms match the start of a name, such as `ambercedar`. Dropping two letters gives eight substring searches such as `bercedar`. The [8,201-file tree](windows_fixture.py) has eight sets. The larger tree adds unrelated text files to those same sets. The search limit was 101. No query reached it.

The [runner](windows_everything.py) launches JFFI’s search server against a temporary database and Everything in a uniquely named portable instance. Everything uses [folder indexing](https://www.voidtools.com/support/everything/folder_indexing/) with volume indexing and monitoring disabled. The script checks the instance PID and file count. It uses the Unicode query protocol documented in the [Everything SDK](https://www.voidtools.com/support/everything/sdk/), with full paths and ascending name order. The clock includes building each request, IPC, decoding and sorting the returned paths in Python. JFFI returns extra metadata as JSON. Everything sends a binary path list. Startup, indexing, result checks and UI rendering are outside the clock. This is a client-observed lookup, with different protocols and payloads.

Install `pywin32` in a Windows Python environment and supply a local copy of the regular portable Everything executable. The Lite edition disables IPC. Run without elevation. The script uses a new directory and copies only the executable into it. No Everything service or driver is needed.

```powershell
python docs/benchmarks/windows_everything.py C:\Tools\Everything\Everything.exe --files 8201
python docs/benchmarks/windows_everything.py C:\Tools\Everything\Everything.exe --files 100000
```

## Reproduce the window comparison

The test PC ran Windows 11 Pro 26H2 build 26300.10251 with a Ryzen 7 7800X3D, 32 GiB of RAM, a Radeon RX 9070 XT and a WD Green SN350 1 TB NVMe drive formatted as NTFS. The display ran at 2,560 × 1,440 and 360 Hz at 100% scaling. We used standard permissions, warm filesystem caches and 1,236 × 893 restored windows. All measurements here were made on 19 December 2026.

1. [Build the app](../development.md#build-and-test) and install `numpy`, `Pillow` and `windows-capture` in an isolated Python environment. We used Python 3.14.6 x64, NumPy 2.5.1, Pillow 13.0.0 and windows-capture 2.0.1. The capture scripts require an interactive Windows 11 desktop.
2. Generate a new [navigation tree](windows_folders.py) on local storage. This creates 161,100 small text files. The extra 100-file folder is present in the parent and excluded from this test.
3. Launch two separate JFFI test windows. One indexes the entire tree. The other starts at an empty directory. In that window use <kbd>F4</kbd> and enter the path to `Navigation` outside its index. These profiles pause sync. Wait for the listings to finish.
4. Open that same parent in File Explorer 10.0.26100.10068, [Files](https://files.community/) 4.4.0.0, [Arke](https://github.com/Koimsurai/Arke/releases/tag/v0.14.0) 0.14.0 and [rustyfiles](https://github.com/gelenmedya/rustyfiles/releases/tag/v1.3.1) 1.3.1. We used portable profiles for the Rust apps with global search indexing disabled. In Arke we used a sibling `data` directory and `--no-resident --new-window`. In rustyfiles we used `RUSTYFILES_CONFIG_DIR` with `search_index` and `name_index` disabled. File Explorer and Files used their standard folder views.
5. Use English captions and the details list in ascending name order. Dismiss overlays. Focus the file list in each dedicated window. Record the six native window handles, for example with `Get-Process | Where-Object MainWindowTitle -Like '*Navigation*' | Select-Object Id, ProcessName, MainWindowHandle`. Verify every handle, especially the two JFFI profiles. The script can also time a subset of the apps.

```powershell
$work = Join-Path $env:TEMP ("jffi-compare-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work, "$work\Empty"
python docs/benchmarks/windows_folders.py "$work\Navigation" --comparison
.\gpui\target\release\jffi.exe --benchmark-folder "$work\Navigation"
.\gpui\target\release\jffi.exe --benchmark-folder "$work\Empty"
```

Pass the verified handles below. The foreground mode switches windows repeatedly. Leave the computer idle during the run. The observer posts keys to each specific test control. If activation needs help, it requests a mouse move of zero pixels. It restores the previous window when the original process still owns it and a test window retains focus.

```powershell
$handles = @('--indexed', $indexed, '--live', $live, '--explorer', $explorer,
             '--files', $files, '--arke', $arke, '--rustyfiles', $rustyfiles)
python docs/benchmarks/windows_navigation.py "$work\active" @handles --foreground --warmup
# Confirm all eight labels, numbers and folder suffixes in each PNG before timing.
python docs/benchmarks/windows_navigation.py "$work\active" @handles --foreground --rounds 12
```

For the background run, use a fresh output directory, omit `--foreground` in both commands and set `--rounds 24`. Adjust the label crop offsets in [the observer](windows_navigation.py) if your DPI, window size, pane widths or theme differ. Add `--extra-wait` for machines that need more time to settle. Warm-up captures stay local. Keep screenshots and private paths out of measurement files.

### How the clock works

- Each round shuffles the four sizes and rotates which app goes first for each size. Each app occupies every position equally often. Home and arrow keys select the folder before the timer starts.
- Windows Graphics Capture observes the app window alone. The observer records a baseline, starts a high-resolution clock just before posting Enter and timestamps each frame callback on entry. In the foreground pass it checks the active window before Enter and again at the end of observation. It sends Backspace after capture. File selection, focus switching, returning to the parent and idle waits are outside the measured interval.
- The [offline check](windows_visible.py) compares eight strips of green-channel pixels against the visually checked reference. Each name must match a different reference with at least 0.99 normalized correlation and 65% contrast. The script rejects a matching baseline or a final frame without all eight labels. It reports the first complete callback. A repeat check at 0.95 returned the same times for all 864 samples across both runs.
- The log records the size, first app and two thresholds for each app in column order. The published files store each primary timing once in milliseconds with a count of threshold differences. Medians average the middle pair. Percentiles use the nearest rank, rounding up. With 12 opens the 95th percentile is the maximum. All ratios use unrounded medians. A capture can miss intermediate frames and includes the observer’s delivery overhead. It cannot establish physical display latency, completion of thumbnail loading or the first moment the entire UI responds.

### Other published results

The [rustyfiles 1.1.5 comparison](https://github.com/gelenmedya/rustyfiles/blob/5a8a83e03e3ec10a73ce19d97d7ba0f67c4e1b64/README.md#L104-L123) used older releases on a Ryzen 7 9800X3D. Its [timer](https://github.com/gelenmedya/rustyfiles/blob/5a8a83e03e3ec10a73ce19d97d7ba0f67c4e1b64/crates/rf-win/src/bench.rs#L434-L563) runs from launching a command to the last changed image before 500 ms of visual stability. Its cold and warm cases describe process state with a warm filesystem cache. Comparing those numbers directly to these timings would mix different tests.

The [older JFFI measurements](history.md) cover search as you type, drive scans, update latency, scrolling and macOS. Each report identifies the build and timing boundaries.
