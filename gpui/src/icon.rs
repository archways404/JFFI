//! The native shell gets a transparent default icon from the bundle or PE
//! resource. Running windows follow the resolved application appearance.
use gpui::{Image, ImageFormat, Window};
use std::sync::{Arc, LazyLock};

pub(crate) fn mark(light: bool) -> Arc<Image> {
    static LIGHT: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/icon-small.png").to_vec(),
        ))
    });
    static DARK: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/icon-small-dark.png").to_vec(),
        ))
    });
    Arc::clone(if light { &LIGHT } else { &DARK })
}

#[cfg(target_os = "macos")]
pub(crate) fn apply(_: &Window, light: bool) {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    use std::cell::Cell;

    // The Dock icon belongs to the application, not to an individual window.
    thread_local! { static CURRENT: Cell<Option<bool>> = const { Cell::new(None) }; }
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    if CURRENT.get() == Some(light) {
        return;
    }
    let bytes: &[u8] = if light {
        include_bytes!("../assets/icon.png")
    } else {
        include_bytes!("../assets/icon-dark.png")
    };
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes)) {
        // SAFETY: AppKit requires a non-nil image and the main thread.
        unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image)) };
        CURRENT.set(Some(light));
    }
}

#[cfg(windows)]
pub(crate) fn apply(window: &Window, light: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON,
            SM_CXSMICON, SendMessageW, WM_SETICON,
        },
    };
    use windows::core::PCWSTR;
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return;
    };
    // SAFETY: the live HWND belongs to this UI thread. The two integer
    // resources in icon.rc are loaded from this module. Windows owns and
    // shares LR_SHARED icons for the lifetime of the process.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let resource = PCWSTR(if light { 1usize } else { 2usize } as *const u16);
        for (role, dimension) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let size = GetSystemMetrics(dimension);
            if let Ok(icon) = LoadImageW(
                Some(module.into()),
                resource,
                IMAGE_ICON,
                size,
                size,
                LR_SHARED,
            ) {
                SendMessageW(
                    HWND(raw.hwnd.get() as _),
                    WM_SETICON,
                    Some(WPARAM(role as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_appearances_use_transparent_marks_with_a_visible_center() {
        for asset in [
            include_bytes!("../assets/icon-small.png").as_slice(),
            include_bytes!("../assets/icon-small-dark.png").as_slice(),
            include_bytes!("../assets/icon.png").as_slice(),
            include_bytes!("../assets/icon-dark.png").as_slice(),
        ] {
            let image = image::load_from_memory(asset).unwrap().to_rgba8();
            let n = image.width();
            assert_eq!(n, image.height());
            assert!(matches!(n, 192 | 1024));
            for x in [n / 20, n / 2, n - n / 20] {
                for y in [n / 20, n - n / 20] {
                    assert!(image.get_pixel(x, y)[3] < 3);
                }
            }
            assert!(image.get_pixel(n / 2, n / 2)[3] > 250);
        }
    }
}
