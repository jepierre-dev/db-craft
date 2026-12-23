//! Keeps Windows from slowing down a measurement. Included with `#[path]`.

/// Call it first in everything that measures. About 3 s after starting, Windows moves a process
/// without a window to its power saving mode, where the same work takes up to four times longer.
/// The app is not affected while people use it, because it has a window.
#[cfg(windows)]
pub fn ask_for_full_speed() {
    #[repr(C)]
    struct PowerThrottling {
        version: u32,
        control: u32,
        state: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessInformation(
            process: isize,
            class: i32,
            information: *const PowerThrottling,
            size: u32,
        ) -> i32;
    }

    const PROCESS_POWER_THROTTLING: i32 = 4;
    const EXECUTION_SPEED: u32 = 1;
    // This decides about the speed, and the decision is not to lower it.
    let never = PowerThrottling {
        version: 1,
        control: EXECUTION_SPEED,
        state: 0,
    };
    let size = std::mem::size_of::<PowerThrottling>() as u32;
    // SAFETY: the structure has the layout that Windows expects, and it outlives the call.
    let done = unsafe {
        SetProcessInformation(GetCurrentProcess(), PROCESS_POWER_THROTTLING, &never, size)
    };
    if done == 0 {
        println!("Windows can slow this process down: do not trust what comes after 3 s");
    }
}

#[cfg(not(windows))]
pub fn ask_for_full_speed() {}
