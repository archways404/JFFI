//! Untimed, foreground checks against real indexed results. Drive the same
//! scrollbar handle as the native widget and wait for each resulting paint.
use super::{DOCUMENTS, Explorer, ListingProbe};
use crate::actions::{FolderSelection, key};
use gpui::{AsyncWindowContext, WeakEntity, point, px};
use gpui_component::scroll::ScrollbarHandle;

fn document(rank: usize) -> String {
    format!(
        "Document-{:02}-{:04}.txt",
        rank / 1008 + 1,
        rank % 1008 + 17
    )
}

async fn drag(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
    destination: usize,
    total: usize,
) -> Result<(), &'static str> {
    let (scene, top) = this
        .update_in(cx, |view, _, cx| {
            let handle = view.listing_handle();
            let columns = view.gallery_cols.max(1);
            let height = view.listing_height();
            let top = destination / columns * columns;
            if handle.content_size().height != px(total.div_ceil(columns) as f32 * height) {
                return Err("The scrollbar is shorter than the listing");
            }
            let scene = ListingProbe::arm(view, move |view| {
                let start = view.query.offset;
                let len = view.window_len();
                let y = -f32::from(view.scroll.0.borrow().base_handle.offset().y);
                !view.appending
                    && view.listing_total() == Some(total)
                    && len <= 900
                    && (start..start + len).contains(&top)
                    && start + view.listing_lines().first((y / height).round() as usize) == top
            });
            // Supersede an in-flight read before the user releases the thumb.
            let intermediate = if destination > total / 3 {
                total / 4
            } else {
                total * 3 / 4
            };
            handle.set_offset(point(
                px(0.),
                px(-((intermediate / columns) as f32 * height)),
            ));
            view.follow_scrollbar(cx);
            handle.set_offset(point(px(0.), px(-((top / columns) as f32 * height))));
            cx.notify();
            Ok((scene, top))
        })
        .map_err(|_| "Window closed during a scrollbar jump")??;
    scene
        .wait(cx)
        .await
        .map_err(|_| "The thumb did not reach the requested file")?;
    this.update_in(cx, |view, _, _| {
        let span = view.window_range();
        if view.query.offset > top || view.query.offset + span.len() <= top {
            return Err("The viewport is outside the loaded rows");
        }
        let row = &view.rows[span.start + (top - view.query.offset)];
        let expected = if view.query.searching() {
            document(top)
        } else {
            // In Set 01 eight numbered names and two alphabetic names
            // sort before the Document files.
            document(top - 10)
        };
        if row.name != expected {
            return Err("The scrollbar landed on the wrong file");
        }
        Ok(())
    })
    .map_err(|_| "Window closed checking scrollbar position")?
}

// Change columns without fetching a new window. The same document should
// remain in the first visible line and agree with the whole-list scrollbar.
async fn reflow(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
    mut top: usize,
) -> Result<(), &'static str> {
    use crate::view::GallerySize;
    for size in [
        GallerySize::Tiny,
        GallerySize::ExtraLarge,
        GallerySize::Medium,
    ] {
        let scene = this
            .update_in(cx, |view, _, cx| {
                view.remember_listing_position(None);
                view.gallery = true;
                view.layout.gallery_size = size;
                let scene = ListingProbe::arm(view, |view| {
                    view.gallery && view.gallery_cols == view.listing_columns()
                });
                cx.notify();
                scene
            })
            .map_err(|_| "Window closed changing gallery size")?;
        scene.wait(cx).await?;
        top = this
            .update_in(cx, |view, _, _| {
                let columns = view.gallery_cols;
                let expected = top / columns * columns;
                let height = view.listing_height();
                let local = -f32::from(view.scroll.0.borrow().base_handle.offset().y) / height;
                let first = view.listing_lines().first(local.round() as usize);
                let global = -f32::from(view.listing_handle().offset().y) / height;
                if view.query.offset + first != expected
                    || (global - (expected / columns) as f32).abs() > 0.01
                    || view.rows[view.window_range()]
                        .get(first)
                        .is_none_or(|r| r.name != document(expected))
                {
                    return Err("Gallery reflow changed the visible line or scrollbar position");
                }
                Ok(expected)
            })
            .map_err(|_| "Window closed checking gallery lines")??;
    }
    Ok(())
}

// Restore a partially visible row just before a read boundary. Fetching
// only through the top item would make GPUI clamp the scroll position.
async fn restore(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    let (scene, top) = this
        .update_in(cx, |view, _, cx| {
            let top = view.query.offset + 299;
            let height = view.listing_height();
            let scene = ListingProbe::arm(view, move |view| {
                let offset = -f32::from(view.scroll.0.borrow().base_handle.offset().y);
                (view.query.offset as f32 + offset / height - (top as f32 + 0.25)).abs() < 0.01
            });
            view.listing_handle()
                .set_offset(point(px(0.), px(-((top as f32 + 0.25) * height))));
            cx.notify();
            (scene, top)
        })
        .map_err(|_| "Window closed preparing a partial-row restore")?;
    scene.wait(cx).await?;
    this.update_in(cx, |view, _, cx| {
        let scene = ListingProbe::arm(view, |view| view.listing_total() == Some(DOCUMENTS));
        view.reload_in_place(cx);
        scene
    })
    .map_err(|_| "Window closed restoring a partial row")?
    .wait(cx)
    .await?;
    this.update_in(cx, |view, _, _| {
        let handle = view.scroll.0.borrow().base_handle.clone();
        let local = -f32::from(handle.offset().y) / view.listing_height();
        let visible = f32::from(handle.bounds().size.height) / view.listing_height();
        let row = view.rows[view.window_range()].get(local.floor() as usize);
        if (view.query.offset as f32 + local - (top as f32 + 0.25)).abs() > 0.01
            || local + visible > view.window_len() as f32
            || row.is_none_or(|r| r.name != document(top))
        {
            return Err("Refresh moved the top document or clipped the viewport");
        }
        Ok(())
    })
    .map_err(|_| "Window closed checking a partial-row restore")?
}

pub(super) async fn search(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    let selected = this
        .update_in(cx, |view, _, _| {
            view.select_row(7, false, false);
            key(&view.rows[7])
        })
        .map_err(|_| "Window closed selecting a file")?;
    fast_wheel(this, cx).await?;
    drag(this, cx, 4139, DOCUMENTS).await?;
    this.update_in(cx, |view, _, _| {
        if view
            .selected
            .is_none_or(|i| view.row_position(i) != 7 || key(&view.rows[i]) != selected)
            || view.rows.len() != view.window_len() + 1
        {
            return Err("The selected file did not survive eviction");
        }
        Ok(())
    })
    .map_err(|_| "Window closed entering the gallery")??;
    restore(this, cx).await?;
    drag(this, cx, 4139, DOCUMENTS).await?;
    reflow(this, cx, 4139).await?;
    drag(this, cx, 7003, DOCUMENTS).await?;
    drag(this, cx, 1241, DOCUMENTS).await?;
    this.update_in(cx, |view, _, cx| {
        view.remember_listing_position(None);
        view.gallery = false;
        let scene = ListingProbe::arm(view, |view| !view.gallery && view.gallery_cols == 1);
        cx.notify();
        scene
    })
    .map_err(|_| "Window closed leaving the gallery")?
    .wait(cx)
    .await?;
    drag(this, cx, 0, DOCUMENTS).await?;
    this.update_in(cx, |view, _, _| {
        if view.selected != Some(7)
            || !view.actions.selected.contains(&selected)
            || view.rows.len() != view.window_len()
        {
            return Err("A selected file was lost or duplicated on return");
        }
        Ok(())
    })
    .map_err(|_| "Window closed checking selection")??;
    selection_memory(this, cx).await
}

async fn selection_memory(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    let scene = this
        .update_in(cx, |view, _, cx| {
            let scene = ListingProbe::arm(view, |view| {
                view.pending_selection.is_none() && view.actions.selected.len() == DOCUMENTS
            });
            view.apply_folder_selection(FolderSelection::All, cx);
            cx.notify();
            scene
        })
        .map_err(|_| "Window closed during Select All")?;
    scene
        .wait(cx)
        .await
        .map_err(|_| "Select All skipped search matches")?;
    let cleared = this
        .update_in(cx, |view, _, cx| {
            let scene = ListingProbe::arm(view, |view| view.actions.selected.is_empty());
            view.clear_selection();
            cx.notify();
            scene
        })
        .map_err(|_| "Window closed while clearing a selection")?;
    cleared.wait(cx).await?;
    this.update_in(cx, |view, _, _| {
        if view.rows.len() > 900 || view.listing_total() != Some(DOCUMENTS) {
            return Err("Clearing a large selection retained its rows or lost the count");
        }
        Ok(())
    })
    .map_err(|_| "Window closed while checking selection memory")?
}

pub(super) async fn folder(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    let counted = this
        .update_in(cx, |view, _, cx| {
            let scene = ListingProbe::arm(view, |view| view.listing_total() == Some(1024));
            cx.notify();
            scene
        })
        .map_err(|_| "Window closed during folder count")?;
    counted.wait(cx).await?;
    let selected = this
        .update_in(cx, |view, window, cx| {
            view.focus.focus(window, cx);
            view.select_row(7, false, false);
            key(&view.rows[7])
        })
        .map_err(|_| "Window closed selecting a file")?;
    for preview in [true, false] {
        drag(this, cx, 780, 1024).await?;
        if preview {
            let scene = this
                .update_in(cx, |view, _, cx| {
                    let scene = ListingProbe::arm(view, move |view| {
                        view.query.offset > 0
                            && view.listing_total() == Some(1024)
                            && view.selected.is_some_and(|i| {
                                view.row_position(i) == 7
                                    && key(&view.rows[i]) == selected
                                    && view.local_row(i).is_none()
                            })
                    });
                    view.reload_in_place(cx);
                    scene
                })
                .map_err(|_| "Window closed refreshing the folder")?;
            scene
                .wait(cx)
                .await
                .map_err(|_| "Refresh lost an offscreen selection")?;
        }
        let scene = this
            .update_in(cx, |view, window, cx| {
                let scene = ListingProbe::arm(view, move |view| {
                    view.selected.is_some_and(|i| {
                        view.local_row(i) == Some(7)
                            && key(&view.rows[i]) == selected
                            && if preview {
                                view.preview_open()
                            } else {
                                view.edit.is_some_and(|e| e.renaming(&view.rows[i]))
                            }
                    })
                });
                view.focus.focus(window, cx);
                if preview {
                    view.show_preview(view.selected.ok_or("Lost the selected file")?, cx);
                } else {
                    view.start_edit(crate::EditAction::Rename, window, cx);
                }
                Ok::<_, &'static str>(scene)
            })
            .map_err(|_| "Window closed revealing a selection")??;
        scene.wait(cx).await.map_err(|_| {
            if preview {
                "Quick Look lost the selected file"
            } else {
                "Rename lost the selected file"
            }
        })?;
        this.update_in(cx, |view, window, cx| {
            view.close_preview(cx);
            view.cancel_edit(window, cx);
        })
        .map_err(|_| "Window closed leaving a selection")?;
    }
    drag(this, cx, 780, 1024).await?;
    let range = this
        .update_in(cx, |view, _, cx| {
            let index = view.window_range().start + (780 - view.query.offset);
            view.select_row(index, false, false);
            let scene = ListingProbe::arm(view, |view| {
                view.pending_selection.is_none()
                    && view.actions.selected.len() == 781
                    && view.selected == Some(0)
                    && view.rows[0].name == "0001-01.txt"
            });
            view.apply_folder_selection(
                FolderSelection::Home {
                    extend: true,
                    focus_only: false,
                },
                cx,
            );
            cx.notify();
            scene
        })
        .map_err(|_| "Window closed during Shift+Home")?;
    range
        .wait(cx)
        .await
        .map_err(|_| "The selection missed files outside the viewport")?;
    Ok(())
}

// A single high-resolution gesture can cross many buffers. Check the real
// local scroll handle, including the fractional position, after each paint.
async fn fast_wheel(
    this: &WeakEntity<Explorer>,
    cx: &mut AsyncWindowContext,
) -> Result<(), &'static str> {
    for (steps, expected) in [(2200., 2230.5), (-1100., 1100.), (4000., 1084.)] {
        let scene = this
            .update_in(cx, |view, window, cx| {
                let height = view.listing_height();
                let scene = ListingProbe::arm(view, move |view| {
                    let top = view.query.offset as f32
                        - f32::from(view.scroll.0.borrow().base_handle.offset().y) / height;
                    !view.appending && (top - expected).abs() < 0.01 && view.window_len() <= 900
                });
                view.scroll_files(px(-steps * height), true, window, cx);
                view.follow_scrollbar(cx);
                let extra = if steps == 4000. {
                    -16.
                } else {
                    steps.signum() * 30.5
                };
                view.scroll_files(px(-extra * height), true, window, cx);
                scene
            })
            .map_err(|_| "Window closed checking fast scrolling")?;
        scene
            .wait(cx)
            .await
            .map_err(|_| "A trackpad gesture stopped at a buffer boundary")?;
    }
    Ok(())
}
