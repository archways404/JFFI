# JFFI architecture

JFFI is a local file explorer for macOS and Windows. The desktop app owns the interface and native integration. A separate indexing engine owns the filesystem catalog.

## Repository layout

| Path | Responsibility |
| --- | --- |
| `gpui/` | Rust desktop app built with GPUI. Handles windows, setup, navigation, previews, preferences and native file actions. |
| `indexer/index/` | SQLite schema and migrations, scanning, classification, search and indexed file operations. |
| `indexer/volumes/` | Native volume discovery, display names, mount boundaries and drive identity. |
| `indexer/sync/` | Filesystem events, drive connections, catch-up scans and background reconciliation. |
| `indexer/test/` | Command-line integration tests using Python’s standard library and isolated data. |
| `jffi.py` | Host builds, engine staging, local Mac packaging and test commands. |

[Build instructions](development.md) · [Release process](releases.md)

## Drive setup

The first launch initializes an empty database and a configuration in the user’s `JFFI` directory. Only mounted local drives appear in the walkthrough. The app checks the selected volume again before scanning and processes one drive at a time. Progress comes from the scanner. Completed drives start syncing independently of the remaining queue.

The configuration records whether setup is new, in progress or complete. After an interruption, startup removes unfinished first scans under the scan lock and offers the unindexed drives again. An explicit skip completes setup and leaves drive selection available from the explorer.

## Indexing and search

The engine stores file metadata in SQLite using write-ahead logging. A first scan publishes batches with their filename indexes. A reindex replaces the previous snapshot in one transaction. File contents and generated previews stay outside the catalog. Browsing an unindexed location reads its current directory directly.

The client requests pages and renders visible rows first. A persistent read worker handles folder listings and filename queries. Ranking favors exact and prefix matches. Filters and sorting apply before pagination. Changing a filename refreshes its classification and search keys.

## Background sync and recovery

A process lock limits each database to one background worker. The worker uses FSEvents on macOS and directory change notifications on Windows. The Mac startup volume supports FSEvents replay. Windows can catch up from the existing USN journal on whole NTFS drives when the account can read it. The engine saves a checkpoint with the corresponding database changes and reconciles the tree if the history is unavailable or incomplete.

A disconnected drive keeps its last snapshot. Volume identity allows the same drive to return at another path. Newly connected drives follow the user’s separate discovery policy. The default is to ask before indexing. Pausing sync persists across launches. Starting the worker at login is optional.
