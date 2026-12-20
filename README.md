<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="gpui/assets/icon-small-dark.png">
    <img src="gpui/assets/icon-small.png" width="82" height="82" alt="">
  </picture>
</p>
<h1 align="center">JFFI</h1>
<p align="center">
  <strong>Just Find Files Instantly</strong><br>
  A native file explorer for Windows and macOS. Search indexed drives even when they’re unplugged.
</p>
<p align="center">
  <a href="docs/releases.md#version-and-build-number"><img src="docs/badges/version.svg" alt="Source version and build number"></a>
  <a href="#first-launch"><img src="docs/badges/windows.svg" alt="Windows x64"></a>
  <a href="#first-launch"><img src="docs/badges/macos.svg" alt="macOS arm64"></a>
  <a href="LICENSE"><img src="docs/badges/license.svg" alt="GNU GPL 3.0 only"></a>
</p>
<p align="center">
  <a href="#first-launch">Get started</a> ·
  <a href="#search-examples">Search examples</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="#development-setup">Build</a>
</p>

<picture>
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/screenshots/windows-details.webp">
  <img src="docs/screenshots/windows-demo.gif" width="100%" alt="JFFI on Windows showing 20 pictures, a full preview of Blue harbour and five filenames matching coast">
</picture>
<p align="center">
  Browse 20 images, preview <em>Blue harbour</em> and type <code>coast</code> to narrow the gallery to five matches.<br>
  <a href="docs/screenshots/windows-demo.gif">Watch the 8-second GIF</a> ·
  <a href="docs/screenshots/windows-details.webp">Open the full-size screenshot</a>
</p>

## First launch

Check [Releases](https://github.com/archways404/JFFI/releases) for a package or [build from source](#development-setup). Read the release notes and [verify your download](docs/signing.md#verify-a-download). Early builds may be unsigned on Windows or ad hoc signed on macOS.

| Platform | Installation |
| --- | --- |
| Windows x64 | Extract the ZIP. Keep `jffi.exe` and `jffi-engine.exe` together and open `jffi.exe`. |
| macOS on Apple Silicon | Drag **JFFI** from the disk image into **Applications**. Review [Full Disk Access](docs/guide.md#full-disk-access-on-macos) before choosing drives. |

- **Browse right away.** Choose **Set up later** to open a folder without scanning a drive.
- **Search across drives.** Select the drives you want and choose **Start indexing**. You can also add individual folders later in **Settings → Indexing**.
- **Keep results current.** Sync starts automatically for each indexed drive and keeps working after you close the window. Click **Sync active** in the status bar to pause it.

JFFI stores names, paths, types, sizes and dates in a [local index](docs/guide.md#local-files). File contents and previews stay out of the database. [Sync](docs/guide.md#drive-management-and-sync) tracks changes on this computer without uploading or copying your files.

## Search examples

Press <kbd>Ctrl</kbd> + <kbd>F</kbd> on Windows or <kbd>⌘</kbd> + <kbd>F</kbd> on macOS. Choose **This folder and subfolders** or **All indexed locations**. Search matches filenames, and you can combine words with filters.

| What you remember | Type | What matches |
| --- | --- | --- |
| Part of a photo’s name | `coast ext:jpg` | JPGs with “coast” anywhere in the name |
| Two words in order | `"budget final" ext:pdf` | PDFs with the exact phrase “budget final” |
| A large video export | `ext:mov size:>=40MB` | MOV files of at least 40 MB |
| A report you edited recently | `report modified:7d` | Names containing “report” changed in the last seven calendar days |
| An approximate spelling | `bugdet` | `Budget.pdf` with **Fuzzy matching** enabled |

Press <kbd>Enter</kbd> to select the first result and <kbd>Space</kbd> to preview it. Click **Location** to open its folder. Use the bookmark in the search box to [save a search](docs/guide.md#save-a-search). A saved `modified:7d` search checks the most recent seven days every time you open it.

### Which drive has my file?

If you indexed your external drives before unplugging them, you can still look up a file. Choose **All indexed locations**, reopen the search menu and turn on **Include offline drives**. The **Location** column shows the last known path. Reconnect that drive to preview, open or edit the file.

[Search and filters](docs/guide.md#search-and-filters) · [Offline drives](docs/guide.md#search-an-offline-drive) · [Keyboard shortcuts](docs/guide.md#keyboard-shortcuts)

## Screenshots

Explore the *Tides* sample project on Windows and macOS. Open a screenshot for a closer look.

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/windows-details.webp"><img src="docs/screenshots/windows-details.webp" width="100%" alt="Blue harbour selected in the Tides gallery with a preview, dimensions and file size in the details pane"></a>
      <br><b>Gallery and details · Windows</b><br>
      Select a photo to check its dimensions and file size. Press <kbd>Space</kbd> for a <a href="docs/screenshots/windows-preview.webp">full preview</a>.
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/split-view-light.webp"><img src="docs/screenshots/split-view-light.webp" width="100%" alt="The Tides project in the left pane and a gallery of photos in the right pane"></a>
      <br><b>Split view · macOS</b><br>
      Press <kbd>F3</kbd> to <a href="docs/guide.md#work-in-two-folders">open a second pane</a>. Each side has its own tabs, search and view.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/screenshots/windows-search.webp"><img src="docs/screenshots/windows-search.webp" width="100%" alt="Five photos matching coast in the Windows gallery, with the selected image on the right"></a>
      <br><b>Search results · Windows</b><br>
      Compare thumbnails or switch to Details to see each file’s location and sort by date or size.
    </td>
    <td width="50%" valign="top">
      <a href="docs/screenshots/storage-dark.webp"><img src="docs/screenshots/storage-dark.webp" width="100%" alt="Storage analysis ranks Footage first by size, followed by Field recordings"></a>
      <br><b>Storage · macOS</b><br>
      Right-click an indexed folder and choose <a href="docs/guide.md#storage">Analyze storage</a>. Open the biggest folder and select <b>Largest files</b> to see what’s taking up space.
    </td>
  </tr>
</table>

### Working with files

- **[Preview without opening another app](docs/guide.md#previews-and-file-details).** Page through a PDF, play a video, inspect a CSV as a table or browse a ZIP without extracting it.
- **[Rename a batch](docs/guide.md#batch-rename).** Select files in one folder and press <kbd>F2</kbd>. Preview the names before numbering the files, adding a prefix or replacing text.
- **[Copy between folders](docs/guide.md#copying-and-moving-files).** With two indexed folders open in split view, use <kbd>Shift</kbd> + <kbd>F5</kbd> to copy or <kbd>Shift</kbd> + <kbd>F6</kbd> to move the selection to the other pane.
- **[Return to a project](docs/guide.md#dashboard).** Pin folders, files and saved searches to Dashboard. Enable **Reopen folder tabs** to restore your panes on the next launch.

### Window transparency

Open **Settings → Appearance** to choose Dark, Light or System, pick an accent and adjust **Frosted glass**. The Windows screenshots below use Mint. Turn the effect off for a solid window and back on to restore your previous setting.

| Frosted glass on · Clear (38%) | Frosted glass off |
| :---: | :---: |
| [![Mint accent and Clear transparency over a blue landscape](docs/screenshots/windows-glass.webp)](docs/screenshots/windows-glass.webp) | [![The same settings with a solid background and Frosted glass switched off](docs/screenshots/windows-solid.webp)](docs/screenshots/windows-solid.webp) |

The defaults are Dark, Graphite and Balanced (24%). [Compare macOS themes](docs/gallery.md#themes) · [View the macOS gallery](docs/gallery.md) · [Capture the Windows demo](docs/media.md)

## Benchmarks

**100,000 files, 25.7 ms to see eight names.** In a warm Windows 11 folder test, File Explorer took **22.1× as long** as indexed JFFI. Files took **13.1×** and Arke **2.6×**. rustyfiles was fastest at **11.3 ms**. Without an index, JFFI took **65.1 ms**.

<picture>
  <source media="(max-width: 600px)" srcset="docs/benchmarks/windows-navigation-compact.svg">
  <img src="docs/benchmarks/windows-navigation.svg" width="100%" alt="Median time to eight names in a 100,000-file folder. rustyfiles 11.3 ms, indexed JFFI 25.7 ms, unindexed JFFI 65.1 ms, Arke 67.9 ms, Files 337.6 ms and File Explorer 566.7 ms.">
</picture>

We timed **Enter to the first captured frame with all eight expected filenames**, 12 times per configuration on the same PC with each window in the foreground. This excludes startup, index creation and work after those names appeared. In the [full unindexed listing test](docs/benchmarks/comparison.md#full-listing-without-an-index), Arke read and sorted every file sooner than JFFI.

**Indexed search** took a median **0.443 ms** in JFFI and **0.422 ms** in Everything across 100,000 generated files. Both returned the same eight paths on every request. This measures running search engines and excludes the UI.

[Methods, all folder sizes and raw data](docs/benchmarks/comparison.md) · [Earlier Windows and Mac tests](docs/benchmarks/history.md)

### Scrolling above 300 FPS

In an [earlier Windows 11 test](docs/benchmarks/windows.md#drawing-results-and-scrolling), JFFI reached a median of **301.8 displayed FPS** while scrolling through 3,000 files in an indexed folder. All three six-second runs averaged over 300 FPS on a Radeon RX 9070 XT with a 360 Hz display. A later build recorded **275.3 FPS** in the same test and **268.7 FPS** while scrolling through 3,000 search results.

At 300 FPS, JFFI has about **3.3 ms per frame**. It limits how much work each scroll step needs.

- **Draw the visible rows.** Fixed row heights let JFFI calculate which rows fit on screen. GPUI draws those rows on the GPU. The later build requested at most 19 rows per layout.
- **[Read ahead](docs/development.md#scrolling-through-indexed-results).** A background worker fetches nearby rows as you scroll. JFFI releases distant rows, so the list and its buffer held at most 546 of the 3,000 entries in that test.

## Development setup

The desktop app uses Rust and GPUI. A separate Zig engine maintains the SQLite index. JFFI sorts and filters the full set of matches, then loads results in pages so it can draw the visible rows first.

Install Python 3.11.4+, [rustup](https://rustup.rs/) and the [platform build tools](docs/development.md#build-and-test). Run one command from the project folder.

| Platform | Build | Open |
| --- | --- | --- |
| Windows x64 | `.\build.cmd` | `gpui\target\release\jffi.exe` |
| Apple Silicon Mac | `sh build.sh` | `gpui/target/release/JFFI.app` |

The first build downloads and verifies Zig and SQLite if needed. For a separate test profile, see the [development guide](docs/development.md#isolated-development-profile). Maintainers run tests locally before merging [from the command line](docs/releases.md#merge-locally) or [on GitHub](docs/releases.md#merge-on-github).

[User guide](docs/guide.md) · [Upgrade from pHiLr](docs/guide.md#upgrading-from-philr) · [Troubleshooting](docs/troubleshooting.md)

[Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Release process](docs/releases.md)

JFFI’s own code is licensed under [GNU GPL version 3 only](LICENSE). Dependencies and bundled assets retain their [respective licenses](THIRD_PARTY_NOTICES.md).
