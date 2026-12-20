//! Time the last edit in the real search box through the first correct GPUI paint.
//! Use the same directory as the interactive tests in docs/benchmarks/windows.md.
mod scroll;
use super::{ListingProbe, SceneTimer};
use crate::{Entry, Explorer, navigation};
use gpui::AppContext;
use gpui::{AsyncApp, AsyncWindowContext, Context, WeakEntity, Window};
use std::time::{Duration, Instant};

pub(crate) const OPTION: &str = "--benchmark-input";
pub(crate) const BURST: &str = "--benchmark-input-burst";
const TERMS: [&str; 8] = [
    "ambercedar",
    "cobaltbay",
    "emberline",
    "ivorypine",
    "mapleleap",
    "quartzsun",
    "riverstone",
    "velvetmoon",
];
const GROUPS: usize = 8;
const ROUNDS: usize = 10;
const DOCUMENTS: usize = GROUPS * (1024 - 8 - TERMS.len());

pub(crate) fn enabled() -> bool {
    std::env::args_os()
        .skip(1)
        .any(|a| a == OPTION || a == BURST)
}

pub(crate) fn begin(view: &mut Explorer, window: &mut Window, cx: &mut Context<Explorer>) {
    view.roots = view.engine.roots().expect("Cannot read fixture roots");
    view.location_labels = navigation::Labels::new(&view.roots, &view.drives);
    view.query.root = Some(view.roots.first().expect("Missing fixture root").root_id);
    view.search.update(cx, |input, cx| input.focus(window, cx));
    let first = ListingProbe::arm(view, |view| {
        view.rows.len() == GROUPS + 1 && view.rows.iter().any(|r| r.name == "Coverage")
    });
    view.load(false, cx);
    cx.spawn_in(window, async move |this, cx| {
        let burst = std::env::args_os().skip(1).any(|a| a == BURST);
        let mode = if burst { "input-burst" } else { "input" };
        let report = match measure(first, this.clone(), burst, cx).await {
            Ok(samples) => serde_json::json!({
                "mode": mode,
                "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
                "columns": TERMS,
                "results_per_edit": GROUPS,
                "samples_ms": samples,
                "verified_total": DOCUMENTS,
            }),
            Err(why) => serde_json::json!({"mode": mode, "error": why}),
        };
        if let Ok(search) = this.update_in(cx, |view, _, _| {
            view.request = None;
            std::mem::take(&mut view.engine.search)
        }) {
            cx.background_spawn(async move { search.close_and_wait() })
                .await;
        }
        super::save_report(&report);
        AsyncApp::update(cx, |cx| cx.quit());
    })
    .detach();
}

// Check every relative path, regardless of search ranking. A duplicate,
// a missing file or a result from a previous edit cannot end the clock.
fn matches(rows: &[Entry], term: &str) -> bool {
    rows.len() == GROUPS
        && (1..=GROUPS).all(|n| {
            let folder = format!("Set {n:02}");
            let file = format!("{term}-{n:02}.txt");
            rows.iter().any(|r| {
                r.name == file
                    && r.kind == "file"
                    && matches!(r.trail.as_slice(), [parent] if parent.name == folder)
            })
        })
}

async fn measure(
    first: SceneTimer,
    this: WeakEntity<Explorer>,
    burst: bool,
    cx: &mut AsyncWindowContext,
) -> Result<Vec<[f64; TERMS.len()]>, &'static str> {
    first.wait(cx).await?;
    super::await_foreground(cx).await?;
    let mut samples = Vec::with_capacity(ROUNDS);
    for round in 0..=ROUNDS {
        let mut row = [0.; TERMS.len()];
        for (i, term) in TERMS.into_iter().enumerate() {
            // Stagger the edits relative to the display's refresh cycle.
            let delay = 85 + (round * 37 + i * 19) % 93;
            cx.background_executor()
                .timer(Duration::from_millis(delay as u64))
                .await;
            // Separate updates deliver two real Change events without an
            // intervening frame. Only the final edit starts the clock.
            if burst {
                this.update_in(cx, |view, window, cx| {
                    view.search
                        .update(cx, |input, cx| input.replace_all(&term[..1], window, cx));
                })
                .map_err(|_| "Window closed during the first edit.")?;
            }
            let (start, scene) = this
                .update_in(cx, |view, window, cx| -> Result<_, &'static str> {
                    super::check_window(view, window)?;
                    if burst && (!view.loading || view.query.term.as_str() != &term[..1]) {
                        return Err("The first edit did not leave a pending search.");
                    }
                    let scene = ListingProbe::arm(view, move |view| {
                        view.query.term.as_str() == term && !view.more && matches(&view.rows, term)
                    });
                    let start = Instant::now();
                    // set_value is silent. replace_all goes through InputEvent::Change,
                    // the normal asynchronous read and the usual redraw path.
                    view.search
                        .update(cx, |input, cx| input.replace_all(term, window, cx));
                    Ok((start, scene))
                })
                .map_err(|_| "Window closed during search benchmark.")??;
            let end = scene.wait(cx).await?;
            row[i] = end
                .checked_duration_since(start)
                .ok_or("Paint preceded the edit.")?
                .as_secs_f64()
                * 1000.;
        }
        // Warm each term once before collecting measurements.
        if round != 0 {
            samples.push(row);
        }
    }
    check_total(&this, cx).await?;
    check_folders(&this, cx).await?;
    Ok(samples)
}

// After timing the eight-name searches, check a query whose complete
// result is much larger than the loaded pages. Appending must not cancel
// or reset the pending total. This check is outside all timed intervals.
async fn check_total(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    const QUERY: &str = "Document ext:txt";
    let first = this
        .update_in(cx, |view, window, cx| {
            let scene = ListingProbe::arm(view, |view| {
                view.query.term.as_str() == QUERY && view.rows.len() >= crate::PAGE && view.more
            });
            view.search
                .update(cx, |input, cx| input.replace_all(QUERY, window, cx));
            scene
        })
        .map_err(|_| "Window closed before count check.")?;
    first.wait(cx).await?;
    super::await_foreground(cx).await?;
    let counted = this
        .update_in(cx, |view, _, cx| {
            let scene = ListingProbe::arm(view, |view| {
                view.query.term.as_str() == QUERY
                    && view.rows.len() >= 2 * crate::PAGE
                    && view.more
                    && view.listing_total() == Some(DOCUMENTS)
                    && view.listing_count() == "8,064 items"
                    && view
                        .rows
                        .iter()
                        .all(|row| row.name.starts_with("Document-"))
            });
            view.append_page(cx);
            scene
        })
        .map_err(|_| "Window closed during count check.")?;
    counted
        .wait(cx)
        .await
        .map_err(|_| "Expected 8,064 results after loading the second page.")?;
    scroll::search(this, cx).await?;
    use crate::actions::FolderSelection;
    for (action, absolute, name) in [
        (
            FolderSelection::End {
                extend: false,
                focus_only: false,
            },
            DOCUMENTS - 1,
            "Document-08-1024.txt",
        ),
        (
            FolderSelection::Home {
                extend: false,
                focus_only: false,
            },
            0,
            "Document-01-0017.txt",
        ),
    ] {
        let scene = this
            .update_in(cx, |view, _, cx| {
                let scene = ListingProbe::arm(view, move |view| {
                    view.query.term.as_str() == QUERY
                        && view.rows.len() < DOCUMENTS
                        && view.selected.is_some_and(|index| {
                            view.row_position(index) == absolute
                                && view.rows.get(index).is_some_and(|row| row.name == name)
                        })
                });
                view.apply_folder_selection(action, cx);
                scene
            })
            .map_err(|_| "Window closed during search navigation.")?;
        scene
            .wait(cx)
            .await
            .map_err(|_| "Search jump did not select the expected result.")?;
    }
    Ok(())
}

// Exercise a real search-to-folder transition, then supersede one in
// flight. Neither the old hits nor the intermediate folder can take input.
async fn check_folders(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    let folder = this
        .update_in(cx, |view, window, cx| {
            let (root, trail) = view
                .rows
                .first()
                .map(|r| (r.root_id, r.trail.clone()))
                .ok_or("Missing first hit")?;
            let scene = ListingProbe::arm(view, |view| {
                !view.query.searching()
                    && view.query.trail.last().is_some_and(|f| f.name == "Set 01")
                    && view.rows.first().is_some_and(|r| r.name == "0001-01.txt")
                    && view.listing_delay.is_none()
            });
            view.navigate(root, trail, window, cx);
            if !view.loading || !view.rows.is_empty() || view.pane_status().is_some() {
                return Err("The previous search or a status message survived navigation");
            }
            Ok(scene)
        })
        .map_err(|_| "Window closed opening a folder")??;
    folder.wait(cx).await?;
    scroll::folder(this, cx).await?;
    let root = this
        .update_in(cx, |view, window, cx| {
            let root = view.query.root.ok_or("Lost fixture root")?;
            let scene = ListingProbe::arm(view, |view| {
                view.query.trail.is_empty()
                    && view.rows.len() == GROUPS + 1
                    && view.listing_delay.is_none()
                    && view.rows.iter().all(|row| row.kind == "directory")
            });
            let trail = view.query.trail.clone();
            view.navigate(root, vec![], window, cx);
            view.navigate(root, trail, window, cx);
            view.navigate(root, vec![], window, cx);
            Ok::<_, &'static str>(scene)
        })
        .map_err(|_| "Window closed returning to the root")??;
    root.wait(cx).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{GROUPS, TERMS, matches};
    use crate::{Entry, Folder};

    #[test]
    fn only_a_complete_set_of_the_current_terms_files_finishes_a_sample() {
        let term = TERMS[0];
        let mut rows: Vec<Entry> = (1..=GROUPS)
            .rev()
            .map(|n| Entry {
                root_id: 1,
                id: n as i64,
                name: format!("{term}-{n:02}.txt"),
                trail: vec![Folder {
                    id: 100 + n as i64,
                    name: format!("Set {n:02}"),
                }],
                kind: "file".into(),
                extension: None,
                size: None,
                file_type: None,
                modified_ms: None,
                category: "documents".into(),
            })
            .collect();
        assert!(matches(&rows, term));
        assert!(!matches(&rows, TERMS[1]));
        assert!(!matches(&rows[1..], term));
        rows[0].kind = "link".into();
        assert!(!matches(&rows, term));
        rows[0].kind = "file".into();
        rows[0].trail[0].name = "Wrong".into();
        assert!(!matches(&rows, term));
        rows[0] = rows[1].clone();
        assert!(!matches(&rows, term));
    }
}
