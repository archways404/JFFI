//! Windows operations for folders opened without a persistent index.
mod batch;
pub(super) use batch::rename_batch;

use super::{
    Key,
    queue::{Progress, Request},
    shell,
};
use crate::{Engine, Entry, Explorer, engine::Result, indexed_path::folded};
use gpui::{AppContext, Context, PromptButton, PromptLevel, Window};
use std::sync::Arc;
use std::{
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::HWND,
        Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::{
            Input::KeyboardAndMouse::GetActiveWindow,
            Shell::{
                BHID_Transfer, FOF_ALLOWUNDO, FOF_RENAMEONCOLLISION, FOFX_ADDUNDORECORD,
                FOLDERID_RecycleBinFolder, FileOperation, IFileOperation, IShellItem,
                ITransferSource, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
                SHGetKnownFolderItem,
            },
        },
    },
    core::{HSTRING, PCWSTR},
};

pub(crate) fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.encode_utf16().count() > 255
        || name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "NUL" | "AUX" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|s| {
            matches!(
                s,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn canonical(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("Expected an absolute path.".into());
    }
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err("Use File Explorer for links and cloud placeholders.".into());
    }
    path.canonicalize().map_err(|e| e.to_string())
}

struct Guard(Vec<PathBuf>);
impl Guard {
    fn new(engine: &Engine) -> Result<Self> {
        let mut protected = vec![folded(
            engine
                .db
                .parent()
                .ok_or("Missing application data folder.")?,
        )];
        for root in engine.roots()? {
            let path = PathBuf::from(root.path);
            protected.push(folded(&path));
            if !root.offline
                && let Ok(actual) = path.canonicalize()
            {
                protected.push(folded(&actual));
            }
        }
        Ok(Self(protected))
    }
    fn check(&self, path: &Path, source: bool) -> Result<()> {
        let path = folded(path);
        if path.components().any(|c| c.as_os_str() == "$RECYCLE.BIN")
            || self
                .0
                .iter()
                .any(|r| path.starts_with(r) || (source && r.starts_with(&path)))
        {
            return Err("This operation would affect a protected or indexed location. Open the indexed folder to manage its files.".into());
        }
        Ok(())
    }
}

struct Selected {
    path: PathBuf,
    directory: bool,
    size: Option<u64>,
    modified: Option<i64>,
}
impl Selected {
    fn snapshot(path: PathBuf, row: &Entry) -> Self {
        Self {
            path,
            directory: row.kind == "directory",
            size: row.size,
            modified: row.modified_ms,
        }
    }
    fn checked(&self, guard: &Guard) -> Result<PathBuf> {
        let path = canonical(&self.path)?;
        guard.check(&path, true)?;
        let meta = path.metadata().map_err(|e| e.to_string())?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        if self.directory != meta.is_dir()
            || self.size.is_some_and(|v| v != meta.len())
            || self.modified.is_some_and(|v| Some(v) != modified)
        {
            return Err("Selection changed on disk. Refresh and try again.".into());
        }
        Ok(path)
    }
}

pub(crate) fn create_live(
    engine: &Engine,
    dir: &Path,
    action: crate::EditAction,
    name: &str,
) -> Result<()> {
    create(&Guard::new(engine)?, dir, action, name)
}

fn create(guard: &Guard, dir: &Path, action: crate::EditAction, name: &str) -> Result<()> {
    if !valid_name(name) {
        return Err("Enter a valid Windows file or folder name.".into());
    }
    let parent = canonical(dir)?;
    guard.check(&parent, false)?;
    let to = parent.join(name);
    guard.check(&to, false)?;
    match action {
        crate::EditAction::NewFile => std::fs::File::create_new(to).map(drop),
        crate::EditAction::NewFolder => std::fs::create_dir(to),
        crate::EditAction::Rename => return Err("The original item is missing.".into()),
    }
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            "An item with that name already exists. Choose another name.".into()
        } else {
            e.to_string()
        }
    })
}

// Shell COM objects are created, used and released on the same STA thread.
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn sta<T: Send + 'static>(operation: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    std::thread::Builder::new()
        .spawn(move || {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .map_err(|e| e.to_string())?;
            let _apartment = Apartment;
            operation()
        })
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "Windows file operation interrupted.".to_string())?
}
fn item(path: &Path) -> windows::core::Result<IShellItem> {
    unsafe {
        SHCreateItemFromParsingName(&HSTRING::from(dunce::simplified(path).as_os_str()), None)
    }
}

fn recycle(path: &Path) -> windows::core::Result<()> {
    // RecycleItem is deliberately separate from permanent removal.
    unsafe {
        let file = item(path)?;
        let parent = file.GetParent()?;
        let transfer: ITransferSource = parent.BindToHandler(None, &BHID_Transfer)?;
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        transfer.RecycleItem(&file, &bin, 0)?;
    }
    Ok(())
}

enum CopyChoice {
    Ask,
    Duplicate,
    Retry {
        target: String,
        sources: Vec<String>,
    },
}

pub(super) struct Transfer {
    choice: CopyChoice,
    pub(super) paths: Vec<PathBuf>,
    pub(super) copy: bool,
    pub(super) dest: PathBuf,
    owner: usize,
    serial: Option<u32>,
}

impl Transfer {
    pub(super) fn retain_conflicts(&mut self, skipped: &std::collections::HashSet<usize>) {
        let CopyChoice::Retry { sources, .. } = &mut self.choice else {
            return;
        };
        // Apply exactly the same choices to each path and its identity.
        super::queue::retain_selected(&mut self.paths, 0, skipped);
        super::queue::retain_selected(sources, 0, skipped);
    }

    fn run(self, guard: &Guard, progress: &Progress) -> Result<Option<Self>> {
        let Self {
            paths,
            dest: target,
            copy,
            owner,
            serial,
            choice,
        } = self;
        let dest = canonical(&target)?;
        guard.check(&dest, false)?;
        if !dest.is_dir() || paths.is_empty() {
            return Err("Select files and an available destination.".into());
        }
        let keep = copy && !matches!(choice, CopyChoice::Ask);
        let mut names = std::collections::HashSet::new();
        let mut sources = Vec::with_capacity(paths.len());
        for path in &paths {
            if !progress.before_next() {
                return Err("Cancelled.".into());
            }
            let path = canonical(path)?;
            if !copy {
                guard.check(&path, true)?;
            }
            let name = path.file_name().ok_or("Cannot transfer a drive.")?;
            if folded(&dest).starts_with(folded(&path)) {
                return Err("Choose a destination outside the selected folder.".into());
            }
            if !names.insert(name.to_string_lossy().to_uppercase()) {
                return Err("Select items with distinct names.".into());
            }
            let output = dest.join(name);
            if !copy && occupied(&output)? {
                return Err(format!(
                    "{} already exists. Choose another destination.",
                    name.to_string_lossy()
                ));
            }
            sources.push(path);
        }
        let mut conflicts = vec![];
        let mut marks = vec![];
        let dest_mark = batch::path_mark(&dest, true)?;
        if let CopyChoice::Retry { target, .. } = &choice
            && *target != dest_mark
        {
            return Err("The destination folder changed. Copy again.".into());
        }
        transfer_items(&sources, progress, |i, path| {
            // Paths and collisions can change between preflight and resume.
            if canonical(path)? != path
                || canonical(&dest)? != dest
                || batch::path_mark(&dest, true)? != dest_mark
            {
                return Err("The source or destination changed. Try again.".into());
            }
            if let CopyChoice::Retry { sources, .. } = &choice
                && sources.get(i) != Some(&batch::path_mark(path, false)?)
            {
                return Err("A source changed while waiting. Copy again.".into());
            }
            let name = path.file_name().ok_or("Cannot transfer a drive.")?;
            if !keep && occupied(&dest.join(name))? {
                if !copy {
                    return Err(format!(
                        "{} already exists. Choose another destination.",
                        name.to_string_lossy()
                    ));
                }
                conflicts.push(path.to_owned());
                marks.push(batch::path_mark(path, false)?);
                return Ok(false);
            }
            // A cut may have been replaced while this item was paused.
            if serial.is_some_and(|n| n == 0 || n != shell::sequence()) {
                return Err("The clipboard changed. Paste again.".into());
            }
            run_transfer(path, &dest, copy, owner, keep).map_err(|e| e.to_string())?;
            Ok(true)
        })?;
        Ok((!conflicts.is_empty()).then_some(Self {
            paths: conflicts,
            dest,
            copy: true,
            owner,
            serial: None,
            choice: CopyChoice::Retry {
                target: dest_mark,
                sources: marks,
            },
        }))
    }
}

fn occupied(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

fn transfer_items(
    sources: &[PathBuf],
    progress: &Progress,
    mut apply: impl FnMut(usize, &Path) -> Result<bool>,
) -> Result<()> {
    for (i, path) in sources.iter().enumerate() {
        if !progress.before_next() {
            return Err("Cancelled.".into());
        }
        if apply(i, path)? {
            progress.record(progress.count() + 1);
        }
    }
    Ok(())
}

fn run_transfer(
    path: &Path,
    dest: &Path,
    copy: bool,
    owner: usize,
    keep: bool,
) -> windows::core::Result<()> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        if owner != 0 {
            op.SetOwnerWindow(HWND(owner as *mut _))?;
        }
        let mut flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD;
        if copy && keep {
            flags |= FOF_RENAMEONCOLLISION;
        }
        op.SetOperationFlags(flags)?;
        let folder = item(dest)?;
        let src = item(path)?;
        if copy {
            op.CopyItem(&src, &folder, PCWSTR::null(), None)?;
        } else {
            op.MoveItem(&src, &folder, PCWSTR::null(), None)?;
        }
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_ABORT,
            ));
        }
    }
    Ok(())
}

impl Explorer {
    fn live_selection(&self) -> Vec<Selected> {
        self.rows
            .iter()
            .filter(|r| self.actions.selected.contains(&super::key(r)))
            .filter_map(|row| self.live_path(row).map(|p| Selected::snapshot(p, row)))
            .collect()
    }

    pub(super) fn live_trash(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.transferring() {
            return;
        }
        let sources = self.live_selection();
        if sources.is_empty() {
            return self.inform("Select files or folders first", cx);
        }
        let label = if sources.len() == 1 {
            format!(
                "“{}”",
                sources[0]
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )
        } else {
            format!("{} items", sources.len())
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            &format!("Move {label} to the Recycle Bin?"),
            Some("Selected folders include all their contents."),
            &[
                PromptButton::cancel("Cancel"),
                PromptButton::new("Move to Recycle Bin"),
            ],
            cx,
        );
        let engine = self.engine.clone();
        self.operation = Some("Waiting for confirmation…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let accepted = matches!(answer.await, Ok(1));
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                cx.notify();
                if accepted {
                    this.run_live(
                        "Moving to Recycle Bin…",
                        move || {
                            let guard = Guard::new(&engine)?;
                            let paths = sources
                                .iter()
                                .map(|s| s.checked(&guard))
                                .collect::<Result<Vec<_>>>()?;
                            for (i, p) in paths.iter().enumerate() {
                                recycle(p).map_err(|e| {
                                    format!("Recycled {i} of {} items. {e}", paths.len())
                                })?;
                            }
                            Ok(())
                        },
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn live_paste(
        &mut self,
        target: Option<Key>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || !shell::has_files() {
            return;
        }
        let destination = match target {
            None => self.query.live.clone(),
            Some(key) => self
                .rows
                .iter()
                .find(|r| super::key(r) == key && r.kind == "directory")
                .and_then(|r| self.live_path(r)),
        };
        let Some(dest) = destination else {
            return;
        };
        let incoming = match shell::read_files() {
            Ok(data) => data,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        if incoming.serial == 0 || incoming.serial != shell::sequence() {
            self.error = Some("The clipboard changed. Paste again.".into());
            cx.notify();
            return;
        }
        self.confirm_live(
            Transfer {
                choice: CopyChoice::Ask,
                paths: incoming.paths,
                dest,
                copy: incoming.copy,
                owner: unsafe { GetActiveWindow() }.0 as usize,
                // Copies use the accepted snapshot even if a later copy is staged.
                // Cuts also require the original clipboard at execution time.
                serial: (!incoming.copy).then_some(incoming.serial),
            },
            w,
            cx,
        );
    }

    pub(crate) fn enqueue_live(
        &mut self,
        paths: Vec<PathBuf>,
        dest: PathBuf,
        copy: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || paths.is_empty() {
            return;
        }
        self.confirm_live(
            Transfer {
                choice: CopyChoice::Ask,
                paths,
                dest,
                copy,
                owner: unsafe { GetActiveWindow() }.0 as usize,
                serial: None,
            },
            w,
            cx,
        );
    }

    pub(super) fn duplicate_live(&mut self, cx: &mut Context<Self>) {
        let Some(dest) = self.query.live.clone() else {
            return;
        };
        let paths: Vec<_> = self.live_selection().into_iter().map(|s| s.path).collect();
        if paths.is_empty() || paths.len() != self.actions.selected.len() {
            return self.inform("Select available files or folders first", cx);
        }
        self.enqueue(
            Request::Live(Transfer {
                choice: CopyChoice::Duplicate,
                paths,
                dest,
                copy: true,
                owner: unsafe { GetActiveWindow() }.0 as usize,
                serial: None,
            }),
            cx,
        );
    }

    fn confirm_live(&mut self, transfer: Transfer, w: &mut Window, cx: &mut Context<Self>) {
        if transfer.copy {
            return self.enqueue(Request::Live(transfer), cx);
        }
        if transfer
            .paths
            .iter()
            .all(|p| p.parent() == Some(transfer.dest.as_path()))
        {
            return self.inform("Items already in this folder", cx);
        }
        let answer = w.prompt(
            PromptLevel::Warning,
            &format!("Move {} item(s) here?", transfer.paths.len()),
            Some(&transfer.dest.display().to_string()),
            &[PromptButton::cancel("Cancel"), PromptButton::new("Move")],
            cx,
        );
        let generation = self.generation;
        self.operation = Some("Waiting for confirmation…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let confirmed = matches!(answer.await, Ok(1));
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                cx.notify();
                if confirmed && generation == this.generation {
                    this.enqueue(Request::Live(transfer), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn run_live_transfer(
        &mut self,
        transfer: Transfer,
        progress: Arc<Progress>,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        let total = transfer.paths.len();
        let copy = transfer.copy;
        let worker = progress.clone();
        let task = cx.background_spawn(async move {
            let cut = transfer
                .serial
                .filter(|_| !transfer.copy)
                .map(|serial| (serial, transfer.paths.clone()));
            let result = sta(move || transfer.run(&Guard::new(&engine)?, &worker));
            (cut, result)
        });
        cx.spawn(async move |this, cx| {
            let (cut, result) = task.await;
            let _ = this.update(cx, |this, cx| {
                let done = progress.count();
                let mut error = result
                    .as_ref()
                    .err()
                    .map(|reason| format!("{done} of {total} changes confirmed. {reason}"));
                if copy {
                    let conflicts = result.ok().flatten().map(Request::Live);
                    return this.finish_copy(conflicts, error, false, cx);
                }
                if let Some((serial, mut paths)) = cut
                    && done > 0
                {
                    let update = if done == total {
                        shell::clear_cut(serial)
                    } else {
                        shell::retain_cut(serial, paths.split_off(done))
                    };
                    if let Err(e) = update {
                        error = Some(format!(
                            "{} Clipboard update failed. {e}",
                            error.unwrap_or_default()
                        ));
                    }
                }
                this.finish_transfer(error, cx);
            });
        })
        .detach();
    }

    fn run_live(
        &mut self,
        status: &'static str,
        work: impl FnOnce() -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.operation = Some(status);
        self.error = None;
        cx.notify();
        let task = cx.background_spawn(async move { sta(work) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.operation = None;
                if this.query.browsing() {
                    this.reload_in_place(cx);
                }
                this.error = result.err();
                if this.error.is_none() {
                    this.inform("Completed", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EditAction;
    use std::fs;

    #[test]
    fn rejects_path_components_and_reserved_windows_names() {
        for name in [
            "",
            "..",
            ".",
            r"..\foo",
            "a/b",
            "a:b",
            "NUL.txt",
            "prn",
            "COM1",
            "lpt².log",
            "name.",
            "foo ",
            "x?",
            "a\0b",
        ] {
            assert!(!valid_name(name), "{name}");
        }
        for name in ["Project 1", "Åland.txt", ".gitignore", "console.log"] {
            assert!(valid_name(name));
        }
    }

    #[test]
    fn create_files_and_folders_without_overwriting_existing_entries() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let guard = Guard(vec![]);
        create(&guard, base, EditAction::NewFolder, "Folder").unwrap();
        assert!(create(&guard, base, EditAction::NewFolder, "Folder").is_err());
        assert!(create(&guard, base, EditAction::NewFolder, r"..\other").is_err());
        create(&guard, base, EditAction::NewFile, "empty.txt").unwrap();
        assert_eq!(fs::metadata(base.join("empty.txt")).unwrap().len(), 0);
        fs::write(base.join("empty.txt"), "preserve").unwrap();
        assert!(create(&guard, base, EditAction::NewFile, "EMPTY.txt").is_err());
        assert_eq!(fs::read(base.join("empty.txt")).unwrap(), b"preserve");
    }

    #[test]
    fn protected_locations_block_recycling_or_moving_a_parent() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("Indexed");
        fs::create_dir(&child).unwrap();
        let guard = Guard(vec![folded(&child)]);
        assert!(guard.check(dir.path(), true).is_err());
        assert!(guard.check(&child.join("item"), true).is_err());
        assert!(guard.check(&dir.path().join("indexed"), false).is_err());
        assert!(guard.check(&dir.path().join("Indexed Copy"), false).is_ok());
    }

    fn transfer(
        guard: &Guard,
        paths: &[PathBuf],
        target: &Path,
        copy: bool,
        owner: usize,
        serial: Option<u32>,
    ) -> Result<()> {
        Transfer {
            choice: CopyChoice::Ask,
            paths: paths.to_vec(),
            dest: target.to_owned(),
            copy,
            owner,
            serial,
        }
        .run(guard, &Progress::default())
        .map(drop)
    }

    #[test]
    fn cancellation_stops_before_next_shell_item() {
        let progress = Progress::default();
        let paths = [PathBuf::from("first"), PathBuf::from("second")];
        let result = transfer_items(&paths, &progress, |_, path| {
            assert_eq!(path, Path::new("first"));
            progress.cancel();
            Ok(true)
        });
        assert_eq!(result.unwrap_err(), "Cancelled.");
        assert_eq!(progress.count(), 1);
    }

    #[test]
    fn shell_retries_only_the_conflicts_and_never_merges_folders() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("Source");
        let target = temp.path().join("Target");
        for (dir, contents) in [(&source, "new"), (&target, "old")] {
            fs::create_dir_all(dir.join("Assets.v1")).unwrap();
            fs::write(dir.join("Assets.v1/note.txt"), contents).unwrap();
            fs::write(dir.join("draft.txt"), contents).unwrap();
        }
        fs::write(source.join("independent.txt"), "once").unwrap();
        let paths = ["draft.txt", "independent.txt", "Assets.v1"].map(|name| source.join(name));
        let job = Transfer {
            choice: CopyChoice::Ask,
            paths: paths.to_vec(),
            dest: target.clone(),
            copy: true,
            owner: 0,
            serial: None,
        };
        let retry = sta(move || job.run(&Guard(vec![]), &Progress::default()))
            .unwrap()
            .unwrap();
        assert_eq!(retry.paths.len(), 2);
        assert_eq!(
            fs::read_to_string(target.join("independent.txt")).unwrap(),
            "once"
        );
        assert!(
            sta(move || retry.run(&Guard(vec![]), &Progress::default()))
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read_to_string(target.join("draft.txt")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(target.join("Assets.v1/note.txt")).unwrap(),
            "old"
        );
        let mut values: Vec<_> = fs::read_dir(target)
            .unwrap()
            .map(|e| {
                let path = e.unwrap().path();
                fs::read_to_string(if path.is_dir() {
                    path.join("note.txt")
                } else {
                    path
                })
                .unwrap()
            })
            .collect();
        values.sort();
        assert_eq!(values, ["new", "new", "old", "old", "once"]);
    }

    #[test]
    fn shell_refuses_changed_sources_or_destination_while_waiting_for_a_choice() {
        for replace_target in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().join("sample.txt");
            let dest = temp.path().join("Target");
            fs::create_dir(&dest).unwrap();
            fs::write(&source, "first").unwrap();
            fs::write(dest.join("sample.txt"), "original").unwrap();
            let job = Transfer {
                choice: CopyChoice::Ask,
                paths: vec![source.clone()],
                dest: dest.clone(),
                copy: true,
                owner: 0,
                serial: None,
            };
            let retry = job
                .run(&Guard(vec![]), &Progress::default())
                .unwrap()
                .unwrap();
            if replace_target {
                fs::rename(&dest, temp.path().join("old")).unwrap();
                fs::create_dir(&dest).unwrap();
            } else {
                fs::write(&source, "different contents").unwrap();
            }
            assert!(sta(move || retry.run(&Guard(vec![]), &Progress::default())).is_err());
            assert_eq!(
                fs::read_dir(dest).unwrap().count(),
                usize::from(!replace_target)
            );
        }
    }

    #[test]
    fn native_shell_copy_move_and_collision_without_clipboard() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("sample.txt");
        let target = temp.path().join("Child");
        fs::create_dir(&target).unwrap();
        fs::write(&from, b"sample").unwrap();
        let dst = target.clone();
        let file = from.clone();
        sta(move || transfer(&Guard(vec![]), &[file], &dst, true, 0, None)).unwrap();
        assert!(from.exists());
        let copied = target.join("sample.txt");
        assert_eq!(fs::read(&copied).unwrap(), b"sample");
        let guard = Guard(vec![]);
        assert!(transfer(&guard, std::slice::from_ref(&from), &target, false, 0, None).is_err());
        assert!(
            transfer(
                &guard,
                std::slice::from_ref(&target),
                &target,
                false,
                0,
                None
            )
            .is_err()
        );
        let other = temp.path().join("Moved");
        fs::create_dir(&other).unwrap();
        let dest = other.clone();
        sta(move || transfer(&Guard(vec![]), &[from], &dest, false, 0, None)).unwrap();
        assert!(!temp.path().join("sample.txt").exists());
        assert_eq!(fs::read(other.join("sample.txt")).unwrap(), b"sample");
    }
}
