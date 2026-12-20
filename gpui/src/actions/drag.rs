use super::*;
use std::path::PathBuf;

mod scroll;

#[derive(Default)]
pub(super) struct DragItems(std::cell::OnceCell<Payload>);

impl DragItems {
    fn payload(&self) -> Option<&Payload> {
        self.0.get().filter(|p| p.len() > 0)
    }
}

#[derive(Clone)]
enum Payload {
    Indexed(Vec<Source>),
    Local(Vec<PathBuf>),
}

impl Payload {
    fn len(&self) -> usize {
        match self {
            Self::Indexed(items) => items.len(),
            Self::Local(paths) => paths.len(),
        }
    }

    #[cfg(windows)]
    fn paths(self, engine: &Engine) -> engine::Result<Vec<PathBuf>> {
        match self {
            Self::Local(paths) => Ok(paths),
            Self::Indexed(items) => shell::resolve_many(engine, &items)
                .map(|paths| paths.into_iter().map(|(_, path)| path).collect()),
        }
    }
}

impl Explorer {
    pub(super) fn drag_source(
        &self,
        row: Stateful<Div>,
        id: Key,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let view = cx.weak_entity();
        row.on_drag(DragItems::default(), move |drag, _, w, cx| {
            let payload = drag.0.get_or_init(|| {
                let Some(view) = view.upgrade() else {
                    return Payload::Indexed(vec![]);
                };
                let this = view.read(cx);
                let Some(i) = this.rows.iter().position(|r| key(r) == id) else {
                    return Payload::Indexed(vec![]);
                };
                let single = (!this.row_selected(i)).then_some(i);
                if this.query.browsing() {
                    Payload::Local(
                        this.rows
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| {
                                single.map_or_else(|| this.row_selected(*index), |n| n == *index)
                            })
                            .filter_map(|(_, row)| this.live_path(row))
                            .collect(),
                    )
                } else {
                    Payload::Indexed(this.sources(single))
                }
            });
            let n = payload.len();
            let label =
                cx.new(|_| DragLabel(format!("{n} {}", if n == 1 { "item" } else { "items" })));
            scroll::begin(&label, w, cx);
            label
        })
    }

    pub(crate) fn listing_drop(&self, content: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        let area = self.scroll_on_file_drag(content.id("file-drop"), cx);
        if self.query.searching() || self.at_home() {
            return area;
        }
        let dest = (
            self.query.root.unwrap_or(0),
            self.query.trail.last().map_or(0, |f| f.id),
        );
        self.accept_drop(area, dest, cx)
    }

    pub(super) fn accept_drop(
        &self,
        row: Stateful<Div>,
        dest: Key,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.accept_folder_drop(row, dest, 0, cx)
    }

    pub(crate) fn accept_folder_drop(
        &self,
        row: Stateful<Div>,
        dest: Key,
        _parent_steps: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let highlight = self.palette().select;
        let row = row
            .drag_over::<DragItems>(move |s, _, _, _| s.bg(rgba((highlight << 8) | 0x85)))
            .on_drop(cx.listener(move |this, drag: &DragItems, w, cx| {
                cx.stop_propagation();
                let Some(payload) = drag.payload() else {
                    return;
                };
                let m = w.modifiers();
                let copy = m.control || (cfg!(target_os = "macos") && m.alt);
                if let Payload::Indexed(items) = payload
                    && dest.0 != 0
                {
                    this.transfer(items.clone(), dest, copy, cx);
                } else {
                    #[cfg(windows)]
                    this.drop_paths(payload.clone(), dest, _parent_steps, copy, w, cx);
                }
            }));
        #[cfg(windows)]
        let row = row
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(rgba((highlight << 8) | 0x85)))
            .on_drop(cx.listener(move |this, external: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                this.drop_paths(
                    Payload::Local(external.paths().to_vec()),
                    dest,
                    _parent_steps,
                    true,
                    w,
                    cx,
                );
            }));
        row
    }

    #[cfg(windows)]
    fn drop_paths(
        &mut self,
        payload: Payload,
        dest: Key,
        parent_steps: usize,
        copy: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || payload.len() == 0 {
            return;
        }
        if dest.0 != 0 {
            // Moving across the index boundary would remove the original
            // outside the indexer's control. A path drop always copies.
            return match payload {
                Payload::Local(paths) => self.copy_from_paths(paths, dest, None, cx),
                Payload::Indexed(items) => self.transfer(items, dest, copy, cx),
            };
        }
        let Some(mut target) = self
            .query
            .live
            .as_ref()
            .and_then(|path| path.ancestors().nth(parent_steps))
            .map(PathBuf::from)
        else {
            return;
        };
        if dest.1 != 0 {
            let Some(folder) = self
                .rows
                .iter()
                .find(|row| key(row) == dest && row.kind == "directory")
            else {
                return;
            };
            target.push(&folder.name);
        }
        match payload {
            Payload::Local(paths) => self.enqueue_live(paths, target, copy, w, cx),
            Payload::Indexed(items) => self.copy_into_live(items, target, w, cx),
        }
    }

    #[cfg(windows)]
    pub(super) fn copy_into_live(
        &mut self,
        items: Vec<Source>,
        target: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.operation = Some("Preparing copy…");
        cx.notify();
        let engine = self.engine.clone();
        let generation = self.generation;
        let task = cx.background_spawn(async move { Payload::Indexed(items).paths(&engine) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, w, cx| {
                this.operation = None;
                cx.notify();
                if this.generation != generation {
                    return;
                }
                match result {
                    Ok(paths) => this.enqueue_live(paths, target, true, w, cx),
                    Err(e) => {
                        this.error = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn outbound(&self, shell: Div, cx: &mut Context<Self>) -> Div {
        if self.secondary {
            return shell;
        }
        let shell = scroll::track_window(shell, self.window_handle.window_id(), cx);
        #[cfg(windows)]
        {
            shell.on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragItems>, w, cx| {
                    if event.bounds.contains(&event.event.position) || !cx.has_active_drag() {
                        return;
                    }
                    let Some(payload) = event.drag(cx).0.get().cloned() else {
                        return;
                    };
                    if !cx.stop_active_drag(w) {
                        return;
                    }
                    let owner = native::release_capture();
                    let engine = this.engine.clone();
                    let task = cx.background_spawn(async move {
                        let paths = payload.paths(&engine)?;
                        native::start(paths, owner)
                    });
                    cx.spawn(async move |this, cx| {
                        if let Err(e) = task.await {
                            let _ = this.update(cx, |this, cx| {
                                this.error = Some(e);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }),
            )
        }
        #[cfg(not(windows))]
        shell
    }
}

#[cfg(windows)]
mod native {
    use std::path::PathBuf;
    use windows::{
        Win32::{
            Foundation::HWND,
            System::{
                Com::{CoTaskMemFree, IDataObject},
                Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize},
            },
            UI::{
                Input::KeyboardAndMouse::{
                    GetActiveWindow, GetAsyncKeyState, ReleaseCapture, VK_LBUTTON,
                },
                Shell::{
                    BHID_DataObject, Common::ITEMIDLIST, SHCreateShellItemArrayFromIDLists,
                    SHDoDragDrop, SHParseDisplayName,
                },
            },
        },
        core::{HSTRING, Result},
    };
    pub fn release_capture() -> usize {
        unsafe {
            let owner = GetActiveWindow();
            let _ = ReleaseCapture();
            owner.0 as usize
        }
    }

    struct Ole;
    impl Drop for Ole {
        fn drop(&mut self) {
            unsafe { OleUninitialize() }
        }
    }
    struct Paths(Vec<*const ITEMIDLIST>);
    impl Drop for Paths {
        fn drop(&mut self) {
            for p in &self.0 {
                unsafe { CoTaskMemFree(Some((*p).cast())) }
            }
        }
    }

    fn data(paths: &[PathBuf]) -> Result<IDataObject> {
        let mut ids = Paths(Vec::with_capacity(paths.len()));
        unsafe {
            for path in paths {
                let mut id = std::ptr::null_mut();
                SHParseDisplayName(
                    &HSTRING::from(dunce::simplified(path).as_os_str()),
                    None,
                    &mut id,
                    0,
                    None,
                )?;
                ids.0.push(id);
            }
            SHCreateShellItemArrayFromIDLists(&ids.0)?.BindToHandler(None, &BHID_DataObject)
        }
    }

    // Shell drag runs a nested message loop. Keep it off GPUI's event dispatch
    // stack so another JFFI window can receive the native CF_HDROP.
    pub fn start(paths: Vec<PathBuf>, owner: usize) -> crate::engine::Result<()> {
        if owner == 0 || paths.is_empty() {
            return Ok(());
        }
        std::thread::Builder::new()
            .spawn(move || -> Result<()> {
                unsafe {
                    OleInitialize(None)?;
                    let _ole = Ole;
                    let data = data(&paths)?;
                    if GetAsyncKeyState(VK_LBUTTON.0.into()) < 0 {
                        SHDoDragDrop(Some(HWND(owner as *mut _)), &data, None, DROPEFFECT_COPY)?;
                    }
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "Windows drag interrupted.".to_string())?
            .map_err(|e| e.to_string())
    }

    #[cfg(test)]
    #[test]
    fn native_shell_drag_provides_file_drop_data() {
        use windows::Win32::System::{
            Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
            Ole::CF_HDROP,
        };
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("Åland.txt");
        std::fs::write(&file, b"test").unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            let _ole = Ole;
            let source = data(&[file]).unwrap();
            let format = FORMATETC {
                cfFormat: CF_HDROP.0,
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as _,
                ..Default::default()
            };
            assert!(source.QueryGetData(&format).is_ok());
        }
    }
}
