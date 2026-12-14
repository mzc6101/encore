//! In-process AppleScript through NSAppleScript, so Automation permission prompts name Encore.
//! Callers run these on their own worker threads; every call has its own autorelease pool.
//! NSAppleScript isn't thread-safe (overlapping runs fail at random), so one script runs at a time.

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{msg_send, AllocAnyThread};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleScript, NSString};
use std::sync::Mutex;

static RUNNING: Mutex<()> = Mutex::new(());

fn execute<R>(source: &str, read: impl FnOnce(&NSAppleEventDescriptor) -> R) -> Option<R> {
    let _one_at_a_time = crate::util::lock(&RUNNING);
    autoreleasepool(|_| {
        let src = NSString::from_str(source);
        let script = NSAppleScript::initWithSource(NSAppleScript::alloc(), &src)?;
        // executeAndReturnError: returns nil when the script fails, which the generated binding doesn't allow for.
        let no_error_info: *mut *mut AnyObject = std::ptr::null_mut();
        let result: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![&*script, executeAndReturnError: no_error_info] };
        result.map(|d| read(&d))
    })
}

/// The script's result as text; nil when it failed or has no text form.
pub fn string(source: &str) -> Option<String> {
    execute(source, |d| d.stringValue().map(|s| s.to_string())).flatten()
}

/// The script's result as a boolean; nil when the script failed.
pub fn boolean(source: &str) -> Option<bool> {
    execute(source, |d| d.booleanValue() != 0)
}

/// The raw bytes of the script's result (e.g. artwork data).
pub fn data(source: &str) -> Option<Vec<u8>> {
    execute(source, |d| d.data().to_vec())
}

/// Escapes text for use inside an AppleScript string literal.
pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    // Scripts that address no application, so no Automation prompt.
    #[test]
    fn results_and_failures() {
        assert_eq!(super::string(r#"return "héllo " & 42"#).as_deref(), Some("héllo 42"));
        assert_eq!(super::boolean("return 1 < 2"), Some(true));
        assert_eq!(super::boolean("return 1 > 2"), Some(false));
        assert_eq!(super::string(r#"error "nope""#), None);
        assert_eq!(super::boolean("this is not ( applescript"), None);
        assert_eq!(super::string("return {1, 2}"), None, "a list has no text form");
        assert_eq!(super::string(&format!(r#"return "{}""#, super::escape(r#"say "hi" \ bye"#))).as_deref(),
            Some(r#"say "hi" \ bye"#));
    }

    #[test]
    fn runs_off_the_main_thread_concurrently() {
        let threads: Vec<_> = (0..4)
            .map(|i| std::thread::spawn(move || super::string(&format!("return {i} * 2"))))
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results, ["0", "2", "4", "6"].map(|s| Some(s.to_string())));
    }
}
