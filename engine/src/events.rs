//! Events to Swift. Each carries a kind, a JSON object and optional raw bytes; both buffers are owned by Rust
//! and valid only during the callback (Swift copies them before hopping to the main queue).

use serde::Serialize;
use std::sync::Arc;

pub const SNAPSHOT: i32 = 1;
pub const ARTWORK: i32 = 2;
pub const FORMAT: i32 = 3;
pub const LYRICS: i32 = 4;
pub const ACTIVE_LINE: i32 = 5;
pub const MOTION: i32 = 6;
pub const LEVELS: i32 = 7;
pub const LOCK: i32 = 8;

#[derive(Clone)]
pub struct Sink(Arc<dyn Fn(i32, &str, &[u8]) + Send + Sync>);

impl Sink {
    pub fn new(f: impl Fn(i32, &str, &[u8]) + Send + Sync + 'static) -> Self {
        Sink(Arc::new(f))
    }

    pub fn emit(&self, kind: i32, json: &impl Serialize, bytes: &[u8]) {
        if let Ok(text) = serde_json::to_string(json) {
            (self.0)(kind, &text, bytes);
        }
    }
}
