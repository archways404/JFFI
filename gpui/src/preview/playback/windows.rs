//! Media Foundation renders directly into a non-interactive child window.
//! No decoded video buffers or Windows callback threads enter GPUI.
use super::{Kind, Snapshot, UNPLAYABLE};
use gpui::{Bounds, Pixels, Window};
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, path::Path};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Media::MediaFoundation::*,
    System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        SystemServices::SS_BLACKRECT,
    },
    UI::WindowsAndMessaging::*,
};
use windows_core::{BSTR, HRESULT, Interface, implement, w};

// Windows editions without the media components must still be able to launch
// the explorer. Load the three mfplat entry points only when opening media.
struct Foundation {
    shutdown: unsafe extern "system" fn() -> HRESULT,
    _library: Library,
}

impl Foundation {
    fn start() -> Option<(Self, IMFAttributes)> {
        type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
        type Create = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
        // SAFETY: These signatures match mfapi.h. The system DLL is retained
        // until after the player and its COM references have been released.
        unsafe {
            let library =
                Library::load_with_flags("mfplat.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let start = *library.get::<Startup>(b"MFStartup\0").ok()?;
            let create = *library.get::<Create>(b"MFCreateAttributes\0").ok()?;
            let shutdown = *library.get(b"MFShutdown\0").ok()?;
            start(MF_VERSION, MFSTARTUP_NOSOCKET).ok().ok()?;
            let guard = Self {
                shutdown,
                _library: library,
            };
            let mut attributes = None;
            create(&mut attributes, 2).ok().ok()?;
            Some((guard, attributes?))
        }
    }
}

impl Drop for Foundation {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

// Media Engine requires a callback even in rendering mode. The transport
// samples the engine on GPUI's main thread, including errors and end of file.
#[implement(IMFMediaEngineNotify)]
struct Notify;

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, _: u32, _: usize, _: u32) -> windows_core::Result<()> {
        Ok(())
    }
}

struct Screen {
    hwnd: HWND,
    rect: Cell<Option<RECT>>,
}

impl Screen {
    fn new(window: &Window) -> Option<Self> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return None;
        };
        // SAFETY: The child belongs to this live GPUI window. WS_DISABLED
        // sends mouse input to the parent so click-to-play keeps working.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS | WINDOW_STYLE(SS_BLACKRECT.0),
                0,
                0,
                1,
                1,
                Some(HWND(raw.hwnd.get() as _)),
                None,
                None,
                None,
            )
        }
        .ok()?;
        Some(Self {
            hwnd,
            rect: Cell::new(None),
        })
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub(super) struct Player {
    engine: IMFMediaEngineEx,
    screen: Option<Screen>,
    // Drop last, after all media objects.
    _foundation: Foundation,
}

impl Player {
    pub fn new(path: &Path, kind: Kind, window: &Window) -> Result<Self, &'static str> {
        Self::open(path, kind, window).ok_or(UNPLAYABLE)
    }

    fn open(path: &Path, kind: Kind, window: &Window) -> Option<Self> {
        let url = url::Url::from_file_path(dunce::simplified(path)).ok()?;
        let (foundation, attributes) = Foundation::start()?;
        // SAFETY: GPUI initializes OLE on the UI thread. The engine retains
        // the sink and is shut down before we destroy the render target.
        unsafe {
            let notify: IMFMediaEngineNotify = Notify.into();
            attributes
                .SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)
                .ok()?;
            let (screen, flags) = if kind == Kind::Video {
                let screen = Screen::new(window)?;
                attributes
                    .SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, screen.hwnd.0 as u64)
                    .ok()?;
                (Some(screen), 0)
            } else {
                (None, MF_MEDIA_ENGINE_AUDIOONLY.0 as u32)
            };
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)
                    .ok()?;
            let engine = factory
                .CreateInstance(flags, &attributes)
                .ok()?
                .cast()
                .ok()?;
            let player = Self {
                engine,
                screen,
                _foundation: foundation,
            };
            player
                .engine
                .SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)
                .ok()?;
            player.engine.SetSource(&BSTR::from(url.as_str())).ok()?;
            player.engine.Load().ok()?;
            Some(player)
        }
    }

    pub fn place(&self, bounds: Bounds<Pixels>, window: &Window) {
        let Some(screen) = &self.screen else { return };
        let mut w = 0;
        let mut h = 0;
        unsafe {
            if self
                .engine
                .GetVideoAspectRatio(Some(&mut w), Some(&mut h))
                .is_err()
                || w == 0
                || h == 0
            {
                return;
            }
            let scale = window.scale_factor();
            let width = f32::from(bounds.size.width) * scale;
            let height = f32::from(bounds.size.height) * scale;
            let fit = (width / w as f32).min(height / h as f32);
            let video_w = (fit * w as f32).round() as i32;
            let video_h = (fit * h as f32).round() as i32;
            let x =
                (f32::from(bounds.left()) * scale + (width - video_w as f32) / 2.).round() as i32;
            let y =
                (f32::from(bounds.top()) * scale + (height - video_h as f32) / 2.).round() as i32;
            let rect = RECT {
                left: x,
                top: y,
                right: x + video_w,
                bottom: y + video_h,
            };
            if screen.rect.get() == Some(rect) {
                return;
            }
            let dest = RECT {
                right: video_w,
                bottom: video_h,
                ..Default::default()
            };
            if SetWindowPos(
                screen.hwnd,
                None,
                x,
                y,
                video_w,
                video_h,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            )
            .is_ok()
                && self
                    .engine
                    .UpdateVideoStream(None, Some(&dest), None)
                    .is_ok()
            {
                screen.rect.set(Some(rect));
            }
        }
    }

    pub fn snapshot(&self) -> Result<Option<Snapshot>, &'static str> {
        unsafe {
            if self.engine.GetError().is_ok() {
                return Err(UNPLAYABLE);
            }
            if self.engine.IsSeeking().as_bool()
                || self.engine.GetReadyState() < MF_MEDIA_ENGINE_READY_HAVE_CURRENT_DATA.0 as u16
            {
                return Ok(None);
            }
            if self.screen.is_some() && !self.engine.HasVideo().as_bool() {
                return Err(UNPLAYABLE);
            }
            Ok(Some(Snapshot {
                duration: self.engine.GetDuration(),
                elapsed: self.engine.GetCurrentTime(),
                playing: !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool(),
                muted: self.engine.GetMuted().as_bool(),
            }))
        }
    }

    pub fn play(&self, play: bool) {
        unsafe {
            let _ = if play {
                self.engine.Play()
            } else {
                self.engine.Pause()
            };
        }
    }

    pub fn mute(&self, mute: bool) {
        unsafe {
            let _ = self.engine.SetMuted(mute);
        }
    }

    pub fn seek(&self, seconds: f64) {
        unsafe {
            let _ = self.engine.SetCurrentTime(seconds);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}
