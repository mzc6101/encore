//! Small helpers shared across the engine.

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;
use objc2_foundation::NSString;
use sha2::{Digest, Sha256};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Locks, ignoring poisoning: a panicked worker must not take the rest of the engine down with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Runs `f` on a new named thread. Failing to spawn just skips the work, like a dropped request.
pub fn spawn<F: FnOnce() + Send + 'static>(name: &str, f: F) {
    let _ = std::thread::Builder::new().name(format!("encore.{name}")).spawn(f);
}

/// True when the environment variable is set at all (even empty), like `environment[name] != nil` in Swift.
pub fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

/// Whether an app with exactly this bundle identifier is running.
pub fn is_running(bundle_id: &str) -> bool {
    autoreleasepool(|_| {
        let id = NSString::from_str(bundle_id);
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).count() > 0
    })
}

/// Pixel width of an encoded image, or 0 when it can't be read as one.
pub fn image_width(data: &[u8]) -> usize {
    imagesize::blob_size(data).map(|s| s.width).unwrap_or(0)
}

pub fn is_image(data: &[u8]) -> bool {
    image_width(data) > 0
}

/// Takes the first `n` characters (not bytes) of `s`.
pub fn prefix_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}
