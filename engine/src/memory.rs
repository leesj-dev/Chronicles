//! Returns memory freed after a scan to the operating system.

/// A scan allocates hundreds of megabytes. macOS keeps much of that for reuse
/// after it is freed, which counts against an idle server.
#[cfg(target_os = "macos")]
pub fn release() {
    use std::ffi::c_void;
    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone means every zone and a goal of zero means as much
    // as possible. Only unused memory is affected.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

#[cfg(not(target_os = "macos"))]
pub fn release() {}
