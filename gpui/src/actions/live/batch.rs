use super::*;
use crate::actions::bulk::Change;
use std::{
    fs::{File, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo, GetFileInformationByHandle,
        SetFileInformationByHandle,
    },
};

pub(super) fn path_mark(path: &Path, destination: bool) -> Result<String> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|e| e.to_string())?;
    identity(&file, destination)
}

fn identity(file: &File, destination: bool) -> Result<String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The File owns the handle for the duration of this call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| e.to_string())?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err("Links and cloud placeholders are unsupported for this action.".into());
    }
    let mut hash = DefaultHasher::new();
    [
        info.dwVolumeSerialNumber,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime,
    ]
    .hash(&mut hash);
    // Adding siblings changes directory timestamps during the same job.
    if !destination {
        [
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime,
            info.nFileSizeHigh,
            info.nFileSizeLow,
        ]
        .hash(&mut hash);
    }
    let mut mark = [0; 16];
    mark[..4].copy_from_slice(&info.nFileIndexLow.to_le_bytes());
    mark[4..8].copy_from_slice(&info.nFileIndexHigh.to_le_bytes());
    mark[8..].copy_from_slice(&hash.finish().to_le_bytes());
    Ok(format!("{:032x}", u128::from_le_bytes(mark)))
}

fn rename_handle(file: &File, destination: &Path) -> Result<()> {
    let name = destination.as_os_str().encode_wide().collect::<Vec<_>>();
    let bytes = std::mem::size_of_val(name.as_slice());
    let length = std::mem::size_of::<FILE_RENAME_INFO>() + bytes;
    // The trailing FileName array is variable length and not NUL terminated.
    // Allocate pointer-aligned storage and leave ReplaceIfExists and RootDirectory zeroed.
    let mut buffer = vec![0usize; length.div_ceil(std::mem::size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = bytes as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.cast(),
            length as u32,
        )
    }
    .map_err(|e| e.to_string())
}

pub(in crate::actions) fn rename_batch(
    engine: &Engine,
    dir: &Path,
    changes: &[Change],
    check: bool,
) -> Result<Vec<String>> {
    let guard = Guard::new(engine)?;
    let parent = canonical(dir)?;
    guard.check(&parent, false)?;
    let _watches = if check {
        None
    } else {
        crate::watch::pause(
            changes
                .iter()
                .filter(|item| item.is_directory)
                .map(|item| parent.join(&item.old_name)),
        )
    };
    let mut marks = Vec::with_capacity(changes.len());
    let mut handles = Vec::with_capacity(changes.len());
    for change in changes {
        if !valid_name(&change.new_name) || !valid_name(&change.old_name) {
            return Err("Invalid Windows name.".into());
        }
        let source = Selected {
            path: parent.join(&change.old_name),
            directory: change.is_directory,
            size: change.size,
            modified: change.modified_ms,
        };
        let path = source.checked(&guard)?;
        if path.parent() != Some(&parent) {
            return Err("The original folder changed.".into());
        }
        let dest = parent.join(&change.new_name);
        guard.check(&dest, false)?;
        match dest.symlink_metadata() {
            // Windows resolves a change of spelling to the existing file.
            // Compare canonical names to exclude distinct directory entries.
            Ok(_)
                if change.old_name.to_uppercase() == change.new_name.to_uppercase()
                    && canonical(&dest)? == path => {}
            Ok(_) => return Err(format!("“{}” already exists.", change.new_name)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0 | if check { 0 } else { DELETE.0 })
            // Allow non-disruptive previews. While applying, hold the checked
            // objects against concurrent writes, deletion or a second rename.
            .share_mode(if check {
                FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0
            } else {
                FILE_SHARE_READ.0
            })
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            .map_err(|e| format!("{} · {e}", change.old_name))?;
        let mark = identity(&file, false)?;
        if !check {
            if change.expected.as_ref() != Some(&mark) {
                return Err("A file changed. Refresh the folder.".into());
            }
            handles.push((file, path, dest));
        }
        marks.push(mark);
    }
    // Act on exactly the objects checked above, even if a path is reused.
    for (i, (file, _, dest)) in handles.iter().enumerate() {
        let result = identity(file, false).and_then(|now| {
            if now != marks[i] {
                return Err("A file changed. Refresh the folder.".into());
            }
            rename_handle(file, dest)
        });
        if let Err(error) = result {
            let mut failed = false;
            for (prev, original, _) in handles[..i].iter().rev() {
                failed |= rename_handle(prev, original).is_err();
            }
            if failed {
                return Err("Rollback was incomplete. Check the original folder.".into());
            }
            return Err(error);
        }
    }
    Ok(marks)
}
