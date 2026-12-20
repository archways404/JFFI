use crate::indexed_path::{IndexedPath, checked_path};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

pub const PAGE: usize = 100;
pub type Result<T> = std::result::Result<T, String>;

// The engine returns byte arrays for names that are not valid UTF-8.
fn display<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Name {
        Text(String),
        Bytes(Vec<u8>),
    }
    Ok(match Name::deserialize(d)? {
        Name::Text(s) => s,
        Name::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
    })
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    pub root_id: i64,
    #[serde(deserialize_with = "display")]
    pub path: String,
    pub identity: Option<String>,
    pub offline: bool,
    pub indexing: bool,
}

#[derive(Clone, Deserialize, serde::Serialize, PartialEq, Eq, Hash)]
pub struct Folder {
    pub id: i64,
    #[serde(deserialize_with = "display")]
    pub name: String,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: i64,
    pub root_id: i64,
    #[serde(deserialize_with = "display")]
    pub name: String,
    pub kind: String,
    pub file_type: Option<String>,
    pub extension: Option<String>,
    pub category: String,
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    #[serde(default)]
    pub trail: Vec<Folder>,
}

mod query;
pub(crate) use query::{Filter, Matching};
pub use query::{Query, SearchScope};

#[derive(Clone)]
pub struct Engine {
    pub exe: PathBuf,
    pub(crate) search: super::search::Search,
    pub db: PathBuf,
}

// Keep an existing index, its WAL and the running sync worker together. Never
// rename a user's folder or split settings across two profiles on upgrade.
fn default_profile(home: &Path) -> PathBuf {
    let current = home.join("JFFI");
    let previous = home.join("pHiLr");
    let has_profile = |dir: &Path| {
        [
            "index.sqlite",
            "config.json",
            "gpui-layout.json",
            "gpui-session.json",
        ]
        .iter()
        .any(|file| dir.join(file).is_file())
    };
    if !has_profile(&current) && has_profile(&previous) {
        previous
    } else {
        current
    }
}

impl Engine {
    /// Splits and new windows inherit the profile, but own their read-only worker.
    pub fn for_pane(mut self) -> Self {
        self.search = super::search::Search::for_pane();
        self
    }

    /// Issue the snapshot on the UI thread, before debounce or background scheduling.
    /// Passive refreshes clone the current snapshot without advancing it.
    pub fn begin_read(&mut self) -> Self {
        self.search.advance();
        self.clone()
    }

    pub fn new() -> Result<Self> {
        Self::with_profile(None)
    }

    pub(crate) fn profile_override() -> Option<PathBuf> {
        if cfg!(debug_assertions) {
            std::env::var_os("JFFI_GPUI_DATA_DIR")
                .or_else(|| std::env::var_os("PHLR_GPUI_DATA_DIR"))
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        } else {
            None
        }
    }

    pub fn with_profile(profile: Option<&std::path::Path>) -> Result<Self> {
        let exe = std::env::current_exe()
            .map_err(|e| e.to_string())?
            .with_file_name(format!("jffi-engine{}", std::env::consts::EXE_SUFFIX));
        let dir = profile
            .map(PathBuf::from)
            .or_else(Self::profile_override)
            .or_else(|| dirs::home_dir().map(|home| default_profile(&home)))
            .ok_or("Missing home directory")?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(true)
            .create(&dir)
            .map_err(|e| format!("Couldn’t open {}. {e}", dir.display()))?;
        Ok(Self {
            exe,
            search: Default::default(),
            db: dir.join("index.sqlite"),
        })
    }

    pub fn run<T: DeserializeOwned>(
        &self,
        action: &str,
        args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    ) -> Result<T> {
        self.request(action, args, None)
    }

    pub(crate) fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if let Some(level) = crate::settings::trace_level() {
            cmd.env("JFFI_TRACE", level);
        }
        cmd
    }

    pub fn request<T: DeserializeOwned>(
        &self,
        action: &str,
        args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
        input: Option<&[u8]>,
    ) -> Result<T> {
        use std::{io::Write, process::Stdio};
        let mut cmd = self.command();
        cmd.arg(action).arg(&self.db).args(args);
        let output = if let Some(bytes) = input {
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Cannot start jffi-engine. {e}"))?;
            // This protocol consumes the full request before writing the reply.
            let sent = child.stdin.take().unwrap().write_all(bytes);
            let reply = child.wait_with_output().map_err(|e| e.to_string())?;
            if reply.status.success() {
                sent.map_err(|e| e.to_string())?;
            }
            reply
        } else {
            cmd.output()
                .map_err(|e| format!("Cannot start jffi-engine. {e}"))?
        };
        Self::decode(action, &output)
    }

    pub(crate) fn decode<T: DeserializeOwned>(
        action: &str,
        output: &std::process::Output,
    ) -> Result<T> {
        crate::settings::capture(action, output);
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|e| format!("{action} returned invalid data. {e}"))
    }

    pub fn roots(&self) -> Result<Vec<Location>> {
        if !self.db.try_exists().map_err(|e| e.to_string())? {
            return Ok(vec![]);
        }
        self.run("roots", Vec::<OsString>::new())
    }

    pub fn entries(&self, query: &Query) -> Result<Vec<Entry>> {
        self.page(query, PAGE + 1)
    }

    pub fn page(&self, query: &Query, limit: usize) -> Result<Vec<Entry>> {
        if query.searching() {
            return self.search.entries(self, query, limit);
        }
        if query.root.is_none() {
            return Ok(vec![]);
        }
        self.search.entries(self, query, limit).or_else(|error| {
            if !self.search.is_current()
                || matches!(error.as_str(), "FolderNotFound" | "RootNotFound")
            {
                return Err(error);
            }
            // A busy or older worker can still serve the original CLI path.
            let (action, args) = query.page_args(limit).ok_or("Missing root")?;
            self.run(action, args)
        })
    }

    pub fn open(&self, root: i64, id: i64, live: Option<PathBuf>) -> Result<PathBuf> {
        let path = if let Some(path) = live {
            if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(
                    "File unavailable. It may have moved or the drive may be offline.".into(),
                );
            }
            path
        } else {
            let file: Option<IndexedPath> =
                self.run("resolve-file", [root.to_string(), id.to_string()])?;
            checked_path(file.ok_or("File unavailable")?)?
        };
        // This runs on the background executor. Wait for the system launcher
        // to accept the file before adding it to the recent list.
        open::that(dunce::simplified(&path)).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn new_profiles_use_jffi_and_upgrades_keep_their_index_and_layout() {
        let home = tempfile::tempdir().unwrap();
        let current = home.path().join("JFFI");
        let previous = home.path().join("pHiLr");
        assert_eq!(default_profile(home.path()), current);
        fs::create_dir(&previous).unwrap();
        fs::write(previous.join("notes.txt"), "unrelated").unwrap();
        assert_eq!(default_profile(home.path()), current);
        fs::create_dir(&current).unwrap();
        for marker in [
            "index.sqlite",
            "config.json",
            "gpui-layout.json",
            "gpui-session.json",
        ] {
            fs::write(previous.join(marker), []).unwrap();
            assert_eq!(default_profile(home.path()), previous);
            fs::remove_file(previous.join(marker)).unwrap();
        }
        fs::write(previous.join("index.sqlite"), []).unwrap();
        fs::write(current.join("index.sqlite"), []).unwrap();
        assert_eq!(default_profile(home.path()), current);
    }

    #[test]
    fn sidebar_and_toolbar_filters_are_independent() {
        let mut q = Query {
            root: Some(1),
            offset: 100,
            ..Default::default()
        };
        q.set_category("images", false);
        assert_eq!(q.args().unwrap().0, "list");
        assert_eq!(q.offset, 0);
        q.set_category("images", true);
        assert_eq!(q.args().unwrap().0, "search");
        q.set_search_term("photo".into());
        assert_eq!(q.category, "images");
        q.set_category("", false);
        assert!(q.searching());
        q.set_search_term(String::new());
        assert!(!q.searching());
        q.set_category("code", false);
        q.set_search_term("photo".into());
        assert_eq!(q.category, "code");
        assert!(q.scoped());
    }

    #[test]
    fn search_across_folders_ignores_current_parent() {
        let q = Query {
            root: Some(2),
            trail: vec![Folder {
                id: 10,
                name: "Nested".into(),
            }],
            category: "images",
            scope: SearchScope::All,
            ..Default::default()
        };
        let (cmd, args) = q.args().unwrap();
        assert_eq!(cmd, "search");
        assert_eq!(
            args,
            [
                "",
                "--category",
                "images",
                "--limit",
                "101",
                "--offset",
                "0"
            ]
        );
    }

    #[test]
    fn category_filter_keeps_folder_and_pagination() {
        let q = Query {
            root: Some(2),
            trail: vec![Folder {
                id: 10,
                name: "Nested".into(),
            }],
            category: "images",
            offset: PAGE,
            ..Default::default()
        };
        let (cmd, args) = q.args().unwrap();
        assert_eq!(cmd, "list");
        assert_eq!(
            args,
            [
                "2",
                "--parent",
                "10",
                "--category",
                "images",
                "--limit",
                "101",
                "--offset",
                "100"
            ]
        );
    }

    #[test]
    fn handles_non_utf8_names() {
        let folder: Folder = serde_json::from_str(r#"{"id":1,"name":[97,255]}"#).unwrap();
        assert_eq!(folder.name, "a�");
    }

    #[test]
    #[ignore = "requires JFFI_TEST_ENGINE"]
    fn native_engine_round_trip() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Test folder");
        fs::create_dir(&root).unwrap();
        for n in 0..=PAGE {
            fs::write(root.join(format!("file-{n:03}.rs")), "test").unwrap();
        }
        let engine = Engine {
            search: Default::default(),
            exe: std::env::var_os("JFFI_TEST_ENGINE").unwrap().into(),
            db: temp.path().join("index.sqlite"),
        };
        assert!(engine.roots().unwrap().is_empty());
        let _: serde_json::Value = engine.run("scan", [&root]).unwrap();
        let id = engine.roots().unwrap()[0].root_id;
        let mut q = Query {
            root: Some(id),
            sort: Some("name"),
            descending: true,
            ..Default::default()
        };
        let first = engine.entries(&q).unwrap();
        assert_eq!(first.len(), PAGE + 1);
        assert_eq!(first[0].name, "file-100.rs");
        q.offset = PAGE;
        let last = engine.entries(&q).unwrap();
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].name, "file-000.rs");
        let file: IndexedPath = engine
            .run("resolve-file", [id.to_string(), last[0].id.to_string()])
            .unwrap();
        assert_eq!(
            checked_path(file).unwrap(),
            root.join("file-000.rs").canonicalize().unwrap()
        );
        q.offset = 0;
        q.category = "code";
        assert_eq!(engine.entries(&q).unwrap().len(), PAGE + 1);
        q.category = "";
        engine
            .run::<()>(
                "create-folder",
                [id.to_string(), "0".into(), "Nested".into()],
            )
            .unwrap();
        let folder = engine
            .entries(&q)
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Nested")
            .unwrap();
        engine
            .run::<()>(
                "rename",
                [id.to_string(), folder.id.to_string(), "Renamed".into()],
            )
            .unwrap();
        fs::write(root.join("Renamed/needle.rs"), "test").unwrap();
        let _: serde_json::Value = engine.run("reindex", [id.to_string()]).unwrap();
        q.category = "code";
        q.trail = vec![Folder {
            id: folder.id,
            name: "Renamed".into(),
        }];
        let scoped = engine.entries(&q).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].name, "needle.rs");
        q.set_scope(SearchScope::All);
        assert_eq!(engine.entries(&q).unwrap().len(), PAGE + 1);
        assert_eq!(engine.loaded_entries(&q, PAGE * 2).unwrap().len(), PAGE + 2);
        let all = engine
            .loaded_entries(
                &Query {
                    root: Some(id),
                    ..Default::default()
                },
                PAGE * 2,
            )
            .unwrap();
        assert_eq!(all.len(), PAGE + 2);
        q.category = "";
        q.term = "needle".into();
        let matches = engine.entries(&q).unwrap();
        assert_eq!(matches[0].trail[0].name, "Renamed");
        q.trail = matches[0].trail.clone();
        q.set_scope(SearchScope::Folder);
        q.set_search_term("ext:.RS".into());
        assert_eq!(engine.entries(&q).unwrap().len(), 1);
        q.set_search_term("file ext:rs".into());
        assert!(engine.entries(&q).unwrap().is_empty());
        q.set_scope(SearchScope::All);
        assert_eq!(engine.entries(&q).unwrap().len(), PAGE + 1);
        q.set_search_term("ext:rs".into());
        q.limit_to_folder();
        assert!(!q.searching());
        assert_eq!(engine.entries(&q).unwrap().len(), 1);
        q.set_search_term(String::new());
        assert_eq!(engine.entries(&q).unwrap()[0].name, "needle.rs");
        assert!(engine.run::<bool>("remove-root", [id.to_string()]).unwrap());
        assert!(root.join("Renamed/needle.rs").is_file());
        assert!(engine.roots().unwrap().is_empty());
        drop(engine);
        temp.close().unwrap();
    }
}
