use super::*;
#[cfg(windows)]
use std::path::Prefix;
use std::path::{Component, Path, PathBuf};

mod completion;
mod destination;
use destination::Destination;

actions!(address, [NextFolder, PreviousFolder]);

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NextFolder, Some("FolderAddress")),
        KeyBinding::new("shift-tab", PreviousFolder, Some("FolderAddress")),
    ]);
}

#[derive(Default)]
pub(super) struct Address {
    pub(crate) crumb_width: std::cell::Cell<Pixels>,
    input: Option<Entity<InputState>>,
    open: bool,
    pending: Option<Task<()>>,
    completion: Option<completion::Completion>,
}

impl Address {
    fn reset(&mut self) {
        self.pending = None;
        self.completion = None;
    }

    fn editing(&self, w: &Window, cx: &App) -> bool {
        self.open
            && self.input.as_ref().is_some_and(|input| {
                input.focus_handle(cx).is_focused(w) && !input.read(cx).is_composing()
            })
    }
}

fn unquoted(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(text)
}

fn directory_request(text: &str) -> bool {
    let text = unquoted(text);
    text.ends_with(std::path::is_separator)
        || matches!(
            text.rsplit(std::path::is_separator).next(),
            Some("." | "..")
        )
        || text == "~"
        || (cfg!(windows) && text.eq_ignore_ascii_case("%USERPROFILE%"))
}

fn resolve_address(text: &str, current: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let text = unquoted(text);
    if text.is_empty() || text.contains('\0') {
        return None;
    }
    normalize_path(Path::new(text), current, home)
}

fn normalize_path(path: &Path, current: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let path = dunce::simplified(path);
    let mut parts = path.components();
    let first = parts.next()?;
    let home_prefix = matches!(first, Component::Normal(name) if name == "~" ||
        (cfg!(windows) && name.eq_ignore_ascii_case("%USERPROFILE%")));
    let mut result = if home_prefix {
        home?.to_path_buf()
    } else if path.is_absolute() {
        parts = path.components();
        PathBuf::new()
    } else {
        // Never resolve a drive-relative path against the process working directory.
        if matches!(first, Component::Prefix(_) | Component::RootDir) {
            return None;
        }
        parts = path.components();
        current?.to_path_buf()
    };
    for part in parts {
        match part {
            #[cfg(windows)]
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(_) | Prefix::UNC(_, _) => result.push(part),
                Prefix::VerbatimDisk(drive) => result.push(format!("{}:", char::from(drive))),
                Prefix::VerbatimUNC(server, share) => {
                    result.push(format!(r"\\{}\{}", server.to_str()?, share.to_str()?));
                }
                _ => return None,
            },
            // Pushing a nested drive prefix would discard the pane path.
            #[cfg(windows)]
            Component::Normal(name) if name.to_str()?.contains(':') => return None,
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => result.push(part),
        }
    }
    result.is_absolute().then_some(result)
}

// Validate the path we actually read. The unfinished leaf on Tab may be a
// valid prefix (e.g. "con" for "Contacts") but a reserved Windows filename.
pub(crate) fn valid_location(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|part| {
            #[cfg(windows)]
            match part {
                Component::Normal(name) => return name.to_str().is_some_and(actions::valid_name),
                Component::Prefix(prefix) => {
                    return matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _));
                }
                _ => {}
            }
            part != Component::ParentDir
        })
}

pub(crate) fn full_path(root: &str, trail: &[Folder]) -> PathBuf {
    let mut path = PathBuf::from(root);
    for folder in trail {
        path.push(&folder.name);
    }
    path
}

// A previously unindexed address can become indexed while the app is closed.
// Use the normal address policy for the new session, including offline errors.
pub(crate) fn reopen_folder(path: PathBuf, engine: Option<&Engine>) -> Option<Query> {
    let mut query = Query::default();
    match destination::resolve(path, engine, false).ok()? {
        Destination::Indexed { folder, .. } => {
            query.root = Some(folder.root);
            query.trail = folder.trail;
        }
        Destination::Live { folder, .. } => query.live = Some(folder),
    }
    Some(query)
}

impl Explorer {
    pub(super) fn init_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("File or folder path"));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if !this.address.open {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    this.submit_address(&input.read(cx).value(), window, cx);
                }
                InputEvent::Blur | InputEvent::Change => {
                    this.address.reset();
                    if matches!(event, InputEvent::Blur) {
                        this.address.open = false;
                    }
                    cx.notify();
                }
                InputEvent::Focus => {}
            }
        })
        .detach();
        self.address.input = Some(input);
    }

    pub(crate) fn current_address(&self) -> Option<String> {
        if let Some(path) = &self.query.live {
            return Some(path.display().to_string());
        }
        let root = self
            .roots
            .iter()
            .find(|r| Some(r.root_id) == self.query.root)?;
        let path = full_path(&root.path, &self.query.trail);
        Some(dunce::simplified(&path).to_string_lossy().into_owned())
    }

    pub(super) fn copy_address(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.current_address() {
            cx.write_to_clipboard(ClipboardItem::new_string(path));
            self.inform("Folder path copied", cx);
        } else {
            self.inform("Select a folder first", cx);
        }
    }

    pub(super) fn begin_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = (!self.address.open).then(|| self.current_address().unwrap_or_default());
        self.address.reset();
        self.address.open = true;
        self.address
            .input
            .as_ref()
            .unwrap()
            .update(cx, |input, cx| {
                if let Some(path) = path {
                    input.set_value(path, window, cx);
                }
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        cx.notify();
    }

    pub(super) fn address_open(&self) -> bool {
        self.address.open
    }

    pub(super) fn cancel_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.address.open = false;
        self.address.reset();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn submit_address(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.address.pending.is_some() {
            return;
        }
        let current = self.current_address();
        let Some(path) = resolve_address(
            text,
            current.as_deref().map(Path::new),
            dirs::home_dir().as_deref(),
        ) else {
            return self.inform("Enter a file or folder path, .. or ~", cx);
        };
        self.visit_path(path, !directory_request(text), window, cx);
    }

    pub(super) fn visit(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.visit_path(path, false, window, cx);
    }

    pub(crate) fn visit_path(
        &mut self,
        path: PathBuf,
        allow_file: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self.address.open;
        self.address.reset();
        let indexed = !self.roots.is_empty()
            && (editing
                // A short name can conceal a matching root. Let the background
                // lookup check the filesystem, never the UI thread.
                || cfg!(windows) && path.as_os_str().as_encoded_bytes().contains(&b'~')
                || self
                    .roots
                    .iter()
                    .any(|r| (cfg!(windows) && r.path.contains('~')) || path.starts_with(dunce::simplified(Path::new(&r.path)))));
        if !indexed && !editing && !allow_file {
            return self.browse_folder(path, window, cx);
        }
        self.error = None;
        let engine = indexed.then(|| self.engine.clone());
        let generation = self.generation;
        let revision = self.revision.clone();
        let work =
            cx.background_spawn(
                async move { destination::resolve(path, engine.as_ref(), allow_file) },
            );
        self.address.pending = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.address.pending = None;
                cx.notify();
                if this.address.open != editing
                    || this.generation != generation
                    || editing && !this.address.editing(window, cx)
                {
                    return;
                }
                if indexed && this.revision != revision {
                    return this.inform("Index changed. Press Enter to retry", cx);
                }
                match result {
                    Ok(Destination::Indexed { folder, file }) => {
                        if !this.roots.iter().any(|r| {
                            r.root_id == folder.root && r.path == folder.path && !r.offline
                        }) {
                            return this.inform("Indexed location unavailable", cx);
                        }
                        this.address.open = false;
                        this.navigate_to(folder.root, folder.trail, file, window, cx);
                    }
                    Ok(Destination::Live { folder, file }) => {
                        this.address.open = false;
                        this.browse_folder(folder, window, cx);
                        if let Some(name) = file {
                            // browse_folder started the load. Restore the exact disk name
                            // when it finishes, without starting another directory read.
                            this.restoring = Some(tabs::Position::saved(name));
                        }
                    }
                    Err(error) => this.inform(error, cx),
                }
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, directory_request, resolve_address};

    fn absolute(text: &str) -> Option<std::path::PathBuf> {
        resolve_address(text, None, None)
    }

    #[test]
    fn address_shortcuts_are_relative_to_the_pane_and_never_the_process() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("Projects");
        let resolve = |text| resolve_address(text, Some(&folder), Some(home.path()));
        assert_eq!(resolve(".").unwrap(), folder);
        assert_eq!(resolve("..").unwrap(), home.path());
        assert_eq!(
            resolve("../New Folder").unwrap(),
            home.path().join("New Folder")
        );
        assert_eq!(resolve("~").unwrap(), home.path());
        assert_eq!(
            resolve("~/Downloads").unwrap(),
            home.path().join("Downloads")
        );
        assert_eq!(resolve("~backup").unwrap(), folder.join("~backup"));
        assert_eq!(resolve("sub/../child").unwrap(), folder.join("child"));
        assert!(resolve("\"\"").is_none());
        assert!(resolve("a\0b").is_none());
        #[cfg(windows)]
        {
            assert_eq!(
                resolve("%userprofile%/Pictures").unwrap(),
                home.path().join("Pictures")
            );
            assert!(resolve("C:relative").is_none());
        }
    }

    #[test]
    fn quoted_shortcuts_and_trailing_separators_request_children() {
        for text in [
            ".",
            "..",
            "~",
            "dir/.",
            "dir/..",
            "dir/",
            r#""dir/""#,
            r#""~""#,
        ] {
            assert!(directory_request(text), "{text}");
        }
        for text in ["prefix", "dir/child", "dir/~", "foo..", r#""my file""#] {
            assert!(!directory_request(text), "{text}");
        }
        #[cfg(windows)]
        assert!(directory_request(r#""%userprofile%""#));
    }

    #[test]
    fn normalize_pasted_addresses() {
        assert!(absolute("relative/path").is_none());
        assert!(absolute("").is_none());
        #[cfg(windows)]
        {
            assert!(absolute(r"C:relative").is_none());
            assert_eq!(
                absolute(r#""C:\My Files/old/../new\""#).unwrap(),
                Path::new(r"C:\My Files\new")
            );
            assert_eq!(
                absolute(r"\\server\share\dir").unwrap(),
                Path::new(r"\\server\share\dir")
            );
            assert_eq!(
                absolute(r"\\?\UNC\server\share\dir").unwrap(),
                Path::new(r"\\server\share\dir")
            );
        }
        #[cfg(unix)]
        assert_eq!(
            absolute(r#""/My Files/old/../new/""#).unwrap(),
            Path::new("/My Files/new")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_addresses_cannot_switch_drives_or_refer_to_devices_or_streams() {
        for text in [
            r"\relative",
            r"C:relative",
            r"C:\folder\D:relative",
            r"C:\folder\file.txt:data",
            r"\\.\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"C:\folder\NUL.txt",
            r"C:\folder\COM1",
            r"C:\folder\name.",
        ] {
            assert!(
                !absolute(text).is_some_and(|p| super::valid_location(&p)),
                "{text}"
            );
        }
    }
}
