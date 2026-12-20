use serde::Deserialize;
use std::{
    ffi::OsString,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

#[cfg(unix)]
type NativeUnit = u8;
#[cfg(windows)]
type NativeUnit = u16;

/// Expand DOS aliases without resolving junctions. Only look up the prefix
/// ending in an alias, since the final item may not exist yet.
#[cfg(windows)]
pub(crate) fn long_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::{
        borrow::Cow,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::Prefix,
    };
    use windows::{Win32::Storage::FileSystem::GetLongPathNameW, core::PCWSTR};

    let bytes = path.as_os_str().as_encoded_bytes();
    if !bytes.contains(&b'~') || bytes.contains(&0) {
        return Cow::Borrowed(path);
    }
    for prefix in path.ancestors() {
        if !prefix
            .file_name()
            .is_some_and(|s| s.as_encoded_bytes().contains(&b'~'))
        {
            continue;
        }
        // Even a short input can expand beyond MAX_PATH.
        let mut wide = Vec::new();
        if matches!(prefix.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            wide.extend(r"\\?\".encode_utf16());
        }
        let start = wide.len();
        wide.extend(
            prefix
                .as_os_str()
                .encode_wide()
                .map(|u| if u == b'/' as u16 { b'\\' as u16 } else { u }),
        );
        wide.push(0);
        let input = PCWSTR(wide.as_ptr());
        let mut buffer = vec![0; 512];
        // The API returns the required buffer size (including NUL) on overflow.
        let mut len = unsafe { GetLongPathNameW(input, Some(&mut buffer)) } as usize;
        if len > buffer.len() {
            buffer.resize(len, 0);
            len = unsafe { GetLongPathNameW(input, Some(&mut buffer)) } as usize;
        }
        if len > start && len < buffer.len() {
            let mut expanded = OsString::from_wide(&buffer[start..len]);
            if prefix != path {
                expanded.push(r"\");
                expanded.push(path.strip_prefix(prefix).unwrap().as_os_str());
            }
            return Cow::Owned(PathBuf::from(expanded));
        }
    }
    Cow::Borrowed(path)
}

#[cfg(windows)]
pub(crate) fn comparison_path(path: &Path) -> &Path {
    // Rust canonicalizes to a verbatim drive path. The engine stores the
    // drive spelling even when the path is too long for legacy shell APIs.
    if let Some(plain) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        let plain = Path::new(plain);
        if crate::address::valid_location(plain) {
            return plain;
        }
    }
    path
}

#[cfg(windows)]
pub(crate) fn folded(path: &Path) -> PathBuf {
    PathBuf::from(
        comparison_path(&long_path(path))
            .to_string_lossy()
            .to_uppercase(),
    )
}

#[derive(Deserialize)]
pub(crate) struct IndexedPath {
    root: Vec<NativeUnit>,
    components: Vec<Vec<NativeUnit>>,
    #[serde(default, rename = "isDirectory")]
    pub(crate) is_directory: bool,
}

pub(crate) fn checked_path(file: IndexedPath) -> Result<PathBuf, String> {
    let indexed_root = PathBuf::from(native_string(file.root));
    if !indexed_root.is_absolute() || file.components.is_empty() {
        return Err("The indexed path is invalid.".into());
    }
    if !indexed_root
        .symlink_metadata()
        .map_err(path_error)?
        .is_dir()
    {
        return Err("The indexed folder has changed. Rescan it to refresh the index.".into());
    }

    let root = indexed_root.canonicalize().map_err(path_error)?;
    let mut target = root.clone();
    for component in file.components {
        let name = native_string(component);
        let mut parts = Path::new(&name).components();
        if !matches!((parts.next(), parts.next()), (Some(Component::Normal(part)), None) if part == name)
        {
            return Err("The indexed path is invalid.".into());
        }
        target.push(name);
    }
    let metadata = target.symlink_metadata().map_err(path_error)?;
    let matches_kind = if file.is_directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !matches_kind {
        return Err(
            "This entry has changed on disk. Rescan the folder to refresh the index.".into(),
        );
    }
    let target = target.canonicalize().map_err(path_error)?;
    if !target.starts_with(&root) {
        return Err("This item now points outside its indexed folder.".into());
    }
    Ok(target)
}

fn path_error(error: std::io::Error) -> String {
    if error.kind() == ErrorKind::NotFound {
        "This item is no longer at its indexed location. Rescan the folder to refresh the index."
            .into()
    } else {
        format!("Couldn’t access the indexed item. {error}")
    }
}

#[cfg(unix)]
fn native_string(units: Vec<NativeUnit>) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(units)
}

#[cfg(windows)]
fn native_string(units: Vec<NativeUnit>) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&units)
}
