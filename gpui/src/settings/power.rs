#[cfg(target_os = "macos")]
pub(super) fn platform_power_source() -> Option<bool> {
    use std::ffi::c_void;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSGetProvidingPowerSourceType(info: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(value: *const c_void);
        fn CFStringGetCString(
            value: *const c_void,
            buffer: *mut u8,
            capacity: isize,
            encoding: u32,
        ) -> u8;
    }

    // The returned power-source string is borrowed from the power-source snapshot.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return None;
        }
        let source = IOPSGetProvidingPowerSourceType(info);
        let mut bytes = [0; 32];
        const UTF8: u32 = 0x0800_0100;
        let copied = !source.is_null()
            && CFStringGetCString(source, bytes.as_mut_ptr(), bytes.len() as isize, UTF8) != 0;
        CFRelease(info);

        match copied.then(|| bytes.split(|byte| *byte == 0).next().unwrap_or_default()) {
            Some(b"Battery Power") => Some(true),
            Some(b"AC Power") => Some(false),
            _ => None,
        }
    }
}

#[cfg(windows)]
pub(super) fn platform_power_source() -> Option<bool> {
    #[repr(C)]
    #[derive(Default)]
    struct PowerStatus {
        ac_line: u8,
        battery_flag: u8,
        battery_percent: u8,
        system_flag: u8,
        remaining: u32,
        full_lifetime: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }

    let mut status = PowerStatus::default();
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    match (status.ac_line, status.battery_flag) {
        (1, _) | (_, 128) => Some(false),
        (0, 0..=127) => Some(true),
        _ => None,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn platform_power_source() -> Option<bool> {
    None
}
