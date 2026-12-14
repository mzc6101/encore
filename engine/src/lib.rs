//! Encore's engine, called from the Swift app through the C functions below (declared in `include/encore.h`).
//!
//! It runs the now-playing sources and picks which one is shown, fetches lyrics and artwork, measures audio
//! levels and watches for the screen lock. State changes are pushed to Swift as events through one callback.
//! No panic crosses the C boundary: every entry point catches it and returns a neutral value.

mod adapter;
mod apple_music;
mod applescript;
mod artwork;
mod audio_format;
mod backend;
mod browser;
mod demo;
mod events;
mod favorite;
mod http;
mod levels;
mod lock;
mod lrc;
mod lrclib;
mod models;
mod source_filter;
mod store;
mod track_match;
mod ttml;
mod util;
mod ytm_tab;
#[cfg(test)]
mod live_tests;

use events::Sink;
use models::Command;
use std::ffi::{c_char, c_void, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use store::{Config, Msg, Settings, Shared};

/// `kind`, a NUL-terminated JSON object, and optional bytes (NULL, 0 when none). Both buffers belong to the
/// engine and are valid only during the call. Called on engine threads.
pub type Callback =
    extern "C" fn(context: *mut c_void, kind: i32, json: *const c_char, bytes: *const u8, len: usize);

struct Engine {
    tx: Mutex<Sender<Msg>>,
    shared: Arc<Shared>,
    sink: Sink,
}

static ENGINE: OnceLock<Engine> = OnceLock::new();

fn guarded<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

unsafe fn text(ptr: *const c_char) -> Option<String> {
    (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
}

fn post(msg: Msg) {
    if let Some(engine) = ENGINE.get() {
        let _ = util::lock(&engine.tx).send(msg);
    }
}

/// Starts the engine once; later calls are ignored. `config_json`: adapterScript, adapterFramework,
/// cacheDirectory, storefront, appleMusicToken, useAnimatedArtwork. Call from the main thread.
#[no_mangle]
pub unsafe extern "C" fn encore_start(config_json: *const c_char, callback: Option<Callback>, context: *mut c_void) {
    guarded((), || {
        let Some(callback) = callback else { return };
        let config: Config = text(config_json).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let context = context as usize;
        let sink = Sink::new(move |kind, json, bytes| {
            let Ok(json) = CString::new(json) else { return };
            let (ptr, len) = if bytes.is_empty() { (std::ptr::null(), 0) } else { (bytes.as_ptr(), bytes.len()) };
            callback(context as *mut c_void, kind, json.as_ptr(), ptr, len);
        });
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let engine = Engine { tx: Mutex::new(tx.clone()), shared: shared.clone(), sink: sink.clone() };
        if ENGINE.set(engine).is_err() {
            return;
        }
        let store_sink = sink.clone();
        util::spawn("store", move || {
            let _ = catch_unwind(AssertUnwindSafe(|| store::run(config, store_sink, shared, tx, rx)));
        });
        lock::start(sink);
    })
}

/// Applies changed settings: storefront, appleMusicToken, useAnimatedArtwork (any subset).
#[no_mangle]
pub unsafe extern "C" fn encore_configure(settings_json: *const c_char) {
    guarded((), || {
        if let Some(settings) = text(settings_json).and_then(|j| serde_json::from_str::<Settings>(&j).ok()) {
            post(Msg::Configure(settings));
        }
    })
}

/// 0 play, 1 pause, 2 toggle play/pause, 3 next, 4 previous, 5 seek to `seconds`.
#[no_mangle]
pub extern "C" fn encore_send(command: i32, seconds: f64) {
    guarded((), || {
        let command = match command {
            0 => Command::Play,
            1 => Command::Pause,
            2 => Command::TogglePlayPause,
            3 => Command::Next,
            4 => Command::Previous,
            5 => Command::Seek(seconds),
            _ => return,
        };
        post(Msg::Command(command));
    })
}

/// Playback position of the shown track right now, in seconds.
#[no_mangle]
pub extern "C" fn encore_position() -> f64 {
    guarded(0.0, || ENGINE.get().map_or(0.0, |e| e.shared.snapshot().position(util::now())))
}

/// Reads (or flips, then reads) the favourite state of the shown track, if it is still `track_id`.
/// 1 favourite, 0 not, -1 unknown or unreachable. Blocks on AppleScript: call off the main thread.
#[no_mangle]
pub unsafe extern "C" fn encore_favorite(track_id: *const c_char, toggle: bool) -> i32 {
    guarded(-1, || {
        let (Some(engine), Some(id)) = (ENGINE.get(), text(track_id)) else { return -1 };
        let Some(track) = engine.shared.snapshot().track.filter(|t| t.id() == id) else { return -1 };
        match favorite::run(&track, toggle) {
            Some(true) => 1,
            Some(false) => 0,
            None => -1,
        }
    })
}

/// Starts the live level meter; bands arrive as LEVELS events. False if capture couldn't start.
#[no_mangle]
pub extern "C" fn encore_levels_start() -> bool {
    guarded(false, || ENGINE.get().is_some_and(|e| levels::start(e.sink.clone())))
}

#[no_mangle]
pub extern "C" fn encore_levels_stop() {
    guarded((), levels::stop)
}

/// Ends child processes and audio capture. Call when the app quits.
#[no_mangle]
pub extern "C" fn encore_shutdown() {
    guarded((), || {
        adapter::shutdown();
        levels::stop();
    })
}

/// ENCORE_DEMO is set: made-up track and lyrics, no real sources.
#[no_mangle]
pub extern "C" fn encore_demo_enabled() -> bool {
    guarded(false, demo::enabled)
}
