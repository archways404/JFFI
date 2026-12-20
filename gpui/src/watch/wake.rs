//! Borrow the existing change notification for one asynchronous wait. Only
//! the listing task consumes changes or re-arms the directory notification.
use event_listener::{Event, EventListener};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::{
    Foundation::HANDLE,
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CloseThreadpoolWait, CreateThreadpoolWait,
        CreateWaitableTimerExW, PTP_CALLBACK_INSTANCE, PTP_WAIT, SYNCHRONIZATION_SYNCHRONIZE,
        SetThreadpoolWait, SetWaitableTimer, TIMER_MODIFY_STATE, WaitForThreadpoolWaitCallbacks,
    },
};

// Wait only for this batch. A process-wide change to timer resolution would
// also affect idle windows. The normal thread pool timer can round a short
// delay up by an entire scheduler tick.
pub(super) async fn short_wait(delay: Duration) -> Option<()> {
    let ticks = i64::try_from(delay.as_nanos().div_ceil(100)).ok()?;
    // SAFETY: CreateWaitableTimerExW returns a new unnamed handle. Its
    // single relative deadline is in negative 100 ns units.
    let timer = unsafe {
        let raw = CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            (SYNCHRONIZATION_SYNCHRONIZE | TIMER_MODIFY_STATE).0,
        )
        .ok()?;
        let timer = OwnedHandle::from_raw_handle(raw.0);
        SetWaitableTimer(raw, &-ticks, 0, None, None, false).ok()?;
        timer
    };
    // Drop order matters on cancellation. Disarm the wait and drain its
    // callbacks before the timer handle is closed.
    let wake = Wake::new()?;
    wake.listen(HANDLE(timer.as_raw_handle())).await;
    Some(())
}

pub(super) struct Wake {
    wait: PTP_WAIT,
    event: Arc<Event>,
}

unsafe extern "system" fn signal(
    _: PTP_CALLBACK_INSTANCE,
    context: *mut c_void,
    _: PTP_WAIT,
    _: u32,
) {
    // SAFETY: Wake owns this stable allocation until all callbacks finish.
    // Never lock the watch or touch GPUI state from the Windows thread pool.
    let event = unsafe { &*context.cast::<Event>() };
    event.notify(usize::MAX);
}

impl Wake {
    pub(super) fn new() -> Option<Self> {
        let event = Arc::new(Event::new());
        let context = Arc::as_ptr(&event).cast_mut().cast();
        let wait = unsafe { CreateThreadpoolWait(Some(signal), Some(context), None) }.ok()?;
        Some(Self { wait, event })
    }

    fn disarm(&self) {
        // SAFETY: The wait and callback context live until Drop closes the
        // wait. The callback never takes the watch lock held by the caller.
        unsafe {
            SetThreadpoolWait(self.wait, None, None);
            WaitForThreadpoolWaitCallbacks(self.wait, true);
        }
    }

    pub(super) fn listen(&self, handle: HANDLE) -> EventListener {
        // Dropping a listener doesn't cancel a queued Windows callback.
        // Drain it before subscribing again or a late wake can reach a
        // different snapshot. The handle stays signalled until changed().
        self.disarm();
        // Register before arming. A change during a directory read may have
        // already signalled the handle, in which case Windows wakes us now.
        let listener = self.event.listen();
        // SAFETY: The owner holds the watch lock here and drops this wait
        // before closing the notification. Each registration fires once.
        unsafe { SetThreadpoolWait(self.wait, Some(handle), None) };
        listener
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        self.disarm();
        unsafe { CloseThreadpoolWait(self.wait) };
        // A rename can close the notification while the view waits for a
        // change. Let it see the interruption and arrange a new listing.
        self.event.notify(usize::MAX);
    }
}

#[test]
fn short_timers_can_be_cancelled_before_the_callback_runs() {
    use std::{
        pin::pin,
        task::{Context, Waker},
    };
    // Older versions of Windows use the scheduler fallback.
    if gpui::block_on(short_wait(Duration::from_millis(1))).is_none() {
        return;
    }
    let cx = &mut Context::from_waker(Waker::noop());
    for _ in 0..32 {
        let mut pending = pin!(short_wait(Duration::from_secs(60)));
        assert!(pending.as_mut().poll(cx).is_pending());
    }
    assert_eq!(
        gpui::block_on(short_wait(Duration::from_millis(1))),
        Some(())
    );
}
