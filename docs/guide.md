# Using JFFI

[Overview](../README.md) · [First launch](#first-launch) · [Search](#search-and-filters) · [Shortcuts](#keyboard-shortcuts) · [Troubleshooting](troubleshooting.md)

Use JFFI to look for a file by name, see where it lives and decide what to do with it. You can browse a folder immediately. To search several drives at once, let JFFI build its local list of files, called the **index**.

| I want to… | Go to |
| --- | --- |
| Find a file when I only remember part of its name | [Search and filters](#search-and-filters) |
| Find out which unplugged drive has a file | [Search an offline drive](#search-an-offline-drive) |
| Get back to a project or a recent file | [Dashboard](#dashboard) · [Tabs](#navigation-and-tabs) |
| Compare two folders or transfer files | [Split view](#work-in-two-folders) · [Copying and moving](#copying-and-moving-files) |
| Look through photos, videos, documents or archives | [Previews and file details](#previews-and-file-details) |
| See what takes up space | [Storage](#storage) · [How folder sizes work](#folder-sizes) |
| Rename several files or reverse a change | [Batch rename](#batch-rename) · [Undo and redo](#undo-and-redo) |
| Choose what JFFI remembers | [Drive management and sync](#drive-management-and-sync) · [Local files](#local-files) · [Recent files](#dashboard) |
| Read logs or move the console | [Developer tools](#developer-tools) |

## First launch

- **macOS** — Drag **JFFI** from the disk image into **Applications**. Open the installed copy so the access check and the login item both refer to the app you plan to use.
- **Windows** — Keep `jffi.exe` and `jffi-engine.exe` in the same folder and run `jffi.exe`.

If you have the source code, follow the [build instructions](development.md#build-and-test) first.

### Personalize JFFI

Try **Dark**, **Light** or **System**, then pick an accent color. The window updates as you make changes. On larger screens, the sample folder shows how a selected file looks. You can try every option before indexing a drive.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/personalize-dark.webp">
  <img src="screenshots/personalize-light.webp" width="100%" alt="Personalize JFFI on macOS with three themes, six accent colors, a frosted glass switch and a transparency slider beside a sample folder">
</picture>

Turn **Frosted glass** off for a solid window. Turn it back on to restore your last amount, or choose **Dense** (10%), **Balanced** (24%) or **Clear** (38%). Drag the slider or use the arrow keys to adjust transparency in 1% steps from 1% to 40%. Dark mode adds a slight tint to keep text readable.

**Reset defaults** restores Dark, Graphite and Balanced. **Continue** saves your choices. If you close the window before continuing, your preview is discarded. Use **Back** to revisit your choices before indexing, or open [Settings → Appearance](#folders-and-appearance) later.

On Windows, [choose your drives](#choose-your-drives) next. On macOS, review disk access first.

### Full Disk Access on macOS

The first time you open JFFI on a Mac, you can grant Full Disk Access before choosing drives. This optional permission lets JFFI access private data across the Mac and can reduce prompts for individual folders. Choose **Continue anyway** to index only the locations macOS already allows.

1. Choose **Open System Settings** and go to **Privacy & Security → Full Disk Access**.
2. Turn on **JFFI**. If it’s missing, choose **Show in Finder** in JFFI and add that copy with **+**. You can also use **Copy app path**, press **⇧⌘G** in the file picker and paste the path.
3. Reopen JFFI if macOS asks. Return to JFFI to check access, or choose **Check again** under **Settings → Indexing**.

The check tries to open the Mail and Messages directories without listing them or reading their contents. It runs again when you return from System Settings. Even after it passes, macOS may still restrict individual items.

**If you grant access later**, leave sync on. Once the check passes, JFFI automatically revisits the folders it couldn’t read. Look for **Checking previously skipped folders** under **Settings → Indexing**. You can keep searching during the check. Paused sync and offline drives catch up when you resume sync or reconnect the drive.

Usually JFFI checks only the skipped paths. When it can’t tell which folders were affected, it checks that location once in the background. You don’t need to start a second scan.

If access changes after an update, confirm that you enabled the installed copy. macOS can treat a new [ad hoc build](development.md#macos-signing) as a different app. If a folder permission prompt is waiting for your response, sync can pause until you answer it.

### Choose your drives

1. In **Choose drives to index**, review the connected local drives. The startup disk is suggested. Select any combination of drives, or choose **Set up later** to browse without indexing.
2. Select **Start indexing**. If you picked more than one drive, the button shows the number of drives instead. Keep the window open while JFFI scans them one at a time. Watch the item count, skipped items, elapsed time and average speed. The first scan has no reliable total yet.
3. Choose **Open JFFI** when the index is ready. Sync starts automatically for each completed drive and continues after the window closes. Enable **Start sync at login** if you want it to start when you sign in.

The index contains names, paths, file types, sizes and timestamps. It stays on this computer. The scanner skips inaccessible locations, Trash or Recycle Bin contents, and other mounted volumes. Select those other drives separately. Symbolic links and junctions are recorded without following their targets.

**Stop indexing** discards the unfinished scan and keeps completed drives. Choose **Review drives** to try again. If setup is interrupted, the next launch offers the remaining drives. After skipping setup, use **Choose drives** on the home screen.

## Drive management and sync

Sync updates the index on this computer. For example, rename a file in Finder or File Explorer and JFFI updates its name in search results. Sync also updates the total size shown for each affected folder. It does not create backup copies or send files to another computer.

Click **Sync active** at the bottom of the window to pause. Click **Sync paused** to resume. Pausing also stops detection of newly connected drives. You can still search the saved list. **Settings → System** has the same controls and the **Start sync at login** option.

If JFFI missed changes, it checks the drive while keeping the previous results available. On the Mac startup drive, JFFI can pick up changes from the history that macOS keeps. On Windows, it can use the change journal of a whole NTFS drive if the current account has permission to read it. When history is missing or incomplete, JFFI checks the drive again. Pausing a check discards the unfinished updates and JFFI tries again when you resume.

### Change what gets indexed

Open **Settings → Indexing**. You can add a whole drive or a single folder here, even if you skipped the first scan.

| Control | What happens |
| --- | --- |
| **Newly connected drives** | **Ask first** is the default. Choose **Index automatically** to include new local drives or **Manual only** to pick them yourself. Previously indexed drives keep syncing. |
| **Reindex** | Manually scan a location again if results are still missing after sync catches up. The previous results stay available until the new scan finishes. The time estimate uses the previous item count and the current scanning speed. |
| **Remove from index…** | Stop syncing one location and remove its results after confirmation. |
| **Reset database…** | After confirmation, clear every indexed location and return to drive selection. A fresh database appears at the same path. |

Removing a location or resetting the database keeps the original files, pins and preferences. Adding a removed location again requires a new scan.

### Search an offline drive

1. Open the menu on the left of the search box and choose **All indexed locations**.
2. Open that menu again and enable **Include offline drives**. Disconnected drives are excluded from search by default.
3. Type part of a filename and check the **Location** column. You can also browse an **Offline** drive directly from the sidebar.
4. Reconnect the drive to preview, open or change a file. The saved list shows the last known state until sync catches up. When the system provides a volume identifier, JFFI can recognize the drive even if its drive letter or mount path changes.

## Local files

| Platform | Profile directory |
| --- | --- |
| macOS | `~/JFFI` |
| Windows | `%USERPROFILE%\JFFI` |

To open the folder, press **⌘L** on macOS or **Ctrl+L** on Windows in a file view, enter the path above and press **Enter**.

| File | What it remembers |
| --- | --- |
| `index.sqlite` | Indexed drives, filenames, folder relationships, types, dates, sizes and paths waiting for another access check on macOS. File contents and generated previews stay out of this database. |
| `config.json` | Setup progress and preferences such as appearance and recent file history settings. |
| `gpui-layout.json` | Column layouts, pins, saved searches, split view folders and recent file paths when enabled. |
| `gpui-session.json` | Folder tabs and pane layout when **Reopen folder tabs** is enabled. |

The folder also holds temporary database files and sync state. Names and paths can reveal private information. Keep the profile out of public bug reports. Use the controls in [Settings](#change-what-gets-indexed) to manage the index while the app or sync is running.

### Upgrading from pHiLr

JFFI is the new name for pHiLr. Pause sync in the old app and quit it before switching. JFFI uses your existing profile in `~/pHiLr` or `%USERPROFILE%\pHiLr` if you don’t already have a JFFI profile. If both exist, JFFI opens the newer location listed above and leaves the old one untouched. The rename alone requires no reindex.

Open JFFI and check your drives in **Settings → Indexing**. Resume sync from the status bar. If you used **Start sync at login**, turn it on in **Settings → System** in the installed copy of JFFI. This replaces the previous login entry. On macOS, [check Full Disk Access](#full-disk-access-on-macos) for **JFFI.app**.

### Updating from an older build

If your index predates [schema 14](development.md), the first write upgrades it in place. Large indexes can take longer. Your selected drives and existing results stay in place. If access is limited during the upgrade, JFFI will check existing locations once after access returns. Builds that predate the new schema can’t use the updated index. To compare builds, use [separate profiles](development.md#isolated-development-profile).

## Dashboard

Open **Dashboard** from the sidebar or press **⇧⌘H** on macOS or **Ctrl+Shift+H** on Windows. Press **Esc** to return to the tab and pane you were using.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/dashboard-dark.webp">
  <img src="screenshots/dashboard-light.webp" width="100%" alt="Dashboard with eight pins and recent files from the Tides sample project">
</picture>

- **Pin a file** by right-clicking it in a folder or search result and choosing **Pin to Dashboard**. Folder pins and [saved searches](#save-a-search) also appear in the sidebar. Use **Show all** to expand a long list.
- **Return to a recent file** by clicking its name. **Show in folder** reveals it in its original location. The list includes the last 20 distinct files opened or previewed in JFFI, newest first. Moving a file outside JFFI can leave a shortcut pointing to its old location.
- **Clear history** with **Remove from Recents** on one item or **Clear list** for all items. This keeps your pins and original files. Clearing the list also resets the folder visits used to rank searches. If you’ve only visited folders, choose **Clear folder history**. Turn off **Settings → System → Remember recent files** to clear both and stop recording activity.
- **Start here every time** with **Settings → System → Open Dashboard on launch**. If you also restore tabs, they stay open behind Dashboard.

## Folders and appearance

Pin a folder from the toolbar or its context menu. Drag folders to reorder them under **Pinned**. Right-click a pin to change its label or open it in a tab, window or the other pane. A custom label leaves the folder name on disk unchanged. Clear the label to see the folder name again.

When you rename a folder in JFFI, its pins, breadcrumbs, navigation history and open or recently closed tabs follow the change across windows. Undo and redo update those paths too. Queued transfers keep the destinations chosen when they were added.

Open **Settings → Appearance** to adjust all windows and panes. Choose **Dark** or **Light** to keep a fixed theme. Choose **System** to follow macOS or Windows automatically. Changes here take effect immediately. **Reset defaults** restores only the theme, accent and glass settings.

[Compare the three themes](gallery.md#themes) · [See System mode with the Mint accent](screenshots/appearance-system.webp)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/appearance-dark.webp">
  <img src="screenshots/appearance-light.webp" width="100%" alt="JFFI appearance settings on macOS with theme, accent color and glass controls above zoom, folder icons, motion, row spacing and thumbnails">
</picture>

| Setting | What to try |
| --- | --- |
| **Default folder icon** | **Automatic** recognizes names such as Downloads, Images and Music. Right-click one pin and choose **Folder icon** to override it, or **Use default** to reset it. Saved searches keep their search icon. |
| **File thumbnails** | Show previews in [Gallery](screenshots/gallery-light.webp) and the [inspector](screenshots/inspector-light.webp). |
| **Accent color** | Choose Graphite, Mint, Lagoon, Violet, Rose or Amber for selected files, focus rings and controls. |
| **Frosted glass** | Turn off the blur for a solid window or adjust [transparency](#personalize-jffi) with the slider or a preset. |
| **Row spacing** | Choose **Compact** to see more files at once without shrinking the text. |
| **Reduce motion** | Switch tabs, change views and open panels instantly. The app also follows the system’s reduced motion preference. |
| **Interface zoom** | Scale the text, icons, controls and rows together from 70% to 140% in 10% steps. Click the percentage to reset to 90%. |

On macOS, the Dock icon follows the light or dark appearance while the app runs. Finder and the Windows executable use the default transparent icon. Look beside sync for the version and build number. For example, `v1.0.0beta:b1.g96715da19e0c` identifies beta build 1 of version 1.0.0. The characters after `.g` identify the source revision. Development builds show `v1.0.0 B1 dev`. Hover over the label for their revision when available.

### Folder sizes

The **Size** column shows each indexed folder’s saved total as soon as the listing loads. When upgrading an older index, JFFI calculates the totals from the existing entries once. Sync updates affected folders and their parents when a file changes, moves or disappears. If sync is paused or a drive is offline, you see the last indexed values.

The total adds up the sizes of files in the folder and its subfolders. A disk image can report its full capacity while using much less space. Two paths can also refer to the same data. Use [Measure on disk](#storage) for the space those files occupy. The drive’s capacity bar shows how much space is free.

## Search and filters

### Find a file by name

1. Open a folder and press **⌘F** on macOS or **Ctrl+F** on Windows. Type the parts of the filename you remember. Search checks filenames only. A word inside a document will only match if it’s also in the name.
2. Open the menu on the left of the search box to choose where to look. Use **All indexed locations** for a broad search or **This folder and subfolders** to narrow it to one project. You can also [include disconnected drives](#search-an-offline-drive).
3. Press **Down** or **Enter** to select the first result, then **Space** to preview it. Click a result’s **Location** to select it in its folder. Use Back to return to the results.

The sidebar file types search all indexed locations. The filter button beside the folder path narrows the current folder’s contents. In an unindexed folder, **This folder** checks only its immediate contents. Press **F5** for a fresh listing.

### How results are ranked

Type `budget final` to find `Budget 2026 final.pdf` and `Final budget.xlsx`. Both words must appear in the same name. To keep them together in that order, type `"budget final"`. Add other words or filters outside the quotes, as in `client "budget final" ext:pdf`. Capitalization and equivalent ways of storing an accent match, so `årsrapport` finds `Årsrapport.pdf`. An accented letter still differs from its unaccented counterpart.

Indexed search puts exact names first, followed by names beginning with the phrase, names containing it, and names with the words separated or reordered. Within each group, recent files come first, then frequently visited folders and their immediate contents. A folder qualifies after two visits in the last 64 folder changes. Up to eight folders count, and this visit history ends when you quit. Click a column heading to sort by that column instead.

The menu on the left of the search box has two optional switches.

- **Fuzzy matching** allows one typo per word of at least four characters. For example, `bugdet` can find `Budget.pdf`. A missing, extra or replaced letter counts as one typo, as does swapping two neighboring letters. These matches appear last. Quoted phrases keep their spelling.
- **Hide caches and dependencies** hides `.git`, `.cache`, `Caches`, `DerivedData`, `node_modules`, `__pycache__` and `.venv` folders and their contents from indexed results. The index stays intact. To look inside one of them, open it and choose **This folder and subfolders**.

### Find a file when you forget the name

Suppose you remember exporting a large movie. Choose **All indexed locations**, then use **Search by extension…** and **Search by size…** in the search menu, or type `ext:mov size:>=40MB`. Click the **Size** heading to sort, then preview likely matches.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/search-dark.webp">
  <img src="screenshots/search-light.webp" width="100%" alt="The Large videos search finds 16 MOV files and shows their locations, modification dates and sizes">
</picture>

| Try this | What you get |
| --- | --- |
| `ext:pdf` | Files with the exact extension `.pdf` |
| `sunset ext:jpg size:>=1MB modified:7d` | JPGs with “sunset” in the name, at least 1 MB, modified within the last seven calendar days |
| `size:0` | Empty files |
| `size:1KB..5MB` | Files between 1 KB and 5 MB, including both endpoints |
| `modified:today` or `modified:yesterday` | Items changed on the specified local calendar day |
| `modified:2026-01-01..2026-01-31` | Items modified during January 2026 |

Use `<`, `<=`, `>` or `>=` for one boundary. Size filters apply to files and use 1,024 bytes per KB. Dates use local time. **Clear filters** keeps the filename you entered.

The footer shows the number of matches. **100+ items** means JFFI is still counting. Hover over the count to see which items are on screen. Sorting and filters apply to the full result set. [Selection commands have different limits](#columns-and-selection).

### Save a search

Use the bookmark in the search field, **⇧⌘S** on macOS or **Ctrl+Shift+S** on Windows. A pin keeps the search area, words, filters, matching options, sort order and offline preference. It runs the search again each time you open it. For example, a pin with `modified:7d` always looks back seven calendar days from the day you open it.

Right-click the pin to rename it, reorder it or open it in another tab, pane or window. Only searches you pin are written to the sidebar layout.

## Navigation and tabs

The top row puts the view and window controls to the right of search. In split view, each pane has its own search box and view controls. Tabs have the full row below. When space is tight, look for **View** and **Open in new window** in the file toolbar or its **…** menu.

Use **+** after the last visible tab to duplicate the current tab in that pane. Choose **All tabs** (the down arrow) to find tabs that no longer fit. The menu shows the parent folder where available. Switching tabs or resizing the pane brings the selected tab into view.

In the toolbar below the path, click the blue folder with a plus to create a folder or the green page with a plus to create a text document. Hover over an icon to see its action and any shortcut. Select items to cut, copy or rename them. The red trash button asks for confirmation before moving the selection to Trash or the Recycle Bin. Open a writable folder to paste.

Each pane fits as many commands as it can. The **…** menu appears only when some commands don’t fit and lists just those commands. **Filter** stays on the right. Look next to it for **Sort by** and **Columns** in Details view or **Thumbnail size** in Gallery view.

Right-click **Back** or **Forward** to jump through the current tab’s folders and searches. Back leaves a filtered view. Forward returns to its results, selection and scroll position.

If sync detects that the indexed folder you’re viewing has disappeared, JFFI opens the nearest parent it can still find. If none remain, it opens the indexed location. A search limited to the missing folder clears so it won’t search a wider area. A search across all locations stays active.

Click a parent folder in the address bar to go there. Middle-click or Ctrl+click to open it in a new tab. If the path is too long, the **…** menu lists earlier folders. Click the current folder to edit its path.

Hover over a result’s location for its full path. Middle-click a file in search results to reveal it in a new tab.

**Settings → System → Reopen folder tabs** restores up to 32 tabs per pane from the last window you close, including split position, sort order and Details or Gallery view. This is off by default. It saves folder paths locally, excludes searches and selections, and skips unavailable folders. Turning it off deletes the saved session.

Drag tabs to reorder them within a pane. Right-click a tab to duplicate it, move it to a new window, close a group of tabs or reopen a closed tab. Each pane remembers the last ten closed tabs.

### Work in two folders

1. Open the first folder and press **F3** to split the window. You can also right-click a pinned folder and choose **Open in other pane**.
2. In the other pane, open the second folder. Each pane has its own search, tabs and view. Choose **Gallery view** in one to compare previews against a list in the other.
3. Press **F6** to switch panes. Drag the divider to resize them or double-click it to reset the split. Press **F3** again to return to one pane.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/split-view-dark.webp">
  <img src="screenshots/split-view-light.webp" width="100%" alt="The Tides folder and its photo gallery in separate panes">
</picture>

To transfer a selection, first check the destination path in the other pane. See [Copying and moving files](#copying-and-moving-files).

#### Save destinations for Split

Open **Settings → Split view**. Choose **Add folders…** to select several folders at once, or **Add current folder** to save the folder you were browsing. Use the up and down arrows to change the order. The **×** removes a shortcut and leaves the folder and its files untouched.

For example, save **Images**, **CS2** and **Archive**, then select a file in Downloads and press **F3**. Downloads keeps the selection on the left. The saved folders open as tabs on the right, with the first available one active. To choose another destination, click its tab and press **F6** to return to the source. Check the path before using **Shift+F5** to copy or **Shift+F6** to move between indexed folders.

Edits take effect the next time you open Split. JFFI checks the saved paths then and skips unavailable folders. If a folder moves, remove its old shortcut and add the new one. With an empty list, Split duplicates your current tab. **Open in other pane** and restoring a saved session still use their own destinations.

## Previews and file details

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/preview-dark.webp">
  <img src="screenshots/preview-light.webp" width="100%" alt="Quick Look fits a complete image inside the window">
</picture>

Select a file and press **Space**. Photos and videos open with the whole frame visible, including portrait recordings. Audio and video start paused and stop when you change files or close Quick Look. Playback uses the codecs available on your computer. Choose **Open file** if a recording needs another player.

PDFs open in **Fit page**. Each page keeps its own shape and orientation. Choose **Fit width** for larger text and scroll to read down the page. Press **0** to see the full page again.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/document-dark.webp">
  <img src="screenshots/document-light.webp" width="100%" alt="The first page of the Tides project brief fits inside Quick Look with its page controls above.">
</picture>

On macOS, JFFI uses the system Quick Look viewer for Office and iWork files, rich text and additional image formats such as HEIC and TIFF. Word-processing documents start in an A4-sized view with **Fit width** available. The file’s viewer controls the layout and scrolling, so page breaks can differ from the original application.

Press Space on a CSV or TSV to preview it as a table. Row 1 stays visible as you scroll. Use Shift+Left or Shift+Right to move across columns. **Text** shows the original field values and **Ctrl+F** searches the text preview. Tables show up to 5,000 complete rows and 32 columns from the first 256 KiB. Long cell previews end in an ellipsis.

An amber zippered document marks a ZIP file. A purple stack with a strap marks a RAR file. Press **Space** on a ZIP to browse its directory without extracting files. Quick Look reads up to 10,000 directory records or 4 MiB of directory metadata plus fixed read-ahead. Partial previews are labeled.

With thumbnails enabled, Gallery and the inspector show the first page of local PDFs up to 8 MiB. Indexed files in view share path lookups. Each pane decodes at most three thumbnails at a time.

Quick Look sharpens a zoomed PDF page in the background once you stop zooming. It keeps your place while the new image loads and limits each rendered page to 4,096 pixels per side and 32 MiB of pixel data.

The inspector shows photo dimensions, aspect ratio and available camera information. Select several items for counts, combined size and the most common file types.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/inspector-dark.webp">
  <img src="screenshots/inspector-light.webp" width="100%" alt="The details pane beside a selected photo shows its dimensions, file type and size.">
</picture>

## Columns and selection

Right-click a blank area for the full folder menu. To keep your current selection, open **Sort by** or **Columns** from the toolbar or its **…** menu.

Folder rows default to Name, Size, Type and Modified. Right-click a column heading to choose columns, or drag it to reorder. Drag a divider to resize neighboring columns. Double-click to reset the pair. Folder and search widths are saved separately for the main pane. Choose **Reset columns** from a search heading to restore Name, Location, Modified and Size. Narrow panes keep the location visible first.

Indexed folders and search results scroll as one list in Details and Gallery. Once the count is ready, drag the scrollbar to any part of the list. JFFI reads ahead as you scroll and keeps selected files available when they move off screen. Home and End jump to the first and last matching items. Show in folder uses the folder’s current sort order.

Shift-click selects the entire range between two files. Ctrl+A selects all matches and Ctrl+I inverts the selection. These commands can fetch up to 20,000 indexed items. Press Escape to cancel a selection in progress. For a larger set, narrow the filter first.

Transfer pause and cancel take effect between indexed batches of up to 64 items or individual Windows Shell operations.

## Copying and moving files

In [split view](#work-in-two-folders), open two indexed folders. Check the destination path, then select items in the source pane. Use **Shift+F5** to copy or **Shift+F6** to move them to the other pane. Use [Undo](#undo-and-redo) in the source pane to reverse an indexed copy or move. A queued transfer keeps its original destination even if you open another folder.

Drag files near the top or bottom of a list or gallery to scroll toward a destination. The closer you get to the edge, the faster it scrolls. Escape cancels an internal file drag.

On Windows, right-click a file and choose **Open with…** to pick an app. **Copy Path** copies a single path without quotes. With several items selected, **Copy as path** quotes each one.

On Windows, copy files and folders from a local drive into an indexed folder using Ctrl+V, drag and drop, or Shift+F5 in split view. A drop into the index from an unindexed folder always copies. The originals stay in place. The indexer checks queued items again before copying and preserves existing destination files. Use File Explorer for links, cloud placeholders and network paths.

When names collide during a copy, the transfer bar offers **Skip** and **Keep both**. Unrelated items copy once. Expand a group of conflicts to choose which copies to keep. Keep both retries only those items under unused names. Existing folders are never merged. Later jobs stay queued until you choose.

## Storage

Open **Storage** in the sidebar to see used and available space reported by each local drive. Network drives appear separately. To look inside one project, right-click an indexed folder and choose **Analyze storage**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/storage-dark.webp">
  <img src="screenshots/storage-light.webp" width="100%" alt="Indexed folder sizes for the Tides project with Footage ranked first">
</picture>

In this example, **Footage** contains 1.3 GB across 13 files. The 61.8% beside it refers to its share of the Tides project. To identify a specific movie, select **Footage**, then **Largest files**.

Choose **Location** to change the drive or folder. Switch between **Folders** and **Largest files** to see up to 12 items in each view. Select a file to reveal it in its containing folder. Use **Alt+Up** for the parent and **F5** to refresh.

| Question | View |
| --- | --- |
| How large are these files? | **File size** uses the saved lengths, even offline. The folder totals appear first while JFFI ranks individual files. |
| How much space do these files use here? | **Measure on disk** checks how much space the connected drive has allocated to the indexed files. A whole drive can take a while. Choose **Cancel** to stop. |
| Have the files changed since I checked? | Choose **Measure again**. Switch between **File size** and **On disk** to compare the rankings for the same location. Changing location or refreshing clears the measurement. |

For example, a disk image with a 10 GB capacity might use only 2 GB on disk. Two hard links are two names for one file. **File size** counts each name, while **On disk** counts that file once across the selected location. Files JFFI can’t measure are marked separately.

Clones and snapshots can share disk space. Deleting a file may free less space than **On disk** shows. The measurement covers indexed regular files only and leaves out folder metadata, unindexed data and snapshots. [Why the totals differ](troubleshooting.md#folder-sizes-dont-add-up)

## Batch rename

Select 2–2,000 files or folders in one folder and press F2. Use Number, Prefix, Suffix or Replace, then inspect the proposed names before pressing Rename. Numbering follows the visible sort order. A starting value such as `001` pads numbers with zeroes. The last file extension stays intact. Names that would overwrite existing items are rejected, including swaps.

The app checks the selected items again before applying a change. Batch rename works in indexed folders and in unindexed Windows folders. Open the containing folder first when working from search results.

## Undo and redo

Use the arrows in the footer of the pane where you started the action. Press **⌘Z** and **⇧⌘Z** on macOS, or **Ctrl+Z** and **Ctrl+Y** on Windows. The same history works across tabs in that pane until you close it.

| Action | What Undo does |
| --- | --- |
| Rename one item or a batch | Restores the previous names. |
| Move between indexed folders | Moves the items back to their original folder. |
| Create a file or folder in an indexed location | Moves the unchanged item to Trash or the Recycle Bin. |
| Copy into an indexed folder | Moves the new copy to Trash or the Recycle Bin. The source stays in place. |
| Move an indexed item to Trash or the Recycle Bin | Restores that exact item if the system returned a verifiable location and its original name is free. |

Redo for a creation or copy restores the item from Trash or the Recycle Bin. Emptying it can make that action unavailable. Operations handled entirely by the Windows Shell fall outside this history.

JFFI checks the file and parent folder before reversing a change. For example, if you edit a document inside a copied folder, Undo leaves that folder in place. If the original name is occupied, move the conflicting item aside and retry. After a partial transfer, you can retry the remaining items. Right-click a history arrow and choose **Remove from history** to skip a blocked action without touching the files.

Each direction keeps up to 20 actions and 20,000 items, always keeping the newest batch together. A new successful recorded action clears redo. Restoring a very large folder can leave older actions on individual files inside it unavailable.

## Developer tools

Press **F12** or click the terminal icon at the bottom right to open the console. **Performance** shows timing information, **State** shows the current view and preferences, and **Errors** lists recent problems in this window. In a narrow console, click the current source name to switch views.

In **Settings → Developer**, choose **Left**, **Bottom** or **Right**. **Expand window for console** uses available screen space to keep your file view the same size. A maximized or full-screen window keeps its bounds. A narrow window can place the console below the files. Drag the divider to resize the console or double-click it to reset the size. Press **F12** again to close it. The window returns to its previous size unless you moved or resized it while the console was open.

Turn on **Developer mode** to see **Activity**, **Engine** and **Sync**. Filter the output, pause the display while you read, wrap long lines or copy the matching lines. Pausing the display leaves file sync running. The output can include private paths and filenames. Check it before sharing. Turning Developer mode off clears the captured activity and engine output from memory. It leaves the background worker’s log on disk.

## Keyboard shortcuts

On macOS, use Command for the primary shortcuts, including **⌘L** for the path, **⌘F** for search, **⌘T** for a new tab and **⌘,** for Settings. Use **⌘R** to refresh the drive list during setup. The table uses Windows key names.

### Paths and search

| Keys | Action |
| --- | --- |
| Ctrl+Shift+H | Open Dashboard or return to the active pane. |
| Ctrl+L, Alt+D or F4 | Enter a folder path or a file path to select that file in its folder. Relative paths start in the active pane. Use `..` for the parent and `~` or `%USERPROFILE%` for home. |
| Tab / Shift+Tab in the address | Show matching folders. Cycle with Tab or the arrow keys, click to finish typing a path, or press Enter to navigate. Escape restores the original text. |
| Alt+Left / Right / Up | Go back, forward or up. |
| Ctrl+E or Ctrl+F | Focus search. Down or Enter selects the first result. |
| Ctrl+Shift+F | Switch between the current folder and all indexed locations. |
| Ctrl+Shift+S | Pin or unpin the current search or folder filter. |

### Tabs, windows and views

| Keys | Action |
| --- | --- |
| Ctrl+T / Ctrl+W / Ctrl+Shift+T | Duplicate, close or reopen a tab. |
| Ctrl+Tab / Ctrl+Shift+Tab | Switch to the next or previous tab in the current pane. |
| Ctrl+Shift+PageUp / PageDown | Move the active tab left or right. |
| Ctrl+Enter / Ctrl+Shift+Enter | Open the selected folder in a new tab or window. For a file in search results, reveal it in its folder. |
| Ctrl+N | Open the current view in a separate window. |
| Ctrl+Shift+N / Ctrl+Alt+N | Create a folder or an empty text document. Type a name and press Enter to save, or Escape to cancel. |
| F3 / F6 | Toggle split view or switch panes. |
| Shift+F5 / Shift+F6 | Copy or move the selection into the other pane. Use Ctrl+Z in the source pane to undo an indexed transfer. |
| Ctrl+Alt+Left / Right / 0 | Resize or reset the split. Double-click the divider to reset it. |
| Ctrl+G / Alt+P | Toggle gallery or the single-pane inspector. |
| Ctrl+plus / Ctrl+minus / Ctrl+0 | Zoom the whole interface in, out or back to 90%. On macOS use ⌘+, ⌘− and ⌘0. The equals key also zooms in. |
| Ctrl+wheel | Cycle between Details and five thumbnail sizes. You can also choose a size from the Gallery toolbar. |

### Quick Look

| Keys | Action |
| --- | --- |
| Space / Left / Right | Open or dismiss Quick Look, or move between files across result pages. |
| K / M in audio or video | Play or pause / mute or unmute. Click the picture to play or pause. |
| J / L in audio or video | Skip back or forward 10 seconds. Drag the timeline to seek. |
| Scroll or Up / Down in a PDF | Turn pages. When zoomed in, scroll to the edge of the page before turning it. |
| Ctrl+wheel or pinch in Quick Look | Zoom an image or PDF at the pointer. Double-click a photo to toggle between fit and 200%. |
| + / - / 0 | Zoom in, zoom out or reset the image or PDF. Drag to pan while zoomed. |
| 1 in an image preview | Switch between actual pixels and fit, accounting for display scaling. |
| R / Shift+R in an image preview | Rotate right or left by 90°. Rotation resets when you leave the image and never changes the file. |
| Ctrl+F in a text preview | Find within the preview. Enter and Shift+Enter move between matches. Escape closes Find first. |
| Enter / Backspace in a ZIP | Browse folders inside the archive or return to the parent. |
| Ctrl+G in a PDF | Enter a page number. Page Up / Down turn pages, Home / End jump to the first or last page. |

### Selection and file actions

| Keys | Action |
| --- | --- |
| Type in the file list | Select by name across the current indexed folder, including files outside the current view. Repeat an initial to cycle matches. Backspace edits the prefix and Escape clears it. |
| Home / End | Jump to the first or last item in the folder or indexed search. |
| Ctrl+A / Shift+Home / Shift+End | Select all or extend the selection to the first or last item. Works across [indexed folders and search results](#columns-and-selection). |
| Drag in empty space | Select a rectangle. Start beside a filename, in the left gutter or between thumbnails. Shift adds, Ctrl toggles and Escape cancels. Drag near the top or bottom to scroll. |
| Ctrl+Shift+click | Add a range from the selection anchor without clearing other ranges. |
| Ctrl+I / Ctrl+Shift+A | Invert the selection or clear it without changing the clipboard. |
| Ctrl+Shift+C on Windows | Copy each selected path in quotes, one per line in display order. |
| Ctrl+Shift+D | Duplicate selected files and folders in place, keeping the clipboard intact. |
| F2 | Rename the selected item in place or preview a batch rename. The file extension stays outside the initial selection. Enter saves and Escape cancels. |
| Tab / Shift+Tab while renaming | Save and edit the next or previous name in the original order. Unchanged names are skipped. A conflict keeps the editor open for correction. |
| Ctrl+Z / Ctrl+Y | Undo or redo a [supported file action](#undo-and-redo) in the active pane. Ctrl+Shift+Z also redoes. |
| Shift+F10 | Open actions for the selection, or the folder menu if nothing is selected. |
| Ctrl+, / F12 | Open settings or toggle developer tools. |
