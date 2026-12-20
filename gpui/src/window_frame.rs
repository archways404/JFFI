//! Frame and usable monitor area in the same native coordinates, with a
//! top-left origin. GPUI's public resize API can change size but not origin.
use gpui::Window;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub(crate) struct Frame {
    pub bounds: Rect,
    pub work: Rect,
    pub scale: f64,
    pub apply: Box<dyn FnOnce(Rect)>,
}

#[cfg(target_os = "macos")]
pub(crate) fn host(window: &Window) -> Option<&objc2_app_kit::NSView> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        return None;
    };
    // SAFETY: GPUI supplies its live AppKit content view. The reference
    // can't outlive the window, and this only runs on the main thread.
    Some(unsafe { raw.ns_view.cast::<objc2_app_kit::NSView>().as_ref() })
}

#[cfg(target_os = "macos")]
pub(crate) fn read(window: &Window) -> Option<Frame> {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let native = host(window)?.window()?;
    let rect = |r: NSRect| Rect {
        x: r.origin.x,
        y: -r.origin.y - r.size.height,
        width: r.size.width,
        height: r.size.height,
    };
    Some(Frame {
        bounds: rect(native.frame()),
        work: rect(native.screen()?.visibleFrame()),
        // AppKit frame coordinates are points even on a Retina display.
        scale: 1.,
        apply: Box::new(move |r| {
            native.setFrame_display(
                NSRect::new(
                    NSPoint::new(r.x, -r.y - r.height),
                    NSSize::new(r.width, r.height),
                ),
                true,
            )
        }),
    })
}

#[cfg(windows)]
pub(crate) fn read(window: &Window) -> Option<Frame> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{GetWindowRect, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos},
    };
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let handle = HWND(raw.hwnd.get() as _);
    let mut bounds = RECT::default();
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The GPUI window is live. Both output buffers are initialized
    // Win32 structs and the monitor comes from this window's handle.
    unsafe {
        GetWindowRect(handle, &mut bounds).ok()?;
        let monitor = MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
    }
    let rect = |r: RECT| Rect {
        x: r.left as f64,
        y: r.top as f64,
        width: (r.right - r.left) as f64,
        height: (r.bottom - r.top) as f64,
    };
    Some(Frame {
        bounds: rect(bounds),
        work: rect(info.rcWork),
        scale: window.scale_factor() as f64,
        apply: Box::new(move |r| {
            // SAFETY: Called on the window thread by a task owned by this
            // window. SetWindowPos leaves focus and Z ordering unchanged.
            let _ = unsafe {
                SetWindowPos(
                    handle,
                    None,
                    r.x as i32,
                    r.y as i32,
                    r.width as i32,
                    r.height as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
        }),
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn read(_: &Window) -> Option<Frame> {
    None
}
