//! AppleScript-driven backend for Music.app, Spotify and YouTube Music tabs in Safari / Chrome.
//! Used only while the MediaRemote adapter has nothing (polling costs more). One worker thread does
//! all polling and commands, in order, like the serial queue it replaces.

use crate::backend::{Backend, Reporter};
use crate::models::{Artwork, Command, Snapshot, TrackInfo};
use crate::{applescript, artwork, util};
use regex::Regex;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Player {
    Music,
    Spotify,
    SafariYtm,
    ChromeYtm,
}

impl Player {
    fn bundle_id(self) -> &'static str {
        match self {
            Player::Music => "com.apple.Music",
            Player::Spotify => "com.spotify.client",
            Player::SafariYtm => "com.apple.Safari",
            Player::ChromeYtm => "com.google.Chrome",
        }
    }

    fn app_name(self) -> &'static str {
        match self {
            Player::Music => "Music",
            Player::Spotify => "Spotify",
            Player::SafariYtm => "Safari",
            Player::ChromeYtm => "Google Chrome",
        }
    }

    fn is_running(self) -> bool {
        util::is_running(self.bundle_id())
    }
}

#[derive(Clone, Debug)]
struct Reading {
    player: Player,
    window: i64,
    tab: i64,
    track: TrackInfo,
    playing: bool,
    elapsed: f64,
    artwork_url: Option<String>,
}

enum Ctl {
    Start,
    Stop,
    Send(Command),
    ArtworkDone { key: String, data: Option<Vec<u8>> },
}

pub struct BrowserBackend {
    tx: Sender<Ctl>,
}

impl BrowserBackend {
    pub fn new(reporter: Reporter) -> Self {
        let (tx, rx) = mpsc::channel();
        let worker_tx = tx.clone();
        util::spawn("browser-backend", move || {
            let mut w = Worker { reporter, tx: worker_tx, target: None, last: Snapshot::empty(), art: ArtState::default() };
            let interval = Duration::from_secs(1);
            let mut next_poll: Option<Instant> = None; // Some while started
            loop {
                let msg = match next_poll {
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
                match msg {
                    Some(Ctl::Start) => {
                        if next_poll.is_none() {
                            next_poll = Some(Instant::now()); // first poll right away
                        }
                    }
                    Some(Ctl::Stop) => next_poll = None,
                    Some(Ctl::Send(c)) => w.send(c),
                    Some(Ctl::ArtworkDone { key, data }) => w.artwork_done(key, data),
                    None => {}
                }
                if let Some(at) = next_poll {
                    let now = Instant::now();
                    if now >= at {
                        w.poll();
                        next_poll = Some(if at + interval > now { at + interval } else { now + interval });
                    }
                }
            }
        });
        BrowserBackend { tx }
    }
}

impl Backend for BrowserBackend {
    fn start(&self) {
        let _ = self.tx.send(Ctl::Start);
    }
    fn stop(&self) {
        let _ = self.tx.send(Ctl::Stop);
    }
    fn send(&self, command: Command) {
        let _ = self.tx.send(Ctl::Send(command));
    }
}

#[derive(Default)]
struct ArtState {
    key: Option<String>,
    data: Option<Artwork>,
    downloading: Option<String>,
}

struct Worker {
    reporter: Reporter,
    tx: Sender<Ctl>,
    target: Option<Reading>,
    last: Snapshot,
    art: ArtState,
}

const SEP: &str = "\u{1F}";

impl Worker {
    fn send(&mut self, command: Command) {
        let Some(t) = self.target.clone() else { return };
        match t.player {
            Player::Music | Player::Spotify => {
                let verb = match command {
                    Command::Play => "play".to_string(),
                    Command::Pause => "pause".to_string(),
                    Command::TogglePlayPause => "playpause".to_string(),
                    Command::Next => "next track".to_string(),
                    Command::Previous => "previous track".to_string(),
                    Command::Seek(s) => format!("set player position to {s}"),
                };
                applescript::string(&format!("tell application \"{}\" to {verb}", t.player.app_name()));
            }
            Player::SafariYtm | Player::ChromeYtm => {
                applescript::string(&wrap(&control_js(command), &t));
            }
        }
        self.poll();
    }

    fn poll(&mut self) {
        let mut readings = Vec::new();
        if Player::Spotify.is_running() {
            readings.extend(read_spotify());
        }
        if Player::Music.is_running() {
            readings.extend(read_music());
        }
        for p in [Player::SafariYtm, Player::ChromeYtm] {
            if p.is_running() {
                readings.extend(read_ytm(p));
            }
        }
        let Some(chosen) = readings.iter().find(|r| r.playing).or(readings.first()).cloned() else {
            self.target = None;
            self.emit(Snapshot::empty());
            return;
        };
        let mut track = chosen.track.clone();
        track.artwork = self.artwork(&chosen);
        self.target = Some(chosen.clone());
        self.emit(Snapshot { track: Some(track), playing: chosen.playing, elapsed: chosen.elapsed, timestamp: util::now() });
    }

    /// Reports only when something a consumer cannot extrapolate has changed.
    fn emit(&mut self, snap: Snapshot) {
        let last = &self.last;
        let predicted = if last.playing { last.elapsed + (snap.timestamp - last.timestamp) } else { last.elapsed };
        let unchanged =
            snap.track == last.track && snap.playing == last.playing && (snap.elapsed - predicted).abs() < 1.5;
        if unchanged {
            return;
        }
        self.last = snap.clone();
        self.reporter.report(snap);
    }

    fn artwork(&mut self, r: &Reading) -> Option<Artwork> {
        if let Some(url) = &r.artwork_url {
            if self.art.key.as_deref() == Some(url) {
                return self.art.data.clone();
            }
            if self.art.downloading.as_deref() != Some(url) {
                self.art.downloading = Some(url.clone());
                let (tx, key) = (self.tx.clone(), url.clone());
                util::spawn("artwork-download", move || {
                    let data = artwork::download_image(&key);
                    let _ = tx.send(Ctl::ArtworkDone { key, data });
                });
            }
            return None;
        }
        if r.player != Player::Music {
            return None;
        }
        let id = r.track.id();
        if self.art.key.as_deref() != Some(&id) {
            self.art.key = Some(id);
            self.art.data = applescript::data(r#"tell application "Music" to return raw data of artwork 1 of current track"#)
                .filter(|d| util::is_image(d))
                .map(Arc::new);
        }
        self.art.data.clone()
    }

    fn artwork_done(&mut self, key: String, data: Option<Vec<u8>>) {
        self.art.downloading = None;
        let Some(data) = data else { return };
        self.art.key = Some(key);
        self.art.data = Some(Arc::new(data));
        self.poll();
    }
}

fn fields(output: Option<String>) -> Option<Vec<String>> {
    Some(output?.split(SEP).map(String::from).collect())
}

/// AppleScript numbers come back with the locale's decimal separator.
fn number(s: &str) -> f64 {
    s.replace(',', ".").parse().unwrap_or(0.0)
}

fn read_music() -> Option<Reading> {
    let src = r#"set d to ASCII character 31
tell application "Music"
    if player state is stopped then return ""
    set t to current track
    return (name of t) & d & (artist of t) & d & (album of t) & d & (duration of t) & d & player position & d & (player state as text)
end tell"#;
    let f = fields(applescript::string(src))?;
    if f.len() < 6 {
        return None;
    }
    let track = TrackInfo {
        title: f[0].clone(),
        artist: f[1].clone(),
        album: f[2].clone(),
        duration: number(&f[3]),
        artwork: None,
        source: Some(Player::Music.bundle_id().into()),
    };
    Some(Reading {
        player: Player::Music,
        window: 0,
        tab: 0,
        track,
        playing: f[5] == "playing",
        elapsed: number(&f[4]),
        artwork_url: None,
    })
}

fn read_spotify() -> Option<Reading> {
    let src = r#"set d to ASCII character 31
tell application "Spotify"
    if player state is stopped then return ""
    set t to current track
    return (name of t) & d & (artist of t) & d & (album of t) & d & (duration of t) & d & player position & d & (player state as text) & d & (artwork url of t)
end tell"#;
    let f = fields(applescript::string(src))?;
    if f.len() < 7 {
        return None;
    }
    let track = TrackInfo {
        title: f[0].clone(),
        artist: f[1].clone(),
        album: f[2].clone(),
        duration: number(&f[3]) / 1000.0,
        artwork: None,
        source: Some(Player::Spotify.bundle_id().into()),
    };
    Some(Reading {
        player: Player::Spotify,
        window: 0,
        tab: 0,
        track,
        playing: f[5] == "playing",
        elapsed: number(&f[4]),
        artwork_url: Some(f[6].clone()).filter(|u| !u.is_empty()),
    })
}

const READ_JS: &str = "(function(){var m=navigator.mediaSession.metadata,v=document.querySelector('video');\
if(!m||!v)return '';var a=m.artwork&&m.artwork.length?m.artwork[m.artwork.length-1].src:'';\
return JSON.stringify({t:m.title,a:m.artist,al:m.album,art:a,d:v.duration,p:v.currentTime,playing:!v.paused})})()";

fn read_ytm(player: Player) -> Vec<Reading> {
    let js = applescript::escape(READ_JS);
    let call = if player == Player::SafariYtm {
        format!("do JavaScript \"{js}\" in t")
    } else {
        format!("execute t javascript \"{js}\"")
    };
    let src = format!(
        r#"set d to ASCII character 31
set out to ""
tell application "{app}"
    repeat with w in windows
        set wid to id of w
        repeat with i from 1 to (count of tabs of w)
            set t to tab i of w
            try
                if (URL of t) contains "music.youtube.com" then
                    set r to {call}
                    set out to out & wid & d & i & d & r & linefeed
                end if
            end try
        end repeat
    end repeat
end tell
return out"#,
        app = player.app_name()
    );
    let Some(output) = applescript::string(&src) else { return Vec::new() };
    output.split('\n').filter(|l| !l.is_empty()).filter_map(|line| parse_ytm_line(line, player)).collect()
}

fn parse_ytm_line(line: &str, player: Player) -> Option<Reading> {
    let f: Vec<&str> = line.split(SEP).collect();
    if f.len() != 3 {
        return None;
    }
    let (window, tab) = (f[0].parse().ok()?, f[1].parse().ok()?);
    let obj: serde_json::Value = serde_json::from_str(f[2]).ok()?;
    let title = obj["t"].as_str()?;
    let text = |k: &str| obj[k].as_str().unwrap_or("").to_string();
    let track = TrackInfo {
        title: title.to_string(),
        artist: text("a"),
        album: text("al"),
        duration: obj["d"].as_f64().filter(|d| d.is_finite()).unwrap_or(0.0),
        artwork: None,
        source: Some(player.bundle_id().into()),
    };
    Some(Reading {
        player,
        window,
        tab,
        track,
        playing: obj["playing"].as_bool().unwrap_or(false),
        elapsed: obj["p"].as_f64().unwrap_or(0.0),
        artwork_url: large_artwork_url(obj["art"].as_str()),
    })
}

fn wrap(js: &str, r: &Reading) -> String {
    let target = format!("tab {} of window id {}", r.tab, r.window);
    let js = applescript::escape(js);
    if r.player == Player::SafariYtm {
        format!("tell application \"Safari\" to do JavaScript \"{js}\" in {target}")
    } else {
        format!("tell application \"Google Chrome\" to execute ({target}) javascript \"{js}\"")
    }
}

fn control_js(c: Command) -> String {
    let click = |sel: &str| format!("document.querySelector('ytmusic-player-bar {sel}').click()");
    let video = "var v=document.querySelector('video');";
    match c {
        Command::TogglePlayPause => click(".play-pause-button"),
        Command::Play => format!("{video}if(v&&v.paused){{{}}}", click(".play-pause-button")),
        Command::Pause => format!("{video}if(v&&!v.paused){{{}}}", click(".play-pause-button")),
        Command::Next => click(".next-button"),
        Command::Previous => click(".previous-button"),
        Command::Seek(t) => format!("{video}if(v)v.currentTime={t}"),
    }
}

static GOOGLE_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=w\d+-h\d+.*$").unwrap());

fn large_artwork_url(s: Option<&str>) -> Option<String> {
    let s = s.filter(|s| !s.is_empty())?;
    Some(GOOGLE_TAIL.replace(s, "=w600-h600").into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tab_lines() {
        let line = format!(
            "123{SEP}2{SEP}{}",
            r#"{"t":"Song","a":"Artist","al":"","art":"https://lh3.googleusercontent.com/x=w120-h120-l90-rj","d":201.5,"p":12.25,"playing":true}"#
        );
        let r = parse_ytm_line(&line, Player::ChromeYtm).unwrap();
        assert_eq!((r.window, r.tab, r.playing, r.elapsed), (123, 2, true, 12.25));
        assert_eq!(r.track.duration, 201.5);
        assert_eq!(r.artwork_url.as_deref(), Some("https://lh3.googleusercontent.com/x=w600-h600"));
        assert!(parse_ytm_line("1\u{1F}2", Player::ChromeYtm).is_none());
        let no_duration = format!("1{SEP}1{SEP}{}", r#"{"t":"S","d":null}"#);
        assert_eq!(parse_ytm_line(&no_duration, Player::SafariYtm).unwrap().track.duration, 0.0);
    }

    #[test]
    fn scripts() {
        let r = Reading {
            player: Player::SafariYtm,
            window: 7,
            tab: 3,
            track: TrackInfo::default(),
            playing: true,
            elapsed: 0.0,
            artwork_url: None,
        };
        assert_eq!(
            wrap(&control_js(Command::Next), &r),
            "tell application \"Safari\" to do JavaScript \"document.querySelector('ytmusic-player-bar .next-button').click()\" in tab 3 of window id 7"
        );
        assert_eq!(control_js(Command::Seek(42.5)), "var v=document.querySelector('video');if(v)v.currentTime=42.5");
        assert_eq!(number("3,5"), 3.5);
    }
}
