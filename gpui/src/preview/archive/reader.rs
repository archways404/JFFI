use super::{Archive, Directory, Member};
use crate::{engine::Result, view::bytes};
use rawzip::{ReaderAt, ZipFileHeaderRecord, ZipLocator, extra_fields::ExtraFieldId};
use std::{borrow::Cow, collections::HashMap, fs::OpenOptions, path::Path, sync::Arc};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

// Bound actual records and synthetic folders independently of the counts and
// sizes in the ZIP headers. No allocation depends on a claimed member size.
const MAX_RECORDS: usize = 10_000;
const MAX_ITEMS: usize = 20_000;
const MAX_DIRECTORY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PATH: usize = 4096;
const MAX_DEPTH: usize = 64;
const INVALID: &str = "This ZIP’s directory is damaged, incomplete or unsupported.";

fn archive_error(error: rawzip::Error) -> String {
    match error.into_kind() {
        rawzip::ErrorKind::IO(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => {
            format!("Couldn’t read this ZIP. {e}")
        }
        _ => INVALID.into(),
    }
}

fn check_file(metadata: std::fs::Metadata) -> Result<u64> {
    if !metadata.is_file() {
        return Err("This ZIP is no longer a regular file.".into());
    }
    #[cfg(any(windows, target_os = "macos"))]
    if super::super::media::needs_download(&metadata) {
        return Err("Make this ZIP available offline to preview it.".into());
    }
    Ok(metadata.len())
}

pub(in crate::preview) fn load(path: &Path) -> Result<Archive> {
    let read_error = |e| format!("Couldn’t read this ZIP. {e}");
    check_file(path.symlink_metadata().map_err(read_error)?)?;
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options.custom_flags((FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT).0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path).map_err(read_error)?;
    let len = check_file(file.metadata().map_err(read_error)?)?;
    read(rawzip::FileReader::from(file), len)
}

#[derive(Default)]
struct Folder {
    folders: HashMap<String, Folder>,
    files: Vec<Member>,
    size: u64,
}

impl Folder {
    fn finish(self) -> Arc<[Member]> {
        let mut items = self.files;
        items.extend(self.folders.into_iter().map(|(name, folder)| Member {
            name: name.into(),
            size: folder.size,
            children: Some(folder.finish()),
        }));
        // Match folder view ordering and preserve source order for duplicate names.
        items.sort_by(|a, b| {
            b.children
                .is_some()
                .cmp(&a.children.is_some())
                .then_with(|| crate::browse::natural(&a.name, &b.name))
        });
        items.into()
    }
}

fn entry_name<'a>(entry: &'a ZipFileHeaderRecord<'_>) -> Option<Cow<'a, str>> {
    let raw = entry.file_path().as_bytes();
    // Older writers may store a Unicode name alongside a legacy code page.
    // The checksum ties that extra field to this particular name.
    if !entry.flags().is_utf8()
        && let Some((_, [1, data @ ..])) = entry
            .extra_fields()
            .find(|(id, _)| *id == ExtraFieldId::INFO_ZIP_UNICODE_PATH)
        && let Some((checksum, unicode)) = data.split_first_chunk::<4>()
        && u32::from_le_bytes(*checksum) == rawzip::crc32(raw)
    {
        return name(unicode, true);
    }
    name(raw, entry.flags().is_utf8())
}

// Archive names are display data only. Keep both separator conventions inside
// this virtual tree, never joining a member name to a filesystem path.
fn name(raw: &[u8], utf8: bool) -> Option<Cow<'_, str>> {
    if raw.is_empty() || raw.len() > MAX_PATH {
        return None;
    }
    let name = match str::from_utf8(raw) {
        Ok(s) => Cow::Borrowed(s),
        Err(_) if utf8 => return None,
        Err(_) => Cow::Owned(oem_cp::decode_string_complete_table(
            raw,
            &oem_cp::code_table::DECODING_TABLE_CP437,
        )),
    };
    if name.len() > MAX_PATH
        || name.starts_with(['/', '\\'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    Some(name)
}

fn parts(name: &str) -> Option<Vec<&str>> {
    let parts: Vec<_> = name
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .take(MAX_DEPTH + 1)
        .collect();
    if parts.len() > MAX_DEPTH
        || parts.contains(&"..")
        || parts.first().is_some_and(
            |first| matches!(first.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()),
        )
    {
        return None;
    }
    Some(parts)
}

fn read(reader: impl ReaderAt, len: u64) -> Result<Archive> {
    let mut buffer = vec![0; rawzip::MAX_CENTRAL_DIRECTORY_RECORD_SIZE];
    let zip = ZipLocator::new()
        // Fixed end record plus the longest allowed ZIP comment.
        .max_search_space(22 + u64::from(u16::MAX))
        .locate_in_reader(reader, &mut buffer[..8192], len)
        .map_err(|(_, e)| archive_error(e))?;
    let mut entries = zip.entries(&mut buffer);
    let mut root = Folder::default();
    let (mut files, mut folders, mut skipped, mut records) = (0, 0, 0, 0);
    let mut limited = false;
    while let Some(entry) = entries.next_entry().map_err(archive_error)? {
        // The streaming iterator reads ahead by at most one fixed buffer.
        if records == MAX_RECORDS
            || entry.central_directory_offset() - zip.directory_offset() >= MAX_DIRECTORY_BYTES
        {
            limited = true;
            break;
        }
        let path = entry_name(&entry);
        let Some(mut components) = path.as_deref().and_then(parts) else {
            records += 1;
            skipped += 1;
            continue;
        };
        if files + folders + components.len() > MAX_ITEMS {
            limited = true;
            break;
        }
        records += 1;
        let directory = entry.is_dir()
            || path.as_deref().is_some_and(|p| p.ends_with('\\'))
            || entry.mode().value() & 0o170000 == 0o040000;
        if components.is_empty() {
            // Some archivers include an explicit record for the root itself.
            skipped += usize::from(!directory);
            continue;
        }
        let file = if directory { None } else { components.pop() };
        let size = if directory {
            0
        } else {
            entry.uncompressed_size_hint()
        };
        root.size = root.size.checked_add(size).ok_or(INVALID)?;
        let mut folder = &mut root;
        for component in components {
            folder = folder
                .folders
                .entry(component.to_owned())
                .or_insert_with(|| {
                    folders += 1;
                    Folder::default()
                });
            // A subtree cannot exceed the checked total above.
            folder.size += size;
        }
        if let Some(file) = file {
            files += 1;
            folder.files.push(Member {
                name: file.to_owned().into(),
                size,
                children: None,
            });
        }
    }
    if !limited && records as u64 != zip.entries_hint() {
        return Err(INVALID.into());
    }
    let mut warnings = Vec::new();
    if limited {
        warnings.push(format!("Preview limited to the first {records} entries."));
    }
    if skipped > 0 {
        warnings.push(format!(
            "Skipped {skipped} invalid or overly long path{}.",
            if skipped == 1 { "" } else { "s" }
        ));
    }
    let summary = format!(
        "{}{files} file{} · {folders} folder{} · {} uncompressed",
        if warnings.is_empty() {
            "ZIP total · "
        } else {
            "In this preview · "
        },
        if files == 1 { "" } else { "s" },
        if folders == 1 { "" } else { "s" },
        bytes(Some(root.size)),
    );
    Ok(Archive {
        here: Directory::new("ZIP contents".into(), root.finish()),
        parents: Vec::new(),
        summary: summary.into(),
        notice: (!warnings.is_empty()).then(|| warnings.join(" ").into()),
    })
}
