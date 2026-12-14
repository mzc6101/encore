//! Shared data types. Field names in the JSON sent to Swift match `Sources/Models.swift`.

use serde::Serialize;
use std::sync::Arc;

/// Encoded image bytes (JPEG, PNG, ...), shared so a snapshot copy doesn't copy the cover.
pub type Artwork = Arc<Vec<u8>>;

#[derive(Clone, Debug, Default)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub artwork: Option<Artwork>,
    /// Bundle identifier of the app playing it.
    pub source: Option<String>,
}

impl TrackInfo {
    pub fn id(&self) -> String {
        format!("{}|{}|{}", self.artist, self.title, self.album)
    }
}

impl PartialEq for TrackInfo {
    fn eq(&self, other: &Self) -> bool {
        let artwork_eq = match (&self.artwork, &other.artwork) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            _ => false,
        };
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.duration == other.duration
            && self.source == other.source
            && artwork_eq
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Play,
    Pause,
    TogglePlayPause,
    Next,
    Previous,
    Seek(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub track: Option<TrackInfo>,
    pub playing: bool,
    pub elapsed: f64,
    /// When `elapsed` was measured, in seconds since 1970.
    pub timestamp: f64,
}

impl Snapshot {
    pub fn empty() -> Self {
        Snapshot { track: None, playing: false, elapsed: 0.0, timestamp: 0.0 }
    }

    /// Elapsed time extrapolated to `now` while playing, clamped to the track's duration.
    pub fn position(&self, now: f64) -> f64 {
        let mut t = self.elapsed;
        if self.playing {
            t += now - self.timestamp;
        }
        let duration = self.track.as_ref().map_or(0.0, |t| t.duration);
        if duration > 0.0 {
            t.max(0.0).min(duration)
        } else {
            t.max(0.0)
        }
    }

    pub fn track_id(&self) -> Option<String> {
        self.track.as_ref().map(TrackInfo::id)
    }
}

/// One sung piece of a line. `text` carries its own trailing space when a word ends there.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LyricWord {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LyricLine {
    pub id: usize,
    pub time: f64,
    pub text: String,
    /// Syllable timing (Apple Music, or enhanced LRC word tags); empty for line-synced lyrics.
    pub words: Vec<LyricWord>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LyricsResult {
    None,
    Loading,
    Plain { text: String },
    Synced { lines: Vec<LyricLine> },
}

/// What Swift sees of a snapshot; artwork travels separately as raw bytes.
#[derive(Serialize)]
pub struct SnapshotEvent<'a> {
    pub track: Option<TrackEvent<'a>>,
    pub playing: bool,
    pub elapsed: f64,
    pub timestamp: f64,
}

#[derive(Serialize)]
pub struct TrackEvent<'a> {
    pub id: String,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration: f64,
    pub source: Option<&'a str>,
}

impl<'a> From<&'a Snapshot> for SnapshotEvent<'a> {
    fn from(s: &'a Snapshot) -> Self {
        SnapshotEvent {
            track: s.track.as_ref().map(|t| TrackEvent {
                id: t.id(),
                title: &t.title,
                artist: &t.artist,
                album: &t.album,
                duration: t.duration,
                source: t.source.as_deref(),
            }),
            playing: s.playing,
            elapsed: s.elapsed,
            timestamp: s.timestamp,
        }
    }
}
