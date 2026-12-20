<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="gpui/assets/icon-small-dark.png">
    <img src="gpui/assets/icon-small.png" width="82" height="82" alt="">
  </picture>
</p>
<h1 align="center">JFFI</h1>
<p align="center">
  <strong>Find a file in a jiffy.</strong><br>
  A native file explorer for Windows and macOS that remembers what’s on your unplugged drives.
</p>
<p align="center">
  <a href="docs/releases.md#version-and-build-number"><img src="docs/badges/version.svg" alt="Source version and build number"></a>
  <a href="#first-launch"><img src="docs/badges/windows.svg" alt="Windows x64"></a>
  <a href="#first-launch"><img src="docs/badges/macos.svg" alt="macOS arm64"></a>
  <a href="LICENSE"><img src="docs/badges/license.svg" alt="GNU GPL 3.0 only"></a>
</p>
<p align="center">
  <a href="#first-launch">Get started</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="docs/screenshots/windows-demo.gif">Watch the demo</a> ·
  <a href="docs/guide.md">Guide</a> ·
  <a href="#development-setup">Build</a>
</p>

![JFFI on Windows showing the Tides gallery with Blue harbour selected, an image preview and file details](docs/screenshots/windows-details.webp)

**JFFI** stands for **Just Find Files Instantly**. Browse folders right away or index the drives you want to search. JFFI keeps filenames, paths, sizes and dates in a local database. Sync follows changes as you work. Turn on [Include offline drives](docs/guide.md#search-an-offline-drive) to find which drive holds a file, then reconnect it to open it.

## First launch

Start with a package from **Releases** or [build from source](#development-setup). Check the release notes and [verify your download](docs/signing.md#verify-a-download). Early builds may be unsigned on Windows or ad hoc signed on macOS.

| Platform | Installation |
| --- | --- |
| Windows x64 | Extract the ZIP. Keep `jffi.exe` and `jffi-engine.exe` together and open `jffi.exe`. |
| macOS on Apple Silicon | Open the disk image, drag **JFFI** into **Applications** and open it there. Review [Full Disk Access](docs/guide.md#full-disk-access-on-macos). |

Choose a theme, select drives and start indexing, or choose **Set up later**. Sync can keep running after you close the window. [Manage drives and sync](docs/guide.md#drive-management-and-sync) · [Upgrade from pHiLr](docs/guide.md#upgrading-from-philr) · [Troubleshooting](docs/troubleshooting.md)

Press <kbd>Ctrl</kbd> + <kbd>F</kbd> on Windows or <kbd>⌘</kbd> + <kbd>F</kbd> on Mac. Try `coast ext:jpg` for photos, `"budget final"` for a phrase or `report modified:7d` for recent reports. Save searches you use often. Press <kbd>Space</kbd> to preview a result.

<details>
<summary><strong>See search, previews and the transparency switch</strong></summary>

![JFFI opening Blue harbour, previewing it and filtering the gallery by typing coast](docs/screenshots/windows-demo.gif)

Under **Settings → Appearance**, turn **Frosted glass** off for a solid window. Turn it back on to restore your last setting. The Windows samples use Mint and Clear (38%). The default is Graphite and Balanced (24%).

| Frosted glass on | Frosted glass off |
| :---: | :---: |
| [![Mint accent and Clear transparency](docs/screenshots/windows-glass.webp)](docs/screenshots/windows-glass.webp) | [![Same settings with Frosted glass disabled](docs/screenshots/windows-solid.webp)](docs/screenshots/windows-solid.webp) |

[Windows captures and generation script](docs/media.md) · [macOS gallery and themes](docs/gallery.md) · [Keyboard shortcuts](docs/guide.md#keyboard-shortcuts)

</details>

## Benchmarks

**100,000 files, 25.7 ms to see eight names.** In a warm Windows 11 folder test, File Explorer took **22.1× as long** as indexed JFFI. Files took **13.1×** and Arke **2.6×**. rustyfiles was fastest at **11.3 ms**. Without an index, JFFI took **65.1 ms**.

<picture>
  <source media="(max-width: 600px)" srcset="docs/benchmarks/windows-navigation-compact.svg">
  <img src="docs/benchmarks/windows-navigation.svg" width="100%" alt="Median time to eight names in a 100,000-file folder. rustyfiles 11.3 ms, indexed JFFI 25.7 ms, unindexed JFFI 65.1 ms, Arke 67.9 ms, Files 337.6 ms and File Explorer 566.7 ms.">
</picture>

We timed **Enter to the first captured frame with all eight expected filenames**, 12 times per configuration on the same PC with each window in the foreground. This excludes startup, index creation and work after those names appeared. In the [full unindexed listing test](docs/benchmarks/comparison.md#full-listing-without-an-index), Arke read and sorted every file sooner than JFFI.

**Indexed search** took a median **0.443 ms** in JFFI and **0.422 ms** in Everything across 100,000 generated files. Both returned the same eight paths on every request. This measures running search engines and excludes the UI.

[Methods, all folder sizes and raw data](docs/benchmarks/comparison.md) · [Earlier Windows and Mac tests](docs/benchmarks/history.md)

## Development setup

The desktop app uses Rust and GPUI. A Zig engine maintains the SQLite index. Install Python 3.11.4+, [rustup](https://rustup.rs/) and the [platform build tools](docs/development.md#build-and-test). Run one command from the project folder.

| Platform | Build | Open |
| --- | --- | --- |
| Windows x64 | `.\build.cmd` | `gpui\target\release\jffi.exe` |
| Apple Silicon Mac | `sh build.sh` | `gpui/target/release/JFFI.app` |

The first build downloads and verifies Zig and SQLite if needed. For a separate test profile, see the [development guide](docs/development.md#isolated-development-profile). Maintainers run tests locally before merging [from the command line](docs/releases.md#merge-locally) or [on GitHub](docs/releases.md#merge-on-github).

[Architecture](docs/architecture.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Release process](docs/releases.md)

JFFI’s own code is licensed under [GNU GPL version 3 only](LICENSE). Dependencies and bundled assets retain their [respective licenses](THIRD_PARTY_NOTICES.md).
