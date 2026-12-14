//! Streams now-playing data from ungive/mediaremote-adapter, run through the system perl
//! (an Apple-signed binary that is allowed to load MediaRemote).

use crate::backend::{Backend, Reporter};
use crate::models::{Command, Snapshot, TrackInfo};
use crate::util;
use base64::Engine as _;
use serde_json::{Map, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const PERL: &str = "/usr/bin/perl";

/// Every adapter's run state, so `shutdown` can end the streams when the app quits.
static ALL: Mutex<Vec<Arc<(Mutex<RunState>, Condvar)>>> = Mutex::new(Vec::new());

/// Kills the running `stream` children: they would otherwise outlive the app until their next write.
pub fn shutdown() {
    for state in util::lock(&ALL).iter() {
        stop_state(state);
    }
}

fn stop_state(state: &(Mutex<RunState>, Condvar)) {
    let (lock, cv) = state;
    let mut s = util::lock(lock);
    s.wants_running = false;
    if let Some(child) = s.child.as_mut() {
        let _ = child.kill();
    }
    cv.notify_all();
}

pub struct AdapterBackend {
    script: PathBuf,
    framework: PathBuf,
    reporter: Reporter,
    state: Arc<(Mutex<RunState>, Condvar)>,
}

#[derive(Default)]
struct RunState {
    wants_running: bool,
    runner_active: bool,
    child: Option<Child>,
}

impl AdapterBackend {
    pub fn new(script: PathBuf, framework: PathBuf, reporter: Reporter) -> Self {
        let state: Arc<(Mutex<RunState>, Condvar)> = Arc::default();
        util::lock(&ALL).push(state.clone());
        AdapterBackend { script, framework, reporter, state }
    }

    /// Checks the files exist and that `get` runs and exits cleanly within 5 s. Blocks.
    pub fn is_usable(script: &Path, framework: &Path) -> bool {
        if !script.exists() || !framework.exists() {
            return false;
        }
        let Ok(mut child) = Process::new(PERL)
            .arg(script)
            .arg(framework)
            .args(["get", "--no-artwork"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    fn command(&self, args: &[&str]) -> Process {
        let mut p = Process::new(PERL);
        p.arg(&self.script).arg(&self.framework).args(args).stdin(Stdio::null()).stderr(Stdio::null());
        p
    }
}

impl Backend for AdapterBackend {
    fn start(&self) {
        let (lock, cv) = &*self.state;
        let mut s = util::lock(lock);
        s.wants_running = true;
        cv.notify_all();
        if s.runner_active {
            return;
        }
        s.runner_active = true;
        drop(s);
        let state = self.state.clone();
        let reporter = self.reporter.clone();
        let stream = self.command(&["stream", "--micros"]);
        util::spawn("mediaremote-adapter", move || run(stream, state, reporter));
    }

    fn stop(&self) {
        stop_state(&self.state);
    }

    fn send(&self, command: Command) {
        let micros;
        let args: [&str; 2] = match command {
            Command::Play => ["send", "0"],
            Command::Pause => ["send", "1"],
            Command::TogglePlayPause => ["send", "2"],
            Command::Next => ["send", "4"],
            Command::Previous => ["send", "5"],
            Command::Seek(t) => {
                micros = ((t.max(0.0) * 1_000_000.0) as i64).to_string();
                ["seek", micros.as_str()]
            }
        };
        let mut p = self.command(&args);
        p.stdout(Stdio::null());
        if let Ok(mut child) = p.spawn() {
            util::spawn("adapter-send", move || {
                let _ = child.wait();
            });
        }
    }
}

/// Keeps `stream` running while wanted, restarting with exponential backoff (1 s up to 30 s).
fn run(mut stream: Process, state: Arc<(Mutex<RunState>, Condvar)>, reporter: Reporter) {
    let (lock, cv) = &*state;
    let mut backoff = 1u64;
    loop {
        {
            let mut s = util::lock(lock);
            if !s.wants_running {
                s.runner_active = false;
                return;
            }
        }
        stream.stdout(Stdio::piped());
        match stream.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                {
                    let mut s = util::lock(lock);
                    if !s.wants_running {
                        let _ = child.kill(); // stopped while it was starting
                    }
                    s.child = Some(child);
                }
                if let Some(stdout) = stdout {
                    let mut parser = StreamParser::default();
                    let mut reader = BufReader::new(stdout);
                    let mut line = Vec::new();
                    while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                        if let Some(snapshot) = parser.ingest(&line) {
                            backoff = 1;
                            reporter.report(snapshot);
                        }
                        line.clear();
                    }
                }
                if let Some(mut child) = util::lock(lock).child.take() {
                    let _ = child.wait();
                }
                if !util::lock(lock).wants_running {
                    continue; // stopped on purpose: exit without reporting
                }
                reporter.report(Snapshot::empty());
            }
            Err(_) => {}
        }
        let delay = Duration::from_secs(backoff);
        backoff = (backoff * 2).min(30);
        let s = util::lock(lock);
        let _ = cv.wait_timeout_while(s, delay, |s| s.wants_running);
    }
}

/// Folds the adapter's newline-delimited JSON (full payloads and diffs) into snapshots.
#[derive(Default)]
pub struct StreamParser {
    state: Map<String, Value>,
    artwork: Option<Arc<Vec<u8>>>,
}

impl StreamParser {
    pub fn ingest(&mut self, line: &[u8]) -> Option<Snapshot> {
        let json: Value = serde_json::from_slice(line).ok()?;
        if json["type"].as_str() != Some("data") {
            return None;
        }
        let payload = json["payload"].as_object()?;
        if !json["diff"].as_bool().unwrap_or(false) {
            self.state.clear();
            self.artwork = None;
        }
        for (key, value) in payload {
            if value.is_null() {
                self.state.remove(key);
                if key == "artworkData" {
                    self.artwork = None;
                }
            } else {
                if key == "artworkData" {
                    self.artwork = value
                        .as_str()
                        .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
                        .map(Arc::new);
                }
                self.state.insert(key.clone(), value.clone());
            }
        }
        Some(self.snapshot())
    }

    fn snapshot(&self) -> Snapshot {
        let Some(title) = self.state.get("title").and_then(Value::as_str) else { return Snapshot::empty() };
        let text = |key: &str| self.state.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let micros = |key: &str| self.state.get(key).and_then(Value::as_f64);
        Snapshot {
            track: Some(TrackInfo {
                title: title.to_string(),
                artist: text("artist"),
                album: text("album"),
                duration: micros("durationMicros").map_or(0.0, |m| m / 1_000_000.0),
                artwork: self.artwork.clone(),
                source: self.state.get("bundleIdentifier").and_then(Value::as_str).map(String::from),
            }),
            playing: self.state.get("playing").and_then(Value::as_bool).unwrap_or(false),
            elapsed: micros("elapsedTimeMicros").map_or(0.0, |m| m / 1_000_000.0),
            timestamp: micros("timestampEpochMicros").map_or_else(util::now, |m| m / 1_000_000.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_then_diff() {
        let mut p = StreamParser::default();
        let full = br#"{"type":"data","diff":false,"payload":{"title":"Song","artist":"A","album":"B","durationMicros":200000000,"elapsedTimeMicros":5000000,"timestampEpochMicros":1700000000000000,"playing":true,"bundleIdentifier":"com.apple.Music","artworkData":"AQID"}}"#;
        let s = p.ingest(full).unwrap();
        let t = s.track.clone().unwrap();
        assert_eq!((t.title.as_str(), t.duration, t.source.as_deref()), ("Song", 200.0, Some("com.apple.Music")));
        assert_eq!(t.artwork.as_deref().map(Vec::as_slice), Some(&[1u8, 2, 3][..]));
        assert_eq!((s.playing, s.elapsed, s.timestamp), (true, 5.0, 1_700_000_000.0));

        let s = p.ingest(br#"{"type":"data","diff":true,"payload":{"playing":false,"artworkData":null}}"#).unwrap();
        assert!(!s.playing);
        assert!(s.track.unwrap().artwork.is_none());

        let s = p.ingest(br#"{"type":"data","diff":false,"payload":{}}"#).unwrap();
        assert!(s.track.is_none());
        assert!(p.ingest(b"not json\n").is_none());
        assert!(p.ingest(br#"{"type":"other"}"#).is_none());
    }
}
