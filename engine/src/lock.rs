//! Reports screen lock/unlock via distributed notifications, plus a 1 Hz poll of the session dictionary
//! in case a notification is missed.

use crate::events::{self, Sink};
use crate::util;
use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDictionary, NSDistributedNotificationCenter, NSNotification, NSNumber, NSOperationQueue, NSString};
use serde::Serialize;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Duration;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *mut c_void;
}

static LOCKED: Mutex<bool> = Mutex::new(false);

/// Call once, from the main thread.
pub fn start(sink: Sink) {
    autoreleasepool(|_| {
        let center = NSDistributedNotificationCenter::defaultCenter();
        let main = NSOperationQueue::mainQueue();
        for (name, locked) in [("com.apple.screenIsLocked", true), ("com.apple.screenIsUnlocked", false)] {
            let sink = sink.clone();
            let block = RcBlock::new(move |_: NonNull<NSNotification>| update(&sink, locked));
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(&NSString::from_str(name)), None, Some(&main), &block)
            };
            std::mem::forget(observer); // observes for the life of the app
        }
    });
    update(&sink, session_is_locked());
    util::spawn("lock-poll", move || loop {
        std::thread::sleep(Duration::from_secs(1));
        update(&sink, session_is_locked());
    });
}

fn update(sink: &Sink, locked: bool) {
    // Held while emitting, so events reach Swift in the order the state changed.
    let mut current = util::lock(&LOCKED);
    if *current == locked {
        return;
    }
    *current = locked;
    #[derive(Serialize)]
    struct L {
        locked: bool,
    }
    sink.emit(events::LOCK, &L { locked }, &[]);
}

fn session_is_locked() -> bool {
    autoreleasepool(|_| unsafe {
        let raw = CGSessionCopyCurrentDictionary();
        // CFDictionary from a Copy function: we own it, and it's toll-free bridged with NSDictionary.
        let Some(dict) = Retained::<NSDictionary<NSString, AnyObject>>::from_raw(raw.cast()) else { return false };
        let Some(value) = dict.objectForKey(&NSString::from_str("CGSSessionScreenIsLocked")) else { return false };
        value.downcast::<NSNumber>().map(|n| n.boolValue()).unwrap_or(false)
    })
}
