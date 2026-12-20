use super::Folder;
#[cfg(test)]
use super::PAGE;
use std::path::PathBuf;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchScope {
    /// Plain text searches all indexed locations. Live folders filter locally.
    #[default]
    Automatic,
    /// The toolbar filters immediate children, including in an offline index.
    Direct,
    /// Search this indexed folder and its descendants.
    Folder,
    /// Sidebar or explicitly global search, even if started in a live folder.
    All,
}

mod bounds;
mod matching;
pub use matching::Matching;
mod terms;
pub(crate) use terms::{Filter, Terms};

#[derive(Default, Clone)]
pub struct Query {
    pub live: Option<PathBuf>,
    pub root: Option<i64>,
    pub trail: Vec<Folder>,
    pub term: Terms,
    pub category: &'static str,
    pub scope: SearchScope,
    pub offset: usize,
    pub sort: Option<&'static str>,
    pub descending: bool,
    pub include_offline: bool,
    pub matching: Matching,
    // Snapshot once for a results list, including subsequent pages and End
    // jumps. Opening another file must not reorder a page already on screen.
    pub recent_ids: std::sync::Arc<[i64]>,
    pub frequent_ids: std::sync::Arc<[i64]>,
}

impl Query {
    pub fn browsing(&self) -> bool {
        self.live.is_some() && !self.searching()
    }

    pub fn set_category(&mut self, category: &'static str, all_locations: bool) {
        self.category = category;
        if category.is_empty() {
            if self.term.is_empty() {
                self.scope = SearchScope::Automatic;
            }
        } else if all_locations {
            self.scope = SearchScope::All;
        } else {
            self.limit_to_folder();
        }
        self.offset = 0;
    }

    pub fn limit_to_folder(&mut self) {
        self.set_scope(SearchScope::Direct);
    }

    pub fn set_scope(&mut self, scope: SearchScope) {
        self.scope = scope;
        self.offset = 0;
    }

    pub fn set_search_term(&mut self, term: String) {
        self.term = term.into();
        self.offset = 0;
    }

    /// Edits from the folder toolbar start with immediate children. Once
    /// searching, keep the current scope for every additional condition.
    pub fn set_filter(&mut self, field: Filter, value: Option<&str>, toolbar: bool) {
        let local = toolbar && !self.searching();
        self.set_search_term(self.term.with_filter(field, value));
        if !self.filtered() {
            self.scope = SearchScope::Automatic;
        } else if local {
            self.limit_to_folder();
        }
    }

    pub fn clear_filters(&mut self) {
        self.category = "";
        self.set_search_term(self.term.name().to_owned());
        if self.term.is_empty() {
            self.scope = SearchScope::Automatic;
        }
    }

    pub fn filtered(&self) -> bool {
        !self.term.is_empty() || !self.category.is_empty()
    }

    pub fn available(&self, roots: &[super::Location]) -> bool {
        self.live.is_some() || roots.iter().any(|r| Some(r.root_id) == self.root)
    }

    /// A removed location must not silently broaden a local query.
    pub fn fall_back_to_root(&mut self, root: Option<i64>) {
        if root.is_none() || !self.global_scope() {
            self.term.clear();
            self.category = "";
            self.scope = SearchScope::Automatic;
        }
        self.root = root;
        self.trail.clear();
        self.offset = 0;
    }

    pub fn global_scope(&self) -> bool {
        match self.scope {
            SearchScope::Automatic => self.live.is_none(),
            SearchScope::All => true,
            SearchScope::Direct | SearchScope::Folder => false,
        }
    }

    pub fn searching(&self) -> bool {
        match self.scope {
            SearchScope::Automatic => self.live.is_none() && !self.term.is_empty(),
            // Typing a name with a toolbar filter searches the tree. Emptying
            // the name field restores the direct children with the same filter.
            SearchScope::Direct => {
                self.live.is_none() && !self.term.is_empty() && !self.term.name().is_empty()
            }
            SearchScope::Folder => self.live.is_none() && self.filtered(),
            SearchScope::All => self.filtered(),
        }
    }

    pub fn scoped(&self) -> bool {
        !self.global_scope() && self.searching()
    }

    #[cfg(test)]
    pub fn args(&self) -> Option<(&'static str, Vec<String>)> {
        self.page_args(PAGE + 1)
    }

    pub(crate) fn page_args(&self, limit: usize) -> Option<(&'static str, Vec<String>)> {
        let (cmd, mut args) = self.listing_args()?;
        args.extend([
            "--limit".into(),
            limit.to_string(),
            "--offset".into(),
            self.offset.to_string(),
        ]);
        Some((cmd, args))
    }

    pub(crate) fn listing_args(&self) -> Option<(&'static str, Vec<String>)> {
        let terms = &self.term;
        let (cmd, mut args) = if self.searching() {
            let mut args = vec![terms.name().to_owned()];
            if self.scoped() {
                args.extend(["--scope-root".into(), self.root?.to_string()]);
                if let Some(folder) = self.trail.last() {
                    args.extend(["--scope-parent".into(), folder.id.to_string()]);
                }
            }
            if self.matching.fuzzy {
                args.push("--fuzzy".into());
            }
            if self.matching.hide_noise {
                args.push("--hide-noise".into());
            }
            if self.include_offline {
                args.push("--include-offline".into());
            }
            ("search", args)
        } else {
            let mut args = vec![self.root?.to_string()];
            if let Some(folder) = self.trail.last() {
                args.extend(["--parent".into(), folder.id.to_string()]);
            }
            ("list", args)
        };
        if !self.category.is_empty() {
            args.extend(["--category".into(), self.category.into()]);
        }
        if let Some(ext) = terms.extension() {
            args.extend(["--extension".into(), ext.into()]);
        }
        for (flag, _, value) in terms.bounds() {
            args.extend([flag.into(), value.to_string()]);
        }
        if let Some(column) = self.sort {
            args.extend([
                "--sort".into(),
                column.into(),
                "--direction".into(),
                if self.descending { "desc" } else { "asc" }.into(),
            ]);
        }
        Some((cmd, args))
    }
}

#[cfg(test)]
mod tests {
    use super::{Folder, Query, SearchScope};

    fn nested() -> Query {
        Query {
            root: Some(2),
            trail: vec![Folder {
                id: 8,
                name: "Library".into(),
            }],
            offset: 300,
            ..Default::default()
        }
    }

    #[test]
    fn toolbar_filter_returns_to_direct_listing_after_name_search() {
        let mut q = nested();
        q.set_category("images", false);
        q.set_search_term("ext:png".into());
        assert_eq!(q.args().unwrap().0, "list");
        assert_eq!(q.offset, 0);
        q.set_search_term("Arc ext:png".into());
        assert_eq!(
            q.args().unwrap().1,
            [
                "Arc",
                "--scope-root",
                "2",
                "--scope-parent",
                "8",
                "--category",
                "images",
                "--extension",
                "png",
                "--limit",
                "101",
                "--offset",
                "0"
            ]
        );
        q.set_search_term(String::new());
        assert!(!q.searching());
        assert_eq!(q.category, "images");
        q.set_category("images", true);
        assert!(q.searching() && !q.scoped());
        q.set_scope(SearchScope::Folder);
        assert!(q.scoped());
        q.set_category("", false);
        assert!(!q.searching());
    }

    #[test]
    fn live_folders_never_submit_an_unscoped_query_by_accident() {
        let mut q = Query {
            live: Some("photos".into()),
            ..Default::default()
        };
        q.set_search_term("ext:png".into());
        assert!(q.browsing());
        q.set_scope(SearchScope::All);
        assert!(!q.browsing());
        q.limit_to_folder();
        assert!(q.browsing());
        q.live = None;
        q.set_scope(SearchScope::Folder);
        assert!(q.args().is_none());
    }

    #[test]
    fn removed_location_does_not_change_the_scope_of_a_local_search() {
        let mut q = nested();
        q.set_scope(SearchScope::Folder);
        q.set_search_term("photo".into());
        q.fall_back_to_root(Some(9));
        assert_eq!(q.root, Some(9));
        assert!(!q.filtered());
        assert_eq!(q.args().unwrap().0, "list");
        q.set_search_term("report".into());
        q.fall_back_to_root(Some(10));
        assert!(q.searching());
        assert_eq!(q.term.as_str(), "report");
        q.fall_back_to_root(None);
        assert!(!q.filtered());
    }
}
