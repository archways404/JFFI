use super::wake;
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
            FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification,
            FindFirstChangeNotificationW, FindNextChangeNotification,
        },
        System::Threading::WaitForSingleObject,
    },
    core::HSTRING,
};

pub(super) struct Notification {
    raw: usize,
    wake: Option<wake::Wake>,
    pub(super) generation: u64,
}
impl Drop for Notification {
    fn drop(&mut self) {
        drop(self.wake.take());
        unsafe {
            let _ = FindCloseChangeNotification(self.handle());
        }
    }
}

impl Notification {
    pub(super) fn open(path: &std::path::Path) -> Option<Self> {
        let flags = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE;
        let handle =
            unsafe { FindFirstChangeNotificationW(&HSTRING::from(path.as_os_str()), false, flags) }
                .ok()?;
        Some(Self {
            raw: handle.0 as usize,
            wake: wake::Wake::new(),
            generation: 0,
        })
    }

    pub(super) fn listen(&self) -> Option<event_listener::EventListener> {
        Some(self.wake.as_ref()?.listen(self.handle()))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.raw as *mut _)
    }

    pub(super) fn pending(&self) -> Option<bool> {
        match unsafe { WaitForSingleObject(self.handle(), 0) } {
            WAIT_TIMEOUT => Some(false),
            WAIT_OBJECT_0 => Some(true),
            _ => None,
        }
    }

    pub(super) fn changed(&mut self) -> Option<bool> {
        // A save can send separate create, size and last-write signals.
        // Drain the pending burst before taking one new directory snapshot,
        // with a hard bound for continuously busy folders.
        let mut changed = false;
        for _ in 0..8 {
            if !self.pending()? {
                break;
            }
            changed = true;
            self.generation = self.generation.wrapping_add(1);
            unsafe { FindNextChangeNotification(self.handle()).ok()? };
        }
        Some(changed)
    }
}
