use super::{Engine, Folder, Path, PathBuf, full_path, normalize_path, valid_location};
use crate::indexed_path::{IndexedPath, checked_path};
use serde::Deserialize;

const MISSING: &str = "Item not found in the index. Refresh the folder and try again.";
const UNAVAILABLE: &str = "Folder unavailable. Refresh the index and try again.";
const INVALID_FILE: &str = "Cannot select this file. Check the path and try again.";

#[derive(Deserialize)]
pub(super) struct IndexedFolder {
    #[serde(rename = "rootId")]
    pub root: i64,
    pub path: String,
    pub trail: Vec<Folder>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Lookup {
    Found(IndexedFolder),
    Failed { error: String },
}

pub(super) enum Destination {
    Indexed {
        folder: IndexedFolder,
        file: Option<i64>,
    },
    Live {
        folder: PathBuf,
        file: Option<String>,
    },
}

fn check_folder(path: &Path) -> Result<(), &'static str> {
    std::fs::read_dir(path)
        .map(|_| ())
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                "File or folder not found. Check the path and try again."
            }
            std::io::ErrorKind::NotADirectory => "This path does not point to a folder.",
            std::io::ErrorKind::PermissionDenied => {
                "You don’t have permission to browse this folder."
            }
            _ => "Cannot open this folder. Check the drive or network connection.",
        })
}

fn available(root: &str, trail: &[Folder]) -> bool {
    if !Path::new(root).is_absolute()
        || trail
            .iter()
            .any(|f| f.id <= 0 || Path::new(&f.name).file_name() != Some(f.name.as_ref()))
    {
        return false;
    }
    full_path(root, trail)
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

fn lookup(engine: &Engine, path: &Path) -> Result<Lookup, &'static str> {
    match engine
        .run("lookup-folder", [path])
        .map_err(|_| "Could not look up the folder in the index")?
    {
        Lookup::Failed { error } if error == "offline" => Err("Indexed location is offline"),
        Lookup::Found(folder) if !available(&folder.path, &folder.trail) => Err(UNAVAILABLE),
        result => Ok(result),
    }
}

fn regular_file(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return false;
        }
    }
    meta.is_file()
}

fn indexed_parent(
    engine: &Engine,
    parent: &Path,
    actual: &Path,
    must_be_indexed: bool,
) -> Result<Option<IndexedFolder>, &'static str> {
    // A drive alias or directory link outside the roots can lead back into
    // the index. Never retry a failed indexed lookup through the live path.
    let canonical;
    let folder = if must_be_indexed {
        parent
    } else {
        let actual_parent = dunce::simplified(actual.parent().ok_or(INVALID_FILE)?);
        if actual_parent == parent {
            return Ok(None);
        }
        canonical = normalize_path(actual_parent, None, None)
            .filter(|path| valid_location(path))
            .ok_or(INVALID_FILE)?;
        &canonical
    };
    match lookup(engine, folder)? {
        Lookup::Found(folder) => Ok(Some(folder)),
        Lookup::Failed { error } if !must_be_indexed && error == "outside" => Ok(None),
        Lookup::Failed { .. } => Err(MISSING),
    }
}

fn indexed_file(
    engine: &Engine,
    folder: &IndexedFolder,
    name: &str,
    actual: &Path,
) -> Result<i64, &'static str> {
    #[derive(Deserialize)]
    struct Identity {
        entry: i64,
        parent: i64,
    }

    // lookup-entries matches the exact stored name, even on Windows. Use the
    // index's spelling of the parent trail and the filesystem's spelling of the file.
    let mut relative = full_path("", &folder.trail);
    relative.push(name);
    let [id]: [Identity; 1] = engine
        .run(
            "lookup-entries",
            [folder.root.to_string().into(), relative.into_os_string()],
        )
        .map_err(|_| MISSING)?;
    if id.entry <= 0 || id.parent != folder.trail.last().map_or(0, |f| f.id) {
        return Err(MISSING);
    }
    // A row could have moved, changed kind, or been replaced by a link since
    // the scan. Verify the file identity without invoking the shell.
    let file: Option<IndexedPath> = engine
        .run(
            "resolve-file",
            [folder.root.to_string(), id.entry.to_string()],
        )
        .map_err(|_| MISSING)?;
    if checked_path(file.ok_or(MISSING)?).map_err(|_| MISSING)? != actual {
        return Err(MISSING);
    }
    Ok(id.entry)
}

pub(super) fn resolve(
    path: PathBuf,
    engine: Option<&Engine>,
    allow_file: bool,
) -> Result<Destination, &'static str> {
    if !valid_location(&path) {
        return Err("Enter a valid file or folder path.");
    }
    // Ask about the complete address first. Only an explicit outside result
    // permits live browsing. A missing indexed directory may be a file.
    let must_be_indexed = if let Some(engine) = engine {
        match lookup(engine, &path)? {
            Lookup::Found(folder) => return Ok(Destination::Indexed { folder, file: None }),
            Lookup::Failed { error } if error == "outside" => false,
            Lookup::Failed { error } if error == "missing" => true,
            Lookup::Failed { .. } => return Err(MISSING),
        }
    } else {
        false
    };

    if allow_file && regular_file(&path) {
        let actual = path.canonicalize().map_err(|_| INVALID_FILE)?;
        let name = actual
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(INVALID_FILE)?;
        let parent = path.parent().ok_or(INVALID_FILE)?;
        if let Some(engine) = engine
            && let Some(folder) = indexed_parent(engine, parent, &actual, must_be_indexed)?
        {
            let id = indexed_file(engine, &folder, name, &actual)?;
            return Ok(Destination::Indexed {
                folder,
                file: Some(id),
            });
        }
        check_folder(parent)?;
        return Ok(Destination::Live {
            folder: parent.to_owned(),
            file: Some(name.to_owned()),
        });
    }
    if must_be_indexed {
        return Err(MISSING);
    }
    check_folder(&path)?;
    Ok(Destination::Live {
        folder: path,
        file: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Entry, PAGE, Query, address::resolve_address};
    use std::fs;

    fn pasted_file(folder: &Path) -> PathBuf {
        let name = if cfg!(windows) {
            "zED-å.TXT"
        } else {
            "Zed-Å.txt"
        };
        let text = format!(r#""{}""#, folder.join(name).display());
        resolve_address(&text, None, None).unwrap()
    }

    #[test]
    fn live_file_keeps_its_disk_spelling_and_requires_an_explicit_file_address() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Zed-Å.txt");
        fs::write(&file, b"unchanged").unwrap();
        let path = pasted_file(temp.path());
        let Destination::Live {
            folder,
            file: Some(name),
        } = resolve(path.clone(), None, true).unwrap()
        else {
            panic!("expected a live file reveal");
        };
        assert_eq!(folder, temp.path());
        assert_eq!(name, "Zed-Å.txt");
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert!(resolve(path, None, false).is_err());
        assert!(resolve("relative".into(), None, true).is_err());
        assert!(matches!(
            resolve(folder, None, true).unwrap(),
            Destination::Live { file: None, .. }
        ));
    }

    #[test]
    fn failed_index_request_never_retries_an_existing_file_live() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("file.txt");
        fs::write(&file, []).unwrap();
        let unavailable = Engine {
            exe: temp.path().join("missing-engine"),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        assert!(resolve(file, Some(&unavailable), true).is_err());
        assert!(!unavailable.db.exists());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_special_files_are_not_revealed_as_regular_files() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("file");
        fs::write(&target, b"unchanged").unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(resolve(link, None, true).is_err());
        let socket = temp.path().join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(resolve(socket, None, true).is_err());
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn indexed_file_resolves_the_correct_parent_and_id_beyond_page_one() {
        let temp = tempfile::tempdir().unwrap();
        let engine = Engine {
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
            search: Default::default(),
        };
        let root = temp.path().join("Indexed");
        let nested = root.join("My Files");
        let stale = root.join("Stale");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(&stale).unwrap();
        for i in 0..PAGE {
            fs::write(nested.join(format!("A-{i}.txt")), []).unwrap();
        }
        for dir in [&root, &nested] {
            fs::write(dir.join("Zed-Å.txt"), b"unchanged").unwrap();
        }
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let root_id = engine.roots().unwrap()[0].root_id;
        let resolve_file = |path| resolve(path, Some(&engine), true);
        let pasted_parent = if cfg!(windows) {
            root.join("my files")
        } else {
            nested.clone()
        };
        let Destination::Indexed {
            folder,
            file: Some(id),
        } = resolve_file(pasted_file(&pasted_parent)).unwrap()
        else {
            panic!("expected an indexed file reveal");
        };
        assert_eq!(folder.root, root_id);
        assert_eq!(folder.trail.len(), 1);
        assert_eq!(folder.trail[0].name, "My Files");
        let query = Query {
            root: Some(root_id),
            trail: folder.trail,
            sort: Some("name"),
            offset: PAGE,
            ..Default::default()
        };
        let (command, args) = query.args().unwrap();
        let page: Vec<Entry> = engine.run(command, args).unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, id);
        assert_eq!(page[0].name, "Zed-Å.txt");
        let actual = nested.join("Zed-Å.txt").canonicalize().unwrap();
        let alias = temp.path().join("outside-alias");
        let indexed = indexed_parent(&engine, &alias, &actual, false)
            .unwrap()
            .unwrap();
        assert_eq!(indexed.root, root_id);
        assert_eq!(indexed.trail[0].id, query.trail[0].id);
        assert!(matches!(
            indexed_parent(&engine, &alias, &actual, true),
            Err(MISSING)
        ));
        assert!(matches!(resolve_file(pasted_file(&root)).unwrap(),
            Destination::Indexed { folder, file: Some(other) }
                if folder.trail.is_empty() && other != id));
        assert!(matches!(
            resolve_file(nested.clone()).unwrap(),
            Destination::Indexed { file: None, .. }
        ));
        assert_eq!(fs::read(nested.join("Zed-Å.txt")).unwrap(), b"unchanged");

        // Only a genuinely outside location may use the live path.
        let outside = temp.path().join("Zed-Å.txt");
        fs::write(&outside, []).unwrap();
        assert!(matches!(resolve_file(pasted_file(temp.path())).unwrap(),
            Destination::Live { folder, file: Some(name) } if folder == temp.path() && name == "Zed-Å.txt"));
        let unindexed = nested.join("New.txt");
        fs::write(&unindexed, []).unwrap();
        assert!(matches!(resolve_file(unindexed), Err(MISSING)));
        fs::remove_dir(&stale).unwrap();
        fs::write(&stale, []).unwrap();
        assert!(matches!(resolve_file(stale), Err(UNAVAILABLE)));
        fs::remove_file(nested.join("Zed-Å.txt")).unwrap();
        assert!(matches!(resolve_file(pasted_file(&nested)), Err(MISSING)));
    }

    #[test]
    fn unavailable_live_paths_do_not_replace_the_listing() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("note.txt");
        assert!(check_folder(home.path()).is_ok());
        assert!(check_folder(&file).is_err());
        std::fs::write(&file, b"").unwrap();
        assert!(check_folder(&file).is_err());
    }

    #[test]
    fn stale_folder_is_unavailable_after_deletion_or_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let trail = [Folder {
            id: 1,
            name: "child".into(),
        }];
        let child = dir.path().join("child");
        std::fs::create_dir(&child).unwrap();
        assert!(available(root, &trail));
        std::fs::remove_dir(&child).unwrap();
        assert!(!available(root, &trail));
        std::fs::write(&child, b"").unwrap();
        assert!(!available(root, &trail));
    }

    #[test]
    fn invalid_index_trail_cannot_replace_the_root_or_traverse_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        for name in ["..", ".", "", root] {
            assert!(!available(
                root,
                &[Folder {
                    id: 1,
                    name: name.into()
                }]
            ));
        }
    }
}
