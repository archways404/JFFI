//! Interactive and automatic comparisons use a fresh, paused index.
//! No caller-supplied database or existing user profile is opened.
use crate::{Engine, engine::Result, worker};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(crate) const OPTION: &str = "--benchmark-folder";
const HIDE_DRIVES: &str = "--hide-drives";

// Keep local volume names and free-space meters out of sample screenshots.
// Only the disposable, manually operated folder profile accepts this option.
pub(crate) fn hide_drives(args: &[OsString]) -> bool {
    matches!(args, [flag, _, hide] if flag == OPTION && hide == HIDE_DRIVES)
}

pub(crate) fn parse(args: &[OsString]) -> Result<Option<PathBuf>> {
    let selects_folder =
        |arg: &OsString| arg == OPTION || arg == super::input::OPTION || arg == super::input::BURST;
    if !args.iter().any(selects_folder) && !args.iter().any(|a| a == HIDE_DRIVES) {
        return Ok(None);
    }
    let args = if hide_drives(args) { &args[..2] } else { args };
    let [flag, path] = args else {
        return Err("Expected one benchmark option followed by a directory.".into());
    };
    if !selects_folder(flag) || path.is_empty() || path.to_string_lossy().starts_with("--") {
        return Err("Expected one benchmark directory and no other options.".into());
    }
    let path = dunce::canonicalize(path).map_err(|e| format!("Cannot open test folder. {e}"))?;
    if !path.is_dir() || path.parent().is_none() {
        return Err("Choose a test folder below a drive root.".into());
    }
    Ok(Some(path))
}

pub(crate) fn prepare(engine: &Engine, folder: &Path) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Summary {
        skipped: u64,
    }

    let profile = dunce::canonicalize(engine.db.parent().unwrap()).map_err(|e| e.to_string())?;
    if profile.starts_with(folder) || folder.starts_with(&profile) {
        return Err("The test folder and temporary profile must be separate.".into());
    }
    // Set both markers before opening the window. A background worker would
    // change the workload and could outlive the temporary database.
    for suffix in [".sync-paused", worker::MANUAL_INDEX_DRIVES] {
        std::fs::File::create_new(worker::side_file(&engine.db, suffix))
            .map_err(|e| e.to_string())?;
    }
    let scan: Summary = engine.run("scan", [folder])?;
    if scan.skipped != 0 {
        return Err(format!(
            "The benchmark scan skipped {} items.",
            scan.skipped
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Engine, HIDE_DRIVES, OPTION, hide_drives, parse, prepare, worker};
    use std::{ffi::OsString, fs};

    #[test]
    fn benchmark_folder_cannot_be_combined_with_normal_or_automatic_modes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().as_os_str().to_owned();
        assert_eq!(parse(&[]).unwrap(), None);
        assert_eq!(parse(&["--benchmark-search".into()]).unwrap(), None);
        for args in [
            vec![HIDE_DRIVES.into()],
            vec!["--benchmark-input".into(), path.clone(), HIDE_DRIVES.into()],
            vec![
                OPTION.into(),
                path.clone(),
                HIDE_DRIVES.into(),
                HIDE_DRIVES.into(),
            ],
            vec![OsString::from(OPTION)],
            vec!["--benchmark-input".into()],
            vec!["--benchmark-input-burst".into()],
            vec!["--benchmark-input-burst".into(), "--benchmark-input".into()],
            vec!["--benchmark-input".into(), OPTION.into()],
            vec![
                "--benchmark-input".into(),
                path.clone(),
                "--benchmark-live".into(),
            ],
            vec![OPTION.into(), "".into()],
            vec![OPTION.into(), "--benchmark-wheel".into()],
            vec!["--background-sync".into(), OPTION.into(), path.clone()],
            vec![OPTION.into(), path.clone(), "--benchmark-indexed".into()],
        ] {
            assert!(parse(&args).is_err());
        }
        let file = temp.path().join("regular file");
        fs::write(&file, b"data").unwrap();
        assert!(parse(&[OPTION.into(), file.into()]).is_err());
        let root = temp.path().ancestors().last().unwrap().as_os_str();
        assert!(parse(&[OPTION.into(), root.into()]).is_err());
        let media = [OPTION.into(), path.clone(), HIDE_DRIVES.into()];
        assert!(hide_drives(&media));
        assert!(!hide_drives(&media[..2]));
        assert_eq!(parse(&media).unwrap(), parse(&media[..2]).unwrap());
        assert_eq!(
            parse(&["--benchmark-input-burst".into(), path.clone()])
                .unwrap()
                .unwrap(),
            dunce::canonicalize(temp.path()).unwrap()
        );
        assert_eq!(
            parse(&["--benchmark-input".into(), path.clone()])
                .unwrap()
                .unwrap(),
            dunce::canonicalize(temp.path()).unwrap()
        );
        assert_eq!(
            parse(&[OPTION.into(), path]).unwrap().unwrap(),
            dunce::canonicalize(temp.path()).unwrap()
        );
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn only_the_fixture_is_indexed_and_sync_stays_paused() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Fixture 雪");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("Example.txt"), b"sample").unwrap();
        let profile = tempfile::tempdir_in(&temp).unwrap();
        let engine = Engine {
            search: Default::default(),
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: profile.path().join("index.sqlite"),
        };
        assert!(prepare(&engine, &dunce::canonicalize(temp.path()).unwrap()).is_err());
        assert!(!engine.db.exists());
        prepare(&engine, &dunce::canonicalize(&folder).unwrap()).unwrap();
        assert_eq!(engine.roots().unwrap().len(), 1);
        assert_eq!(worker::status(&engine.db).unwrap().state, "paused");
        let matches: Vec<crate::Entry> = engine.run("search", ["Example"]).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "Example.txt");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }
}
