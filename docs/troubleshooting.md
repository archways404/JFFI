# Troubleshooting JFFI

[Overview](../README.md) · [User guide](guide.md) · [Keyboard shortcuts](guide.md#keyboard-shortcuts) · [Build help](development.md#build-and-test)

Start with the symptom you see. Most search problems can be checked without rebuilding the index.

| What happened? | First check |
| --- | --- |
| A search comes back empty | [Where JFFI is looking](#i-cant-find-a-file) |
| A new or renamed file is missing | [Sync status](#changes-havent-appeared) |
| A drive is disconnected or missing | [Drive selection](#my-drive-is-missing-or-offline) |
| macOS asks for access again | [The installed copy](#macos-keeps-asking-for-access) |
| A folder looks larger than the disk | [File sizes and free space](#folder-sizes-dont-add-up) |
| A preview is blank or a video will not play | [Preview support](#a-file-wont-preview) |
| A selection or transfer stops early | [Selection and transfer limits](#i-cant-select-or-transfer-everything) |
| Undo fails or is unavailable | [Restoring a file safely](#undo-is-unavailable-or-stops-partway) |

## I can’t find a file

1. Open a folder. From the menu on the left of the search box, choose **All indexed locations**. If the drive is disconnected, enable **Include offline drives** there too.
2. Clear file type, size and date filters. Turn off **Hide caches and dependencies** if the file is in a generated folder. Try `budget final` for `Budget 2026 final.pdf`. Remove quotation marks if the words have other text between them.
3. Check accents and spelling. `årsrapport` finds `Årsrapport.pdf`, but `a` and `å` are different letters. **Fuzzy matching** can help with one typo per word of at least four letters. [Search examples](guide.md#how-results-are-ranked)
4. Open **Settings → Indexing**. Check that the drive or a folder containing the file is listed and that its first scan has finished. If it is missing, add it. In an unindexed folder, local filtering only checks the items directly inside it.

The index covers names and file details. To find a word inside a text file you already located, preview it with **Space** and use **⌘F** on macOS or **Ctrl+F** on Windows.

## Changes haven’t appeared

- **Sync paused** or **Sync stopped** — Click the status at the bottom of the window to resume. A deliberate pause persists across launches.
- **Checking drive…** or an increasing number of items checked — The previous list is still available while JFFI catches up. Let the check finish before starting a new scan.
- **Sync active** — Verify that the file is in an indexed location. Open the containing folder and press **F5** to refresh the view. If the listing remains out of date after sync catches up, use **Settings → Indexing → Reindex** for that location.

If changes only appear after you launch JFFI, check **Settings → System → Start sync at login**. After moving the app, open the copy you intend to use and check that setting again.

## My drive is missing or offline

An **Offline** label means you are browsing a saved list. Reconnect the original drive to open files. Check that the drive appears in Finder or File Explorer, then use **Refresh drives** in **Settings → Indexing**.

The initial setup lists mounted local drives. To add just one folder, use **Settings → Indexing** after setup. A drive mounted inside another drive counts as a separate location. To include it in searches, index it separately.

## macOS keeps asking for access

Open the copy in **Applications**. Under **Settings → Indexing**, use **Show in Finder** to identify that exact copy. In **System Settings → Privacy & Security → Full Disk Access**, check that the same copy is enabled. Reopen JFFI if macOS asks and choose **Check again**.

An update signed locally can change the app’s identity. Only you can approve [Full Disk Access](guide.md#full-disk-access-on-macos) for that copy. Once the check passes, sync automatically revisits skipped folders, even if the files haven’t changed.

If files are still missing, make sure the drive is connected and sync is active. Give the background check up to a minute to start, then wait for **Checking previously skipped folders** to finish. Small checks may finish before you see the message. If JFFI can’t confirm access or you still see gaps, use **Reindex** for that location. macOS can still restrict individual items.

## Folder sizes don’t add up

For available space, use the capacity bar in **Storage**. For the files contributing to a folder total, right-click the folder and choose **Analyze storage**.

Select **Measure on disk**, then compare **On disk** with **File size**. Reconnect offline drives first. This measurement is a snapshot of indexed files. Use **Measure again** after a large change.

A large disk image can reserve space it has not used yet. Several paths can also refer to the same underlying data. In the other direction, a scan can skip protected items. Deleting a folder may free a different amount of space from the number in the **Size** column.

## A file won’t preview

Check that the drive is connected and that the file opens in its usual application. For missing thumbnails, check **Settings → Appearance → File thumbnails**. Select the file and press **Space** to try [Quick Look](guide.md#previews-and-file-details).

Audio and video start paused. Press **K** to play. If the recording needs a format your system cannot play, choose **Open file** and use a compatible player. A partial ZIP or table preview means JFFI reached a preview limit. Open the original to see the rest.

## I can’t select or transfer everything

- **Search results** — Hover over the footer count. Select All applies to loaded results. In an indexed folder, a selection can load additional pages up to 20,000 items. Narrow the search or folder filter to work in smaller groups.
- **Split view** — Open a destination folder in the other pane and wait for it to load. On macOS, use indexed folders on both sides for pane transfers. On Windows, use **Shift+F5** to copy from an unindexed local folder into an indexed folder.
- **A name is already in use** — Choose **Skip** or **Keep both** to resolve the conflict. Pending transfers wait for your choice. Existing folders are never merged.

### Undo is unavailable or stops partway

Use the pane where the action started. If the original name is taken, move the other item aside and retry. If JFFI detects a changed file or folder, check the contents before moving it yourself. Restoring a deleted item requires the original item to still be in Trash or the Recycle Bin. When the system doesn’t provide a verifiable location, use **Put Back** in Finder or **Restore** in the Recycle Bin. [What Undo covers](guide.md#undo-and-redo)

## If you still need help

Record the operating system, the build label next to sync (such as `v1.0.0:b1.g96715da19e0c`), the steps you took and what appeared instead. Hover over the label for the commit when available. Use sample filenames and remove private paths from screenshots. The [local profile](guide.md#local-files) contains names and paths, so leave it out of a public report.
