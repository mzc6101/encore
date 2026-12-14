//! The engine's state, owned by one thread that handles messages in order (it replaces the Swift
//! `@MainActor` stores). It picks which backend's snapshot is shown, fetches what the current track needs
//! (lyrics, hi-res artwork, audio format, motion artwork) on worker threads, and pushes changes to Swift.
//! Late results are dropped by track id and generation checks, which stand in for task cancellation.

use crate::adapter::AdapterBackend;
use crate::apple_music::AppleMusic;
use crate::artwork::{self, MotionClient};
use crate::backend::{Backend, Reporter};
use crate::browser::BrowserBackend;
use crate::events::{self, Sink};
use crate::lrclib::LrcLib;
use crate::models::{Artwork, Command, LyricsResult, Snapshot, SnapshotEvent, TrackInfo};
use crate::source_filter::{self, SourceFilter};
use crate::{audio_format, demo, lrc, track_match, util, ytm_tab};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Msg {
    Backend { index: usize, snapshot: Snapshot },
    Verdict { track_id: String, allowed: bool },
    HiRes { track_id: String, data: Artwork },
    Format { track_id: String, format: Option<String> },
    Lyrics { generation: u64, result: LyricsResult },
    Motion { generation: u64, url: Option<String> },
    Command(Command),
    Configure(Settings),
}

/// Start-up configuration from Swift.
#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub adapter_script: Option<String>,
    pub adapter_framework: Option<String>,
    pub cache_directory: Option<String>,
    #[serde(flatten)]
    pub settings: Settings,
}

/// User settings the engine needs; any subset can be sent again when one changes.
#[derive(Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub storefront: Option<String>,
    pub apple_music_token: Option<String>,
    pub use_animated_artwork: Option<bool>,
}

/// State readable from any thread (Swift asks for the playback position at frame rate).
#[derive(Default)]
pub struct Shared {
    pub snapshot: Mutex<Option<Snapshot>>,
}

impl Shared {
    pub fn snapshot(&self) -> Snapshot {
        util::lock(&self.snapshot).clone().unwrap_or_else(Snapshot::empty)
    }
}

struct Services {
    lrclib: LrcLib,
    apple: AppleMusic,
    motion: MotionClient,
}

/// A lower-priority backend takes over only after the active one has had no track this long.
const GRACE: Duration = Duration::from_secs(3);
const EVALUATE_EVERY: Duration = Duration::from_secs(1);
/// Lines change every few seconds, so 10 Hz is plenty for the active line.
const LYRICS_TICK: Duration = Duration::from_millis(100);

pub fn run(config: Config, sink: Sink, shared: Arc<Shared>, tx: Sender<Msg>, rx: Receiver<Msg>) {
    let demo = demo::enabled();
    let mut backends: Vec<Box<dyn Backend>> = Vec::new();
    if !demo {
        if let (Some(script), Some(framework)) = (&config.adapter_script, &config.adapter_framework) {
            let (script, framework) = (PathBuf::from(script), PathBuf::from(framework));
            if AdapterBackend::is_usable(&script, &framework) {
                let reporter = Reporter { index: backends.len(), tx: tx.clone() };
                backends.push(Box::new(AdapterBackend::new(script, framework, reporter)));
            }
        }
        let reporter = Reporter { index: backends.len(), tx: tx.clone() };
        backends.push(Box::new(BrowserBackend::new(reporter)));
    }
    let mut store = Store::new(config, sink, shared, tx, backends, demo);
    store.begin();

    let mut next_evaluate = Instant::now() + EVALUATE_EVERY;
    let mut next_tick = Instant::now();
    loop {
        let ticking = matches!(store.lyrics, LyricsResult::Synced { .. });
        let deadline = match (demo, ticking) {
            (true, false) => None,
            (true, true) => Some(next_tick),
            (false, false) => Some(next_evaluate),
            (false, true) => Some(next_evaluate.min(next_tick)),
        };
        let msg = match deadline {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        if let Some(msg) = msg {
            store.handle(msg);
        }
        let now = Instant::now();
        if !demo && now >= next_evaluate {
            store.evaluate();
            next_evaluate = (next_evaluate + EVALUATE_EVERY).max(now);
        }
        if matches!(store.lyrics, LyricsResult::Synced { .. }) && now >= next_tick {
            store.tick();
            next_tick = now + LYRICS_TICK;
        }
    }
}

#[derive(Serialize)]
struct TrackKeyed<'a, T: Serialize> {
    #[serde(rename = "trackID")]
    track_id: Option<&'a str>,
    #[serde(flatten)]
    value: T,
}

pub struct Store {
    tx: Sender<Msg>,
    sink: Sink,
    shared: Arc<Shared>,
    services: Arc<Services>,
    demo: bool,
    /// Off in tests: no network, AppleScript or worker threads.
    workers: bool,

    backends: Vec<Box<dyn Backend>>,
    raw: Vec<Snapshot>,
    latest: Vec<Snapshot>,
    empty_since: Vec<Option<Instant>>,
    active: Option<usize>,
    /// Only the first backend runs normally; fallbacks (AppleScript polling is costly) run only while it has nothing.
    fallbacks_running: bool,
    filter: SourceFilter,

    snapshot: Snapshot,
    /// Hi-res (iTunes, 2000 px) cover for the current track, fetched when the player's own is under 1200 px.
    /// Only the current track's is kept, so memory doesn't grow per song.
    hi_res: Option<(String, Artwork)>,
    hi_res_requested: Option<String>,
    sent_artwork: Option<(Option<String>, usize)>,
    format_track: Option<String>,

    /// Track id the lyrics and motion artwork were last loaded for; None before the first snapshot.
    observed_track: Option<Option<String>>,
    lyrics_generation: u64,
    lyrics_track: Option<String>,
    lyrics: LyricsResult,
    active_line: Option<usize>,

    motion_generation: u64,
    motion_track: Option<String>,
    motion_url: Option<String>,
    motion_last: Option<TrackInfo>,

    storefront: String,
    token: String,
    animated: bool,
}

impl Store {
    fn new(config: Config, sink: Sink, shared: Arc<Shared>, tx: Sender<Msg>, backends: Vec<Box<dyn Backend>>, demo: bool) -> Self {
        let cache_dir = config
            .cache_directory
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("encore-lyrics"));
        let services = Services {
            lrclib: LrcLib::new(cache_dir.clone()),
            apple: AppleMusic::new(cache_dir),
            motion: MotionClient::default(),
        };
        let n = backends.len();
        let start = Instant::now();
        let mut store = Store {
            tx,
            sink,
            shared,
            services: Arc::new(services),
            demo,
            workers: true,
            backends,
            raw: vec![Snapshot::empty(); n],
            latest: vec![Snapshot::empty(); n],
            empty_since: vec![Some(start); n],
            active: None,
            fallbacks_running: false,
            filter: SourceFilter::default(),
            snapshot: Snapshot::empty(),
            hi_res: None,
            hi_res_requested: None,
            sent_artwork: None,
            format_track: None,
            observed_track: None,
            lyrics_generation: 0,
            lyrics_track: None,
            lyrics: LyricsResult::None,
            active_line: None,
            motion_generation: 0,
            motion_track: None,
            motion_url: None,
            motion_last: None,
            storefront: "us".into(),
            token: String::new(),
            animated: true,
        };
        store.configure(config.settings);
        store
    }

    fn begin(&mut self) {
        if self.demo {
            self.set_snapshot(demo::snapshot());
            return;
        }
        self.set_snapshot(Snapshot::empty());
        if let Some(primary) = self.backends.first() {
            primary.start();
        }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Backend { index, snapshot } => {
                if index < self.raw.len() {
                    self.raw[index] = snapshot;
                    self.apply(index);
                    self.evaluate();
                }
            }
            Msg::Verdict { track_id, allowed } => {
                self.filter.record(&track_id, allowed);
                for i in 0..self.raw.len() {
                    self.apply(i);
                }
                self.evaluate();
            }
            Msg::HiRes { track_id, data } => {
                if self.snapshot.track_id().as_deref() == Some(&track_id) {
                    self.hi_res = Some((track_id, data));
                    self.emit_artwork_if_changed();
                }
            }
            Msg::Format { track_id, format } => {
                if self.format_track.as_deref() == Some(&track_id) {
                    self.emit_format(format.as_deref());
                }
            }
            Msg::Lyrics { generation, result } => {
                if generation == self.lyrics_generation {
                    self.set_lyrics(result);
                    self.tick();
                }
            }
            Msg::Motion { generation, url } => {
                if generation == self.motion_generation {
                    self.set_motion_url(url);
                }
            }
            Msg::Command(c) => {
                if !self.demo {
                    if let Some(b) = self.backends.get(self.active.unwrap_or(0)) {
                        b.send(c);
                    }
                }
            }
            Msg::Configure(settings) => self.configure(settings),
        }
    }

    fn configure(&mut self, s: Settings) {
        if let Some(storefront) = s.storefront {
            self.storefront = storefront;
        }
        if let Some(token) = s.apple_music_token {
            self.token = token.trim().to_string();
        }
        if let Some(animated) = s.use_animated_artwork {
            let changed = animated != self.animated;
            self.animated = animated;
            if changed && self.observed_track.is_some() {
                self.motion_load(self.motion_last.clone());
            }
        }
    }

    // MARK: Backend arbitration

    /// Anything that isn't Apple Music, Spotify or YouTube Music counts as nothing playing.
    fn apply(&mut self, i: usize) {
        let mut snap = self.raw[i].clone();
        if let Some(track) = &snap.track {
            let (verdict, check) = self.filter.allows(track);
            if let Some(check) = check.filter(|_| self.workers) {
                let tx = self.tx.clone();
                util::spawn("source-filter", move || {
                    let allowed = source_filter::has_youtube_music_tab(check.browser);
                    let _ = tx.send(Msg::Verdict { track_id: check.track_id, allowed });
                });
            }
            if verdict != Some(true) {
                snap = Snapshot::empty();
            }
        }
        if snap.track.is_some() {
            self.empty_since[i] = None;
        } else if self.empty_since[i].is_none() {
            self.empty_since[i] = Some(Instant::now());
        }
        self.latest[i] = snap;
    }

    /// Backends are in priority order; the first one reporting a track wins, and a lower one
    /// only takes over after the active one has had no track for more than the grace period.
    pub fn evaluate(&mut self) {
        if self.backends.is_empty() {
            return;
        }
        let now = Instant::now();
        let silent_for = |i: usize, latest: &[Snapshot], since: &[Option<Instant>]| {
            latest[i].track.is_none() && now.duration_since(since[i].unwrap_or(now)) > GRACE
        };
        let best = self.latest.iter().position(|s| s.track.is_some());
        let active_silent = self.active.is_none_or(|a| silent_for(a, &self.latest, &self.empty_since));
        if let Some(best) = best {
            let holding = self.active.is_some_and(|a| self.latest[a].track.is_none() && !active_silent);
            if !holding {
                self.active = Some(best);
            }
        } else if active_silent {
            self.active = None;
        }
        let primary_idle = silent_for(0, &self.latest, &self.empty_since);
        if primary_idle != self.fallbacks_running {
            self.fallbacks_running = primary_idle;
            for b in &self.backends[1..] {
                if primary_idle { b.start() } else { b.stop() }
            }
        }
        let next = self.active.map(|a| self.latest[a].clone()).unwrap_or_else(Snapshot::empty);
        if next != self.snapshot {
            self.set_snapshot(next);
        }
        if let Some(track) = self.snapshot.track.clone() {
            self.fetch_hi_res_if_needed(&track);
        }
        let id = self.snapshot.track_id();
        if id != self.format_track {
            self.probe_format();
        }
    }

    fn set_snapshot(&mut self, next: Snapshot) {
        self.snapshot = next;
        *util::lock(&self.shared.snapshot) = Some(self.snapshot.clone());
        self.sink.emit(events::SNAPSHOT, &SnapshotEvent::from(&self.snapshot), &[]);
        self.emit_artwork_if_changed();
        let id = self.snapshot.track_id();
        if self.observed_track.as_ref() != Some(&id) {
            self.observed_track = Some(id);
            let track = self.snapshot.track.clone();
            self.lyrics_track_changed(track.as_ref());
            self.motion_load(track);
        }
    }

    // MARK: Artwork

    /// Best artwork for the current track: hi-res when available, else what the player reported.
    fn artwork(&self) -> Option<Artwork> {
        let track = self.snapshot.track.as_ref()?;
        let id = track.id();
        match &self.hi_res {
            Some((hid, data)) if *hid == id => Some(data.clone()),
            _ => track.artwork.clone(),
        }
    }

    fn emit_artwork_if_changed(&mut self) {
        let artwork = self.artwork();
        let id = self.snapshot.track_id();
        let identity = (id.clone(), artwork.as_ref().map_or(0, |a| Arc::as_ptr(a) as usize));
        if self.sent_artwork.as_ref() == Some(&identity) {
            return;
        }
        self.sent_artwork = Some(identity);
        let event = TrackKeyed { track_id: id.as_deref(), value: serde_json::Map::new() };
        self.sink.emit(events::ARTWORK, &event, artwork.as_deref().map_or(&[][..], Vec::as_slice));
    }

    fn fetch_hi_res_if_needed(&mut self, track: &TrackInfo) {
        let id = track.id();
        if self.hi_res_requested.as_deref() == Some(&id) {
            return;
        }
        if util::image_width(track.artwork.as_deref().map_or(&[][..], Vec::as_slice)) >= 1200 {
            return;
        }
        self.hi_res_requested = Some(id.clone());
        if !self.workers {
            return;
        }
        let tx = self.tx.clone();
        let track = TrackInfo { artwork: None, ..track.clone() };
        util::spawn("hi-res-artwork", move || {
            let from_youtube_music =
                !matches!(track.source.as_deref(), Some("com.apple.Music" | "com.spotify.client"));
            let url = from_youtube_music
                .then(|| ytm_tab::artwork_url(&track))
                .flatten()
                .or_else(|| artwork::static_artwork_url(&track));
            if let Some(data) = url.and_then(|u| artwork::download_image(&u)) {
                let _ = tx.send(Msg::HiRes { track_id: id, data: Arc::new(data) });
            }
        });
    }

    // MARK: Audio format

    fn probe_format(&mut self) {
        self.format_track = self.snapshot.track_id();
        self.emit_format(None);
        let Some(track) = self.snapshot.track.clone().filter(|_| self.workers) else { return };
        let (tx, services, storefront) = (self.tx.clone(), self.services.clone(), self.storefront.clone());
        let track = TrackInfo { artwork: None, ..track };
        util::spawn("audio-format", move || {
            let format = audio_format::current(&track, &services.apple, &storefront);
            let _ = tx.send(Msg::Format { track_id: track.id(), format });
        });
    }

    fn emit_format(&self, format: Option<&str>) {
        #[derive(Serialize)]
        struct F<'a> {
            format: Option<&'a str>,
        }
        let event = TrackKeyed { track_id: self.format_track.as_deref(), value: F { format } };
        self.sink.emit(events::FORMAT, &event, &[]);
    }

    // MARK: Lyrics

    fn lyrics_track_changed(&mut self, track: Option<&TrackInfo>) {
        self.lyrics_generation += 1;
        self.set_active_line(None);
        self.lyrics_track = track.map(TrackInfo::id);
        let Some(track) = track else {
            self.set_lyrics(LyricsResult::None);
            return;
        };
        self.set_lyrics(LyricsResult::Loading);
        if !self.workers {
            return;
        }
        let query = TrackInfo {
            title: track_match::cleaned_title(&track.title),
            artist: track_match::cleaned_artist(&track.artist),
            artwork: None,
            ..track.clone()
        };
        let (tx, services, generation, demo) = (self.tx.clone(), self.services.clone(), self.lyrics_generation, self.demo);
        let (storefront, token) = (self.storefront.clone(), self.token.clone());
        util::spawn("lyrics", move || {
            // Apple Music's syllable-timed lyrics when a token is set and Apple has them; LRCLIB otherwise.
            let result = if demo {
                demo::lyrics()
            } else if let Some(apple) = services.apple.lyrics(&query, &storefront, &token) {
                apple
            } else {
                services.lrclib.lyrics(&query)
            };
            let _ = tx.send(Msg::Lyrics { generation, result });
        });
    }

    fn set_lyrics(&mut self, result: LyricsResult) {
        self.lyrics = result;
        #[derive(Serialize)]
        struct L<'a> {
            result: &'a LyricsResult,
        }
        let event = TrackKeyed { track_id: self.lyrics_track.as_deref(), value: L { result: &self.lyrics } };
        self.sink.emit(events::LYRICS, &event, &[]);
    }

    fn tick(&mut self) {
        if !self.snapshot.playing && self.active_line.is_some() {
            return; // paused: the line can't change
        }
        let index = match &self.lyrics {
            LyricsResult::Synced { lines } => lrc::active_index(lines, self.snapshot.position(util::now())),
            _ => None,
        };
        self.set_active_line(index);
    }

    fn set_active_line(&mut self, index: Option<usize>) {
        if index == self.active_line {
            return;
        }
        self.active_line = index;
        #[derive(Serialize)]
        struct A {
            index: Option<usize>,
        }
        self.sink.emit(events::ACTIVE_LINE, &A { index }, &[]);
    }

    // MARK: Motion artwork

    /// Loads the motion-artwork HLS URL for `track` (nil while loading, disabled, or unavailable).
    fn motion_load(&mut self, track: Option<TrackInfo>) {
        self.motion_last = track.clone();
        self.motion_generation += 1;
        let id = track.as_ref().map(TrackInfo::id);
        if self.motion_track != id {
            self.set_motion_url(None);
        }
        self.motion_track = id;
        let Some(track) = track.filter(|_| self.animated) else {
            self.set_motion_url(None);
            return;
        };
        if let Ok(forced) = std::env::var("ENCORE_DEBUG_MOTION") {
            self.set_motion_url(Some(forced));
            return;
        }
        if self.demo {
            self.set_motion_url(None);
            return;
        }
        if !self.workers {
            return;
        }
        let (tx, services, generation, storefront) =
            (self.tx.clone(), self.services.clone(), self.motion_generation, self.storefront.clone());
        let track = TrackInfo { artwork: None, ..track };
        util::spawn("motion-artwork", move || {
            let url = services.motion.motion_artwork(&track, &storefront);
            let _ = tx.send(Msg::Motion { generation, url });
        });
    }

    fn set_motion_url(&mut self, url: Option<String>) {
        if url == self.motion_url {
            return;
        }
        self.motion_url = url;
        #[derive(Serialize)]
        struct M<'a> {
            url: Option<&'a str>,
        }
        let event = TrackKeyed { track_id: self.motion_track.as_deref(), value: M { url: self.motion_url.as_deref() } };
        self.sink.emit(events::MOTION, &event, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[derive(Clone, Default)]
    struct Probe(Arc<Mutex<Vec<String>>>);

    struct FakeBackend {
        name: &'static str,
        probe: Probe,
    }

    impl Backend for FakeBackend {
        fn start(&self) {
            util::lock(&self.probe.0).push(format!("{} start", self.name));
        }
        fn stop(&self) {
            util::lock(&self.probe.0).push(format!("{} stop", self.name));
        }
        fn send(&self, c: Command) {
            util::lock(&self.probe.0).push(format!("{} {c:?}", self.name));
        }
    }

    fn playing(title: &str) -> Snapshot {
        Snapshot {
            track: Some(TrackInfo { title: title.into(), source: Some("com.spotify.client".into()), ..Default::default() }),
            playing: true,
            elapsed: 0.0,
            timestamp: util::now(),
        }
    }

    fn store(probe: &Probe) -> Store {
        let (tx, _rx) = mpsc::channel();
        let backends: Vec<Box<dyn Backend>> = vec![
            Box::new(FakeBackend { name: "primary", probe: probe.clone() }),
            Box::new(FakeBackend { name: "fallback", probe: probe.clone() }),
        ];
        let config = Config {
            cache_directory: Some(std::env::temp_dir().join("encore-store-test").to_string_lossy().into()),
            settings: Settings { use_animated_artwork: Some(false), ..Default::default() },
            ..Default::default()
        };
        let mut s = Store::new(config, Sink::new(|_, _, _| {}), Arc::default(), tx, backends, false);
        s.workers = false;
        s
    }

    #[test]
    fn primary_wins_and_fallbacks_wait_for_grace() {
        let probe = Probe::default();
        let mut s = store(&probe);
        s.begin();
        s.handle(Msg::Backend { index: 1, snapshot: playing("Fallback song") });
        // Primary has been empty for less than the grace period, but nothing else is active: the fallback shows.
        assert_eq!(s.snapshot.track.as_ref().unwrap().title, "Fallback song");
        s.handle(Msg::Backend { index: 0, snapshot: playing("Primary song") });
        assert_eq!(s.snapshot.track.as_ref().unwrap().title, "Primary song");
        assert_eq!(s.active, Some(0));
        // Primary goes quiet: it is held for the grace period, then the fallback takes over.
        s.handle(Msg::Backend { index: 0, snapshot: Snapshot::empty() });
        assert!(s.snapshot.track.is_none());
        assert_eq!(s.active, Some(0));
        s.empty_since[0] = Some(Instant::now() - GRACE - Duration::from_millis(10));
        s.evaluate();
        assert_eq!(s.active, Some(1));
        assert_eq!(s.snapshot.track.as_ref().unwrap().title, "Fallback song");
        assert!(s.fallbacks_running);
        s.handle(Msg::Command(Command::Next));
        let log = util::lock(&probe.0).clone();
        assert_eq!(log, vec!["primary start", "fallback start", "fallback Next"]);
    }

    #[test]
    fn unsupported_sources_count_as_nothing() {
        let probe = Probe::default();
        let mut s = store(&probe);
        let mut podcast = playing("Episode");
        podcast.track.as_mut().unwrap().source = Some("com.apple.podcasts".into());
        s.handle(Msg::Backend { index: 0, snapshot: podcast });
        assert!(s.snapshot.track.is_none());
    }

    #[test]
    fn stale_lyrics_are_dropped() {
        let probe = Probe::default();
        let mut s = store(&probe);
        s.handle(Msg::Backend { index: 0, snapshot: playing("One") });
        let first = s.lyrics_generation;
        assert_eq!(s.lyrics, LyricsResult::Loading);
        s.handle(Msg::Backend { index: 0, snapshot: playing("Two") });
        s.handle(Msg::Lyrics { generation: first, result: LyricsResult::Plain { text: "old".into() } });
        assert_eq!(s.lyrics, LyricsResult::Loading);
        s.handle(Msg::Lyrics { generation: s.lyrics_generation, result: LyricsResult::Plain { text: "new".into() } });
        assert_eq!(s.lyrics, LyricsResult::Plain { text: "new".into() });
    }
    #[test]
    fn settings_arrive_one_key_at_a_time() {
        let mut s = store(&Probe::default());
        let full: Settings =
            serde_json::from_str(r#"{"storefront":"us","appleMusicToken":" tok ","useAnimatedArtwork":true}"#).unwrap();
        s.handle(Msg::Configure(full));
        // Swift sends only the setting that changed; the others must keep their values.
        s.handle(Msg::Configure(serde_json::from_str(r#"{"storefront":"gb"}"#).unwrap()));
        assert_eq!((s.storefront.as_str(), s.token.as_str(), s.animated), ("gb", "tok", true));
        s.handle(Msg::Configure(serde_json::from_str(r#"{"useAnimatedArtwork":false}"#).unwrap()));
        assert_eq!((s.storefront.as_str(), s.token.as_str(), s.animated), ("gb", "tok", false));
        s.handle(Msg::Configure(serde_json::from_str(r#"{"appleMusicToken":""}"#).unwrap()));
        assert_eq!((s.storefront.as_str(), s.token.as_str(), s.animated), ("gb", "", false));
    }
}
