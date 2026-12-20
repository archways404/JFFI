use super::*;

fn indexed_folder(query: &Query) -> Option<Key> {
    if query.searching() || query.browsing() {
        return None;
    }
    Some((query.root?, query.trail.last().map_or(0, |f| f.id)))
}

fn validate_indexed(items: &[Source], query: &Query, dest: Key) -> engine::Result<()> {
    if items.iter().any(|item| item.in_folder(dest)) {
        return Err("Choose a different destination folder.".into());
    }
    if items.iter().any(|item| {
        let (root, id) = item.key();
        root == dest.0 && query.trail.iter().any(|f| f.id == id)
    }) {
        return Err("Choose a destination outside the selected folders.".into());
    }
    Ok(())
}

impl Explorer {
    pub(super) fn other_pane(&self) -> Option<Entity<Self>> {
        self.split
            .clone()
            .or_else(|| self.parent_pane.as_ref()?.upgrade())
    }

    pub(super) fn indexed_destination(&self) -> Option<Key> {
        indexed_folder(&self.query)
    }

    pub(crate) fn refresh_peer(&self, cx: &mut Context<Self>) {
        let Some(peer) = self.other_pane() else {
            return;
        };
        // Finish the source update first. A busy peer will see changes via its
        // directory watcher or the normal index revision check.
        let peer = peer.downgrade();
        cx.defer(move |cx| {
            let _ = peer.update(cx, |peer, cx| {
                if !peer.loading
                    && !peer.appending
                    && peer.operation.is_none()
                    && !peer.transferring()
                    && peer.edit.is_none()
                    && !peer.renaming_many()
                    && !peer.preview_open()
                    && peer.pending_selection.is_none()
                {
                    let error = peer.error.take();
                    peer.reload_in_place(cx);
                    peer.error = error;
                }
            });
        });
    }

    pub(super) fn send_to_pane(&mut self, copy: bool, _w: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(peer) = self.other_pane() else {
            return;
        };
        let other = peer.read(cx);
        if other.loading
            || other.operation.is_some()
            || other.edit.is_some()
            || other.renaming_many()
            || other.preview_open()
            || other.address_open()
            || other.query.searching()
            || other.at_home()
        {
            return self.inform("Open a destination folder in the other pane", cx);
        }
        let live = self.query.browsing();
        let selection = &self.actions.selected;
        if selection.is_empty() {
            return self.inform("Select files or folders first", cx);
        }
        if self
            .rows
            .iter()
            .filter(|row| selection.contains(&key(row)))
            .any(|row| {
                !matches!(row.kind.as_str(), "file" | "directory") || (!live && !self.movable(row))
            })
        {
            return self.inform("Some selected items are unavailable", cx);
        }

        // Snapshot the destination on invocation. Changing the other pane
        // while a job is queued must never redirect that job.
        if let Some(dest) = other.indexed_destination() {
            if live {
                #[cfg(windows)]
                if copy {
                    let paths = self
                        .rows
                        .iter()
                        .filter(|row| selection.contains(&key(row)))
                        .filter_map(|row| self.live_path(row))
                        .collect();
                    return self.copy_from_paths(paths, dest, None, cx);
                }
                #[cfg(windows)]
                return self.inform("Use Shift+F5 to copy into an indexed folder", cx);
                #[cfg(not(windows))]
                return self.inform("Index the source folder to transfer these items", cx);
            }
            let items = self.sources(None);
            if let Err(message) = validate_indexed(&items, &other.query, dest) {
                self.error = Some(message);
                cx.notify();
                return;
            }
            self.transfer(items, dest, copy, cx);
            return;
        }
        #[cfg(windows)]
        if let Some(target) = other.query.live.clone() {
            if live && let Some(source) = &self.query.live {
                if source == &target {
                    return self.inform("Choose a different destination folder", cx);
                }
                let paths = self
                    .rows
                    .iter()
                    .filter(|r| selection.contains(&key(r)))
                    .filter_map(|r| self.live_path(r))
                    .collect();
                return self.enqueue_live(paths, target, copy, _w, cx);
            }
            if copy {
                return self.copy_into_live(self.sources(None), target, _w, cx);
            }
            return self.inform("Copy files when crossing the index boundary", cx);
        }
        self.inform("Choose a writable folder in the other pane", cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Folder, Query, Source, indexed_folder, validate_indexed};

    #[test]
    fn search_results_never_become_an_implicit_destination() {
        let mut query = Query {
            root: Some(4),
            ..Default::default()
        };
        assert_eq!(indexed_folder(&query), Some((4, 0)));
        query.trail.push(Folder {
            id: 8,
            name: "Projects".into(),
        });
        query.set_category("images", false);
        assert_eq!(indexed_folder(&query), Some((4, 8)));
        query.set_category("images", true);
        assert_eq!(indexed_folder(&query), None);
        query.set_category("", false);
        query.set_search_term("draft".into());
        assert_eq!(indexed_folder(&query), None);
        query.live = Some("Local".into());
        assert_eq!(indexed_folder(&query), None);
    }

    #[test]
    fn same_folder_and_descendant_copies_are_refused_before_queueing() {
        let query = Query {
            root: Some(1),
            trail: [6, 8]
                .into_iter()
                .map(|id| Folder {
                    id,
                    name: format!("Folder {id}"),
                })
                .collect(),
            ..Default::default()
        };
        let dest = indexed_folder(&query).unwrap();
        let child = Source::new((1, 11), &query.trail);
        let ancestor = Source::new((1, 6), &[]);
        let other = Source::new((2, 6), &[]);
        assert!(validate_indexed(&[child], &query, dest).is_err());
        assert!(validate_indexed(&[other.clone(), ancestor], &query, dest).is_err());
        assert!(validate_indexed(&[other], &query, dest).is_ok());
    }
}
