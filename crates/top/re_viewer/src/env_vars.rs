/// The directory of CEF (Chromium), which the native web view uses to show pages.
///
/// If unset or empty, the `cef` folder of the cache directory is used.
///
/// `RERUN_CEF_PATH=/path/to/cef`
pub const RERUN_CEF_PATH: &str = "RERUN_CEF_PATH";

/// Enable allocation tracking (very slow - use it to find memory leaks!).
///
/// `RERUN_TRACK_ALLOCATIONS=1`
pub const RERUN_TRACK_ALLOCATIONS: &str = "RERUN_TRACK_ALLOCATIONS";
