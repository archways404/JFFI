//! Release this window's UI Automation providers while its HWND is still valid.
//! GPUI 0.3 registers providers through AccessKit but omits the matching
//! WM_DESTROY notification. Late bounds queries can then abort the process.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Accessibility::UiaReturnRawElementProvider,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::WM_DESTROY,
    },
};

pub(crate) fn install(window: &gpui::Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    if let RawWindowHandle::Win32(raw) = handle.as_raw() {
        // GPUI constructs the window on its owning thread. No Rust state is
        // borrowed by the callback, which may outlive the Explorer entity.
        if !attach(HWND(raw.hwnd.get() as _)) {
            eprintln!("Could not register accessibility cleanup for the window.");
        }
    }
}

fn attach(hwnd: HWND) -> bool {
    unsafe { SetWindowSubclass(hwnd, Some(on_message), 1, 0).as_bool() }
}

unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_DESTROY {
        // The null-provider form drops UIA's raised-event map for just this
        // HWND. Other windows can still have active screen reader clients.
        // https://learn.microsoft.com/windows/win32/api/uiautomationcoreapi/nf-uiautomationcoreapi-uiareturnrawelementprovider
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(on_message), id);
            let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::{
        Shell::GetWindowSubclass,
        WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
    };
    use windows::core::w;

    #[test]
    fn closing_a_window_keeps_other_windows_registered() {
        // Message-only windows deliver real destruction notifications without
        // creating a visible window, taking focus or reading an app profile.
        let create = || unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap()
        };
        let first = create();
        let second = create();
        assert!(attach(first) && attach(second));
        unsafe {
            DestroyWindow(first).unwrap();
            assert!(GetWindowSubclass(second, Some(on_message), 1, None).as_bool());
            DestroyWindow(second).unwrap();
        }
    }
}
