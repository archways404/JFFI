//! Reuse one read-only SQLite connection per pane for searches, pages and metadata.
use super::engine::{Engine, Entry, Location, Query, Result};
use crate::navigation::Pin;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

#[cfg(windows)]
mod packed;
mod worker;
pub use worker::Search;

#[derive(Default, Deserialize)]
pub(crate) struct Page {
    pub rows: Vec<Entry>,
    pub total: Option<usize>,
}

struct Process(Child);

struct Server {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Server {
    fn start(engine: &Engine) -> Result<(Process, Self)> {
        let mut command = Command::new(&engine.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let child = command
            .arg("search-server")
            .arg(&engine.db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut process = Process(child);
        let input = process.0.stdin.take().ok_or("Missing search input")?;
        let output = BufReader::with_capacity(
            32 * 1024,
            process.0.stdout.take().ok_or("Missing search output")?,
        );
        Ok((process, Self { input, output }))
    }

    fn page(query: &Query, limit: Option<usize>) -> Result<Value> {
        let sort = query.sort.map(|key| {
            serde_json::json!({
                "column": key, "direction": if query.descending { "desc" } else { "asc" }
            })
        });
        let mut data = serde_json::json!({"page": {
            "include_offline": query.include_offline,
            "category": (!query.category.is_empty()).then_some(query.category), "sort": sort
        }});
        if let Some(limit) = limit {
            data["page"]["limit"] = limit.into();
            data["page"]["offset"] = query.offset.into();
        }
        let terms = &query.term;
        for (_, key, value) in terms.bounds() {
            data[key] = value.into();
        }
        if let Some(ext) = terms.extension() {
            data["extension"] = ext.into();
        }
        if query.searching() {
            data["term"] = terms.name().into();
            if query.matching.fuzzy {
                data["fuzzy"] = true.into();
            }
            if query.matching.hide_noise {
                data["hideNoise"] = true.into();
            }
            if limit.is_some() && query.sort.is_none() && !terms.name().is_empty() {
                if !query.recent_ids.is_empty() {
                    data["recentIds"] = json!(&*query.recent_ids);
                }
                if !query.frequent_ids.is_empty() {
                    data["frequentIds"] = json!(&*query.frequent_ids);
                }
            }
            if query.scoped() {
                data["scopeRoot"] = query.root.ok_or("Missing search location")?.into();
                data["scopeParent"] = query.trail.last().map(|folder| folder.id).into();
            }
        } else {
            data["root"] = query.root.ok_or("Missing folder location")?.into();
            data["parent"] = query.trail.last().map(|folder| folder.id).into();
        }
        Ok(data)
    }

    fn send(&mut self, data: &Value) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(data).map_err(|e| e.to_string())?;
        if bytes.len() >= 32768 {
            return Err("Search text is too long.".into());
        }
        bytes.push(b'\n');
        self.input.write_all(&bytes).map_err(|e| e.to_string())?;
        bytes.clear();
        Ok(bytes)
    }

    // A valid error reply (e.g. a folder disappeared) leaves the pipe usable.
    // The outer Result covers encoding, transport and malformed responses.
    fn reply<T: DeserializeOwned>(&mut self, data: &Value) -> Result<Result<T>> {
        let bytes = self.send(data)?;
        self.receive(bytes)
    }

    fn receive<T: DeserializeOwned>(&mut self, mut bytes: Vec<u8>) -> Result<Result<T>> {
        if self
            .output
            .read_until(b'\n', &mut bytes)
            .map_err(|e| e.to_string())?
            == 0
        {
            return Err("Search worker exited.".into());
        }
        // A command error is distinct from a list, a position or a size map.
        if bytes.starts_with(br#"{"error":"#) {
            #[derive(Deserialize)]
            struct Failure {
                error: String,
            }
            let failure: Failure = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            return Ok(Err(failure.error));
        }
        serde_json::from_slice(&bytes)
            .map(Ok)
            .map_err(|e| e.to_string())
    }
}

impl Search {
    pub(crate) fn page_with_total(&self, engine: &Engine, q: &Query, limit: usize) -> Result<Page> {
        let mut page = Server::page(q, Some(limit))?;
        page["includeTotal"] = true.into();
        match self.read(engine, true, |server| server.reply(&page))? {
            // Older workers only understand the original array response.
            Err(error) if error == "UnknownField" => self
                .entries(engine, q, limit)
                .map(|rows| Page { rows, total: None }),
            result => result,
        }
    }

    pub fn entries(&self, engine: &Engine, q: &Query, limit: usize) -> Result<Vec<Entry>> {
        let page = Server::page(q, Some(limit))?;
        self.read(engine, q.searching(), |server| server.reply(&page))?
    }

    pub(crate) fn count(&self, engine: &Engine, query: &Query) -> Result<usize> {
        #[derive(Deserialize)]
        struct Total {
            total: usize,
        }
        let mut request = Server::page(query, None)?;
        request["count"] = true.into();
        let reply = self.read(engine, true, |server| server.reply::<Total>(&request))??;
        Ok(reply.total)
    }

    pub(crate) fn try_locate<T: DeserializeOwned>(
        &self,
        engine: &Engine,
        query: &Query,
        target: Value,
    ) -> Option<Result<T>> {
        let mut data = match Server::page(query, None) {
            Ok(data) => data,
            Err(error) => return Some(Err(error)),
        };
        data["locate"] = target;
        // Wait for this pane's reader. A new navigation can interrupt both
        // the wait and a running lookup without launching a second process.
        match self.read(engine, true, |server| server.reply(&data)) {
            Ok(Err(reason)) if reason == "UnknownField" && self.is_current() => None,
            Err(_) if self.is_current() => None,
            Ok(result) => Some(result),
            Err(reason) => Some(Err(reason)),
        }
    }

    fn metadata<T: DeserializeOwned>(&self, engine: &Engine, read: Value) -> Result<T> {
        self.read(engine, true, |server| {
            server.reply(&json!({ "read": read }))
        })?
    }
}

impl Engine {
    pub(crate) fn sync_roots(&self) -> Result<Vec<Location>> {
        self.search.metadata(self, json!({ "roots": {} }))
    }

    pub(crate) fn folder_locations(&self, ids: &[i64]) -> Result<Vec<Pin>> {
        self.search.metadata(self, json!({ "locations": ids }))
    }

    pub(crate) fn folder_sizes(
        &self,
        root: i64,
        ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, u64>> {
        self.search
            .metadata(self, json!({ "sizes": { "root": root, "ids": ids } }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, Server};
    use crate::engine::{Folder, SearchScope};

    #[test]
    fn matching_options_follow_counts_but_history_only_ranks_unsorted_searches() {
        let mut query = Query {
            root: Some(1),
            ..Default::default()
        };
        query.set_search_term("bduget final ext:pdf".into());
        query.matching.fuzzy = true;
        query.matching.hide_noise = true;
        query.recent_ids = [44, 99].into();
        query.frequent_ids = [10].into();
        let page = Server::page(&query, Some(101)).unwrap();
        assert_eq!(page["recentIds"], serde_json::json!([44, 99]));
        assert_eq!(page["frequentIds"], serde_json::json!([10]));
        let count = Server::page(&query, None).unwrap();
        query.sort = Some("modified");
        let manual = Server::page(&query, Some(101)).unwrap();
        for request in [manual, count] {
            assert_eq!(request["term"], "bduget final");
            assert_eq!(request["extension"], "pdf");
            assert_eq!(request["hideNoise"], true);
            assert_eq!(request["fuzzy"], true);
            assert!(request.get("recentIds").is_none());
            assert!(request.get("frequentIds").is_none());
        }
        query.set_search_term(String::new());
        let folder = Server::page(&query, Some(101)).unwrap();
        assert!(folder.get("hideNoise").is_none());
        assert!(folder.get("fuzzy").is_none());
    }

    #[test]
    fn wire_format_separates_subtree_search_from_direct_filters() {
        let mut q = Query {
            root: Some(6),
            trail: vec![Folder {
                id: 77,
                name: "Projects".into(),
            }],
            include_offline: true,
            ..Default::default()
        };
        q.set_scope(SearchScope::Folder);
        q.set_search_term("ext:.png".into());
        q.offset = 100;
        let page = Server::page(&q, Some(101)).unwrap();
        assert_eq!(page["scopeRoot"], 6);
        assert_eq!(page["scopeParent"], 77);
        assert_eq!(page["term"], "");
        assert_eq!(page["extension"], "png");
        assert_eq!(page["page"]["offset"], 100);
        assert_eq!(page["page"]["include_offline"], true);
        assert!(page.get("root").is_none());
        q.limit_to_folder();
        let listing = Server::page(&q, Some(101)).unwrap();
        assert_eq!(listing["root"], 6);
        assert_eq!(listing["parent"], 77);
        assert_eq!(listing["extension"], "png");
        assert!(listing.get("term").is_none());
        assert!(listing.get("scopeRoot").is_none());
        let locate = Server::page(&q, None).unwrap();
        assert!(locate["page"].get("offset").is_none());
        assert!(locate["page"].get("limit").is_none());
        assert_eq!(locate["parent"], 77);
        assert_eq!(locate["extension"], "png");
        q.set_scope(SearchScope::Folder);
        q.root = None;
        assert!(Server::page(&q, Some(101)).is_err());
    }
}
