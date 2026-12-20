use super::{
    Clipboard, Context, Engine, Explorer, FileActions, HashSet, IndexedPath, Key, Source,
    checked_path, engine,
};
use gpui::{AppContext, PromptButton, PromptLevel, Window};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE},
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                CFSTR_PREFERREDDROPEFFECT, DROPFILES, DragQueryFileW, HDROP, SHOP_FILEPATH,
                SHObjectProperties,
            },
        },
    },
    core::PCWSTR,
};

pub(super) fn properties(path: &Path) -> engine::Result<()> {
    let name: Vec<_> = dunce::simplified(path)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    unsafe {
        SHObjectProperties(
            Some(GetActiveWindow()),
            SHOP_FILEPATH,
            PCWSTR(name.as_ptr()),
            PCWSTR::null(),
        )
        .ok()
        .map_err(|e| format!("Cannot show Properties. {e}"))
    }
}

fn open_with_result(result: windows::core::Result<()>) -> engine::Result<()> {
    use windows::Win32::Foundation::{E_ABORT, ERROR_CANCELLED};
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() || e.code() == E_ABORT => Ok(()),
        Err(e) => Err(format!("Cannot show Open with. {e}")),
    }
}

// The picker runs a modal message loop. Keep it on its own STA so GPUI
// can continue to service messages from the dialog to its owner.
pub(super) fn open_with(path: PathBuf, cx: &Context<Explorer>) -> gpui::Task<engine::Result<()>> {
    use windows::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{OAIF_EXEC, OPENASINFO, SHOpenWithDialog},
    };

    let owner = unsafe { GetActiveWindow() }.0 as usize;
    let dialog = std::thread::Builder::new()
        .name("open-with".into())
        .spawn(move || {
            if owner == 0 {
                return Err("No active window for Open with.".into());
            }
            let name = windows::core::HSTRING::from(dunce::simplified(&path).as_os_str());
            let info = OPENASINFO {
                pcszFile: PCWSTR(name.as_ptr()),
                pcszClass: PCWSTR::null(),
                oaifInFlags: OAIF_EXEC,
            };
            let result = unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                    .ok()
                    .map_err(|e| e.to_string())?;
                let result = SHOpenWithDialog(Some(HWND(owner as *mut _)), &info);
                CoUninitialize();
                result
            };
            open_with_result(result)
        });
    cx.background_spawn(async move {
        dialog
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "Windows Open with dialog interrupted.".to_string())?
    })
}

fn file_list<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<u8> {
    let mut bytes = vec![0; size_of::<DROPFILES>()];
    bytes[..4].copy_from_slice(&(size_of::<DROPFILES>() as u32).to_le_bytes());
    bytes[std::mem::offset_of!(DROPFILES, fWide)] = 1;
    for path in paths {
        bytes.extend(
            dunce::simplified(path)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .flat_map(u16::to_le_bytes),
        );
    }
    bytes.extend([0, 0]);
    bytes
}

fn effect(copy: bool) -> [u8; 4] {
    if copy {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_MOVE
    }
    .0
    .to_le_bytes()
}

// The caller owns movable global memory until SetClipboardData succeeds.
struct Block(HGLOBAL);
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

impl Block {
    fn new(bytes: &[u8]) -> windows::core::Result<Self> {
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
            let dst = GlobalLock(block.0);
            if dst.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
            let _ = GlobalUnlock(block.0);
            Ok(block)
        }
    }

    fn publish(self, format: u32) -> windows::core::Result<()> {
        unsafe {
            SetClipboardData(format, Some(HANDLE(self.0.0)))?;
        }
        std::mem::forget(self);
        Ok(())
    }
}

struct Open;
impl Open {
    // Hold the clipboard lock from the sequence check through publication.
    // A copy in another program while the paths were resolving must win.
    fn replace(owner: HWND, expected: u32) -> engine::Result<Self> {
        if owner.is_invalid() {
            return Err("No active window for the clipboard.".into());
        }
        unsafe {
            OpenClipboard(Some(owner)).map_err(|e| format!("Cannot open the clipboard. {e}"))?;
        }
        let open = Self;
        if !matches_sequence(expected, sequence()) {
            return Err("The clipboard changed. Select the items again.".into());
        }
        unsafe {
            EmptyClipboard().map_err(|e| e.to_string())?;
        }
        Ok(open)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub(super) fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub(super) fn matches_sequence(expected: u32, actual: u32) -> bool {
    expected != 0 && expected == actual
}

pub(super) struct PathText(Vec<u8>);

impl PathText {
    pub(super) fn new(paths: &[PathBuf], quoted: bool) -> engine::Result<Self> {
        if paths.is_empty() || (!quoted && paths.len() != 1) {
            return Err("Select files or folders first.".into());
        }
        let mut bytes = Vec::new();
        for path in paths {
            let text = dunce::simplified(path)
                .to_str()
                .filter(|text| !text.is_empty() && !text.contains(['\0', '\r', '\n', '"']))
                .ok_or("The path cannot be represented as text.")?;
            if !bytes.is_empty() {
                bytes.extend_from_slice(b"\r\0\n\0");
            }
            if quoted {
                bytes.extend_from_slice(b"\"\0");
            }
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            if quoted {
                bytes.extend_from_slice(b"\"\0");
            }
        }
        bytes.extend([0, 0]);
        Ok(Self(bytes))
    }

    pub(super) fn publish(self, expected: u32) -> engine::Result<()> {
        let data = Block::new(&self.0).map_err(|e| e.to_string())?;
        let _open = Open::replace(unsafe { GetActiveWindow() }, expected)?;
        data.publish(CF_UNICODETEXT.0.into())
            .map_err(|e| format!("Cannot copy paths to the clipboard. {e}"))
    }
}

#[derive(Default)]
pub(super) struct Export {
    owner: HWND,
    sequence: u32,
    paths: Vec<(Key, PathBuf)>,
}

impl Export {
    pub(super) fn current(&self) -> bool {
        matches_sequence(self.sequence, sequence())
    }

    fn replace(&mut self, copy: bool) -> engine::Result<()> {
        let data = if self.paths.is_empty() {
            None
        } else {
            let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
            if format == 0 {
                return Err("Cannot register the clipboard drop effect.".into());
            }
            let files = file_list(self.paths.iter().map(|(_, path)| path.as_path()));
            Some((
                format,
                Block::new(&effect(copy)).map_err(|e| e.to_string())?,
                Block::new(&files).map_err(|e| e.to_string())?,
            ))
        };
        let _open = Open::replace(self.owner, self.sequence)?;
        if let Some((format, preference, files)) = data {
            // Publish the effect first so a failed cut cannot silently become a copy.
            if let Err(e) = preference
                .publish(format)
                .and_then(|_| files.publish(CF_HDROP.0.into()))
            {
                unsafe {
                    let _ = EmptyClipboard();
                }
                return Err(format!("Cannot publish the file selection. {e}"));
            }
        }
        self.sequence = sequence();
        Ok(())
    }

    pub(super) fn clear(mut self) -> engine::Result<()> {
        self.paths.clear();
        self.replace(false)
    }
}

// Paths are resolved from the index in batches, then checked against the live
// filesystem using the same validation as the single-item Open command.
pub(super) fn resolve_many(
    engine: &Engine,
    items: &[Source],
) -> engine::Result<Vec<(Key, PathBuf)>> {
    resolve_keys(engine, items.iter().map(Source::key))
}

pub(super) fn resolve_keys(
    engine: &Engine,
    keys: impl ExactSizeIterator<Item = Key>,
) -> engine::Result<Vec<(Key, PathBuf)>> {
    let mut groups = BTreeMap::<i64, Vec<(usize, i64)>>::new();
    let mut paths = vec![None; keys.len()];
    for (i, (root, id)) in keys.enumerate() {
        groups.entry(root).or_default().push((i, id));
    }
    for (root, entries) in groups {
        for batch in entries.chunks(256) {
            let ids: Vec<_> = batch.iter().map(|(_, id)| id).collect();
            let files: Vec<Option<IndexedPath>> = engine.run(
                "resolve-entries",
                [root.to_string(), serde_json::to_string(&ids).unwrap()],
            )?;
            if files.len() != batch.len() {
                return Err("Incomplete clipboard response.".into());
            }
            for (&(index, id), file) in batch.iter().zip(files) {
                paths[index] = Some(((root, id), checked_path(file.ok_or("Item unavailable.")?)?));
            }
        }
    }
    paths
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("Missing clipboard path.".into())
}

pub(super) fn has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0.into()).is_ok() }
}

pub(super) struct Incoming {
    pub(super) paths: Vec<PathBuf>,
    pub(super) copy: bool,
    pub(super) serial: u32,
}

pub(super) fn retain_cut(serial: u32, remaining: Vec<PathBuf>) -> engine::Result<()> {
    if !matches_sequence(serial, sequence()) {
        return Ok(());
    }
    Export {
        owner: unsafe { GetActiveWindow() },
        sequence: serial,
        paths: remaining.into_iter().map(|p| ((0, 0), p)).collect(),
    }
    .replace(false)
}

pub(super) fn clear_cut(serial: u32) -> engine::Result<()> {
    if !matches_sequence(serial, sequence()) {
        return Ok(());
    }
    Export {
        owner: unsafe { GetActiveWindow() },
        sequence: serial,
        paths: Vec::new(),
    }
    .clear()
}

pub(super) fn read_files() -> engine::Result<Incoming> {
    // Drop the clipboard lock before doing any filesystem work or showing a prompt.
    unsafe {
        OpenClipboard(Some(GetActiveWindow())).map_err(|e| e.to_string())?;
    }
    let _open = Open;
    let serial = sequence();
    let mut paths = Vec::new();
    let mut copy = true;
    unsafe {
        let drop = HDROP(
            GetClipboardData(CF_HDROP.0.into())
                .map_err(|e| e.to_string())?
                .0,
        );
        let count = DragQueryFileW(drop, u32::MAX, None);
        if count == 0 || count > 100_000 {
            return Err("Invalid or oversized file selection.".into());
        }
        for i in 0..count {
            let len = DragQueryFileW(drop, i, None);
            if len == 0 || len > 32767 {
                return Err("Invalid clipboard path.".into());
            }
            let mut buf = vec![0; len as usize + 1];
            if DragQueryFileW(drop, i, Some(&mut buf)) != len {
                return Err("Incomplete file selection.".into());
            }
            paths.push(PathBuf::from(OsString::from_wide(&buf[..len as usize])));
        }
        let format = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        if format != 0 && IsClipboardFormatAvailable(format).is_ok() {
            let data = HGLOBAL(GetClipboardData(format).map_err(|e| e.to_string())?.0);
            if GlobalSize(data) < 4 {
                return Err("Missing clipboard effect.".into());
            }
            let ptr = GlobalLock(data);
            if ptr.is_null() {
                return Err("Clipboard is unavailable.".into());
            }
            let effect = ptr.cast::<u32>().read_unaligned();
            let _ = GlobalUnlock(data);
            if effect == DROPEFFECT_MOVE.0 {
                copy = false;
            } else if effect & DROPEFFECT_COPY.0 == 0 {
                return Err("Only copying and moving files are supported.".into());
            }
        }
    }
    Ok(Incoming {
        paths,
        copy,
        serial,
    })
}

#[derive(serde::Deserialize)]
struct Identity {
    entry: i64,
    parent: i64,
}

fn imported_sources(engine: &Engine, paths: &[PathBuf]) -> engine::Result<Vec<Source>> {
    let (items, local) = split_sources(engine, paths)?;
    if !local.is_empty() {
        return Err(
            "Use Copy to bring files into an indexed folder. Cut would remove the originals."
                .into(),
        );
    }
    Ok(items)
}

// Classify the entire selection before queueing anything. An indexed path
// that fails lookup must never be retried as an unindexed path.
pub(super) fn split_sources(
    engine: &Engine,
    paths: &[PathBuf],
) -> engine::Result<(Vec<Source>, Vec<PathBuf>)> {
    use crate::indexed_path::{comparison_path, folded, long_path};
    if paths.is_empty() || paths.len() > 100_000 {
        return Err("Invalid or oversized file selection.".into());
    }
    let roots = engine.roots()?;
    let mut roots: Vec<_> = roots
        .iter()
        .map(|root| (folded(Path::new(&root.path)), root))
        .collect();
    roots.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
    let mut groups = BTreeMap::<i64, Vec<(PathBuf, PathBuf)>>::new();
    let mut local = Vec::new();
    let mut unique = HashSet::new();
    let mut names = HashSet::new();
    for path in paths {
        let path = comparison_path(path);
        if !crate::address::valid_location(path) || path.to_str().is_none() {
            return Err("Invalid file path.".into());
        }
        let path = long_path(path);
        let normalized = folded(&path);
        let Some(name) = normalized.file_name() else {
            return Err("Select files or folders, not a drive.".into());
        };
        if !unique.insert(normalized.clone()) {
            return Err("Invalid or duplicate file path.".into());
        }
        if !names.insert(name.to_owned()) {
            return Err("Two selected items have the same name. Copy them separately.".into());
        }
        let Some((base, root)) = roots.iter().find(|(base, _)| normalized.starts_with(base)) else {
            local.push(path.into_owned());
            continue;
        };
        let tail = path
            .components()
            .skip(base.components().count())
            .collect::<PathBuf>();
        if root.offline
            || root.indexing
            || tail.as_os_str().is_empty()
            || !tail
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err("Cannot paste an indexed root or an unavailable item.".into());
        }
        groups
            .entry(root.root_id)
            .or_default()
            .push((path.into_owned(), tail));
    }
    for path in &unique {
        if path.ancestors().skip(1).any(|p| unique.contains(p)) {
            return Err("Select the folder without its contents.".into());
        }
    }
    let mut items = Vec::new();
    let mut originals = Vec::new();
    for (root, group) in groups {
        let mut rest = group.as_slice();
        while !rest.is_empty() {
            let mut units = 0;
            let n = rest
                .iter()
                .take(256)
                .take_while(|(_, path)| {
                    units += path.as_os_str().encode_wide().count() + 3;
                    units < 28000
                })
                .count();
            if n == 0 {
                return Err("A path is too long to paste.".into());
            }
            let (batch, remaining) = rest.split_at(n);
            let args = std::iter::once(OsString::from(root.to_string()))
                .chain(batch.iter().map(|(_, path)| path.as_os_str().to_owned()));
            let ids: Vec<Identity> = engine
                .run("lookup-entries", args)
                .map_err(|_| "File not found in the index. Refresh the source folder.")?;
            if ids.len() != batch.len() {
                return Err("Incomplete clipboard response.".into());
            }
            for ((original, _), id) in batch.iter().zip(ids) {
                items.push(Source::from_parent((root, id.entry), id.parent));
                originals.push(original.clone());
            }
            rest = remaining;
        }
    }
    for ((_, actual), original) in resolve_many(engine, &items)?.into_iter().zip(originals) {
        if comparison_path(&actual) != original {
            return Err("A source path changed. Copy the files again.".into());
        }
    }
    Ok((items, local))
}

impl Explorer {
    pub(super) fn import_files(&mut self, dest: Key, window: &mut Window, cx: &mut Context<Self>) {
        if !has_files() || self.operation.is_some() {
            return;
        }
        let incoming = match read_files() {
            Ok(data) => data,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        if incoming.copy {
            return self.copy_from_paths(incoming.paths, dest, Some(incoming.serial), cx);
        }
        let confirmation = window.prompt(
            PromptLevel::Warning,
            &format!(
                "Move {} item(s) from the Windows clipboard?",
                incoming.paths.len()
            ),
            Some("The original files will move to the selected folder."),
            &[PromptButton::cancel("Cancel"), PromptButton::new("Move")],
            cx,
        );
        let engine = self.engine.clone();
        let generation = self.generation;
        self.operation = Some("Checking clipboard…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = if matches!(confirmation.await, Ok(1)) {
                Some(
                    cx.background_spawn(async move { imported_sources(&engine, &incoming.paths) })
                        .await,
                )
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                cx.notify();
                let Some(result) = result else { return };
                if generation != this.generation || !matches_sequence(incoming.serial, sequence()) {
                    this.error = Some("Location or clipboard changed. Paste again.".into());
                    return;
                }
                match result {
                    Ok(items) => this.transfer(items, dest, false, cx),
                    Err(e) => this.error = Some(e),
                }
            });
        })
        .detach();
    }
}

impl Explorer {
    pub(super) fn copy_live(&mut self, copy: bool, cx: &mut Context<Self>) {
        let paths: Vec<_> = self
            .rows
            .iter()
            .filter(|row| self.actions.selected.contains(&super::key(row)))
            .filter_map(|row| self.live_path(row).map(|p| (super::key(row), p)))
            .collect();
        if paths.is_empty() {
            return self.inform("Select files or folders to copy", cx);
        }
        let mut export = Export {
            owner: unsafe { GetActiveWindow() },
            sequence: sequence(),
            paths,
        };
        self.error = export.replace(copy).err();
        if self.error.is_none() {
            self.actions.clipboard = None;
            self.actions.cut = (!copy).then(|| (export.sequence, self.actions.selected.clone()));
            self.inform(
                if copy {
                    "Copied to the Windows clipboard"
                } else {
                    "Cut · Paste to move"
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn export(&mut self, items: Vec<Source>, copy: bool, cx: &mut Context<Self>) {
        let mut export = Export {
            owner: unsafe { GetActiveWindow() },
            sequence: sequence(),
            paths: Vec::new(),
        };
        self.actions.clipboard = None;
        self.actions.cut = None;
        self.operation = Some("Preparing clipboard…");
        let engine = self.engine.clone();
        let work = cx.background_spawn(async move {
            let paths = resolve_many(&engine, &items);
            (items, paths)
        });
        cx.spawn(async move |this, cx| {
            let (items, paths) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                match paths.and_then(|paths| {
                    export.paths = paths;
                    export.replace(copy)
                }) {
                    Ok(()) => {
                        this.actions.clipboard = Some(Clipboard {
                            copy,
                            items,
                            keys: Default::default(),
                            export,
                        })
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl FileActions {
    pub(super) fn refresh_export(&mut self, previous: Option<Export>) -> engine::Result<()> {
        let Some(mut export) = previous else {
            return Ok(());
        };
        let Some(clip) = self.clipboard.as_mut() else {
            return export.clear();
        };
        if clip.items.len() != export.paths.len() {
            let remaining = clip.keys();
            export.paths.retain(|(key, _)| remaining.contains(key));
            export.replace(clip.copy)?;
        }
        clip.export = export;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_with_ignores_cancellation_but_reports_failures() {
        use windows::Win32::Foundation::{E_ABORT, E_ACCESSDENIED, ERROR_CANCELLED};
        assert!(open_with_result(Ok(())).is_ok());
        for code in [ERROR_CANCELLED.to_hresult(), E_ABORT] {
            assert!(open_with_result(Err(code.into())).is_ok());
        }
        assert!(open_with_result(Err(E_ACCESSDENIED.into())).is_err());
    }

    #[test]
    fn explorer_paths_are_quoted_utf16_with_crlf_and_one_terminator() {
        let paths = [
            PathBuf::from(r"\\?\D:\Åland 📁\日本語.txt"),
            PathBuf::from(r"C:\a folder"),
            PathBuf::from(r"\\server\share\objekt & 100%.txt"),
        ];
        let bytes = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            PathText::new(&paths, true).unwrap().0,
            bytes(
                "\"D:\\Åland 📁\\日本語.txt\"\r\n\"C:\\a folder\"\r\n\"\\\\server\\share\\objekt & 100%.txt\"\0"
            )
        );
        assert_eq!(
            PathText::new(&paths[..1], true).unwrap().0,
            bytes("\"D:\\Åland 📁\\日本語.txt\"\0")
        );
        assert_eq!(
            PathText::new(&paths[..1], false).unwrap().0,
            bytes("D:\\Åland 📁\\日本語.txt\0")
        );
    }

    #[test]
    fn invalid_paths_never_produce_partial_text() {
        assert!(PathText::new(&[], true).is_err());
        for bad in [
            PathBuf::new(),
            PathBuf::from("C:\\embedded\0nul"),
            PathBuf::from("C:\\newline\r\n"),
            PathBuf::from("C:\\\"quote"),
            PathBuf::from(OsString::from_wide(&[0xd800])),
        ] {
            let paths = [PathBuf::from(r"C:\valid"), bad];
            assert!(PathText::new(&paths, true).is_err());
        }
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn indexed_paths_keep_display_order_across_roots_and_batches_or_fail_as_a_whole() {
        let temp = tempfile::tempdir().unwrap();
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let root = temp.path().join("one");
        let other = temp.path().join("two");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&other).unwrap();
        // More than the engine's per-call maximum of 512.
        for i in 0..513 {
            std::fs::write(root.join(format!("Åland {i}.txt")), []).unwrap();
        }
        std::fs::create_dir(other.join("folder")).unwrap();
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let first = engine.roots().unwrap()[0].root_id;
        let _: serde_json::Value = engine.run("scan", [&other]).unwrap();
        let second = engine
            .roots()
            .unwrap()
            .into_iter()
            .find(|r| r.root_id != first)
            .unwrap()
            .root_id;
        let mut rows: Vec<crate::Entry> = engine
            .run("list", [first.to_string(), "--limit".into(), "600".into()])
            .unwrap();
        assert_eq!(rows.len(), 513);
        let mut folders: Vec<crate::Entry> = engine.run("list", [second.to_string()]).unwrap();
        rows.reverse();
        rows.insert(1, folders.remove(0));
        let keys = || rows.iter().map(crate::actions::key);
        let resolved = resolve_keys(&engine, keys()).unwrap();
        assert_eq!(resolved.len(), rows.len());
        let root = dunce::canonicalize(root).unwrap();
        let other = dunce::canonicalize(other).unwrap();
        for ((key, path), row) in resolved.iter().zip(&rows) {
            assert_eq!(*key, crate::actions::key(row));
            let dir = if row.root_id == first { &root } else { &other };
            assert_eq!(dunce::simplified(path), dir.join(&row.name));
        }
        let valid = resolved[0].0;
        assert!(resolve_keys(&engine, [valid, (first, i64::MAX)].into_iter()).is_err());
        std::fs::remove_file(&resolved.last().unwrap().1).unwrap();
        assert!(resolve_keys(&engine, keys()).is_err());
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn clipboard_aliases_use_the_same_entry_even_beyond_max_path() {
        use windows::{Win32::Storage::FileSystem::GetShortPathNameW, core::HSTRING};
        let temp = tempfile::tempdir().unwrap();
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let root = temp.path().join("Indexed Documents");
        let mut folder = root.clone();
        for i in 0..6 {
            folder.push(format!("Working folder {i} {}", "x".repeat(75)));
        }
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("Selected document.txt");
        std::fs::write(&file, "example").unwrap();
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let actual = file.canonicalize().unwrap();
        let input = HSTRING::from(actual.as_os_str());
        let mut buffer = vec![0; 32768];
        let len = unsafe { GetShortPathNameW(&input, Some(&mut buffer)) } as usize;
        assert!(len > 0 && len < buffer.len());
        // On volumes without short names this still checks the verbatim path.
        let alias = PathBuf::from(OsString::from_wide(&buffer[..len]));
        let original = imported_sources(&engine, std::slice::from_ref(&file)).unwrap();
        let via_alias = imported_sources(&engine, std::slice::from_ref(&alias)).unwrap();
        assert_eq!(via_alias[0].key(), original[0].key());
        assert!(split_sources(&engine, &[alias.clone(), file.clone()]).is_err());
        std::fs::remove_file(file).unwrap();
        assert!(imported_sources(&engine, &[alias]).is_err());
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn clipboard_paths_round_trip_without_opening_the_system_clipboard() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Workspace");
        let nested = root.join("Folder");
        std::fs::create_dir_all(&nested).unwrap();
        let files = [root.join("a b.txt"), nested.join("Unicode å.txt")];
        for path in &files {
            std::fs::write(path, "test").unwrap();
        }
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let sources = imported_sources(&engine, &files).unwrap();
        let resolved = resolve_many(&engine, &sources).unwrap();
        assert_eq!(resolved.len(), 2);
        let actual_root = dunce::canonicalize(&root).unwrap();
        for ((_, path), expected) in resolved.iter().zip(&files) {
            assert_eq!(
                dunce::simplified(path),
                actual_root.join(expected.strip_prefix(&root).unwrap())
            );
        }
        assert!(imported_sources(&engine, std::slice::from_ref(&root)).is_err());
        assert!(imported_sources(&engine, &[nested, files[1].clone()]).is_err());
        assert!(imported_sources(&engine, &[temp.path().join("outside")]).is_err());
        std::fs::remove_file(&files[0]).unwrap();
        assert!(imported_sources(&engine, &files).is_err());
    }

    #[test]
    fn unicode_drop_files_and_effects() {
        let paths = [Path::new(r"C:\a b.txt"), Path::new(r"D:\å📁")];
        let bytes = file_list(paths.into_iter());
        assert_eq!(
            &bytes[..20],
            &[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]
        );
        let expected: Vec<_> = "C:\\a b.txt\0D:\\å📁\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(bytes[20..], expected);
        assert_eq!(effect(true), [1, 0, 0, 0]);
        assert_eq!(effect(false), [2, 0, 0, 0]);
    }

    #[test]
    fn stale_or_unavailable_clipboard_is_never_current() {
        assert!(matches_sequence(42, 42));
        assert!(!matches_sequence(42, 43));
        assert!(!matches_sequence(42, 0));
        assert!(!matches_sequence(0, 0));
    }
}
