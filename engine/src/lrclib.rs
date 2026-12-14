//! LRCLIB lyrics client. `lyrics` never fails; network failures yield `None` and are not cached.

use crate::models::{LyricsResult, TrackInfo};
use crate::{http, lrc, util};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    track_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    artist_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instrumental: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plain_lyrics: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    synced_lyrics: Option<String>,
}

enum Outcome {
    Found(Entry),
    NotFound,
    Failed,
}

const BASE: &str = "https://lrclib.net/api";
const USER_AGENT: &str = "Encore/0.1 (https://github.com/mzc6101)";
const NEGATIVE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const DURATION_TOLERANCE: f64 = 8.0;

pub struct LrcLib {
    cache_dir: PathBuf,
}

impl LrcLib {
    pub fn new(cache_dir: PathBuf) -> Self {
        let dir = cache_dir.clone();
        util::spawn("lrclib-prune", move || prune(&dir, 500));
        LrcLib { cache_dir }
    }

    pub fn lyrics(&self, track: &TrackInfo) -> LyricsResult {
        if track.title.is_empty() {
            return LyricsResult::None;
        }
        if let Some(cached) = self.read_cache(track) {
            return cached;
        }
        let mut failed = false;
        let mut entry = None;
        let albums: Vec<Option<&str>> =
            if track.album.is_empty() { vec![None] } else { vec![Some(track.album.as_str()), None] };
        for album in albums {
            match get(track, album) {
                Outcome::Found(e) => entry = Some(e),
                Outcome::Failed => failed = true,
                Outcome::NotFound => {}
            }
            if entry.is_some() {
                break;
            }
        }
        if entry.is_none() {
            match search(track) {
                Outcome::Found(e) => entry = Some(e),
                Outcome::Failed => failed = true,
                Outcome::NotFound => {}
            }
        }
        if let Some(entry) = entry {
            self.write_cache(track, &entry);
            return result(&entry);
        }
        if !failed {
            self.write_cache(track, &Entry::default()); // definitive miss: remember for a week
        }
        LyricsResult::None
    }

    // Disk cache: SHA-256 of the track id, same files the Swift version wrote.

    fn cache_path(&self, track: &TrackInfo) -> PathBuf {
        self.cache_dir.join(format!("{}.json", util::sha256_hex(&track.id())))
    }

    fn read_cache(&self, track: &TrackInfo) -> Option<LyricsResult> {
        let path = self.cache_path(track);
        let entry: Entry = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
        let is_miss = entry.instrumental != Some(true)
            && entry.synced_lyrics.as_deref().unwrap_or("").is_empty()
            && entry.plain_lyrics.as_deref().unwrap_or("").is_empty();
        if is_miss {
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if modified.and_then(|m| SystemTime::now().duration_since(m).ok()).is_some_and(|age| age > NEGATIVE_TTL) {
                return None;
            }
        }
        Some(result(&entry))
    }

    fn write_cache(&self, track: &TrackInfo, entry: &Entry) {
        let _ = std::fs::create_dir_all(&self.cache_dir);
        if let Ok(data) = serde_json::to_vec(entry) {
            write_atomic(&self.cache_path(track), &data);
        }
    }
}

pub fn write_atomic(path: &Path, data: &[u8]) {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    if std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Keep only the newest `keep` cached files (~5 KB each), so the cache can't grow forever.
fn prune(dir: &Path, keep: usize) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(PathBuf, SystemTime)> = read
        .flatten()
        .map(|e| {
            let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            (e.path(), modified)
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by(|a, b| b.1.cmp(&a.1));
    for (path, _) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

fn request(path: &str, query: &[(&str, &str)]) -> Option<http::Response> {
    http::get(&format!("{BASE}/{path}"), query, &[("User-Agent", USER_AGENT)])
}

fn get(track: &TrackInfo, album: Option<&str>) -> Outcome {
    // Whole seconds; the server tolerates about two seconds either way.
    let duration = (track.duration.round() as i64).to_string();
    let mut query = vec![("track_name", track.title.as_str()), ("artist_name", track.artist.as_str())];
    if let Some(album) = album {
        query.push(("album_name", album));
    }
    if track.duration > 0.0 {
        query.push(("duration", duration.as_str()));
    }
    let Some(resp) = request("get", &query) else { return Outcome::Failed };
    if resp.status == 404 {
        return Outcome::NotFound;
    }
    match (resp.status, serde_json::from_slice::<Entry>(&resp.body)) {
        (200, Ok(entry)) => Outcome::Found(entry),
        _ => Outcome::Failed,
    }
}

fn search(track: &TrackInfo) -> Outcome {
    let query = [("track_name", track.title.as_str()), ("artist_name", track.artist.as_str())];
    let Some(resp) = request("search", &query) else { return Outcome::Failed };
    let all = match (resp.status, serde_json::from_slice::<Vec<Entry>>(&resp.body)) {
        (200, Ok(all)) => all,
        _ => return if resp.status == 404 { Outcome::NotFound } else { Outcome::Failed },
    };
    best_match(all, track.duration).map_or(Outcome::NotFound, Outcome::Found)
}

/// Within the duration tolerance, prefer synced lyrics, then the closest duration.
fn best_match(all: Vec<Entry>, duration: f64) -> Option<Entry> {
    let gap = |e: &Entry| if duration > 0.0 { (e.duration.unwrap_or(duration) - duration).abs() } else { 0.0 };
    let synced = |e: &Entry| !e.synced_lyrics.as_deref().unwrap_or("").is_empty();
    let mut best: Option<Entry> = None;
    for e in all {
        if duration > 0.0 && e.duration.is_some_and(|d| (d - duration).abs() > DURATION_TOLERANCE) {
            continue;
        }
        let better = match &best {
            None => true,
            Some(b) => if synced(&e) != synced(b) { synced(&e) } else { gap(&e) < gap(b) },
        };
        if better {
            best = Some(e);
        }
    }
    best
}

fn result(e: &Entry) -> LyricsResult {
    if e.instrumental == Some(true) {
        return LyricsResult::None;
    }
    if let Some(s) = e.synced_lyrics.as_deref().filter(|s| !s.is_empty()) {
        let lines = lrc::parse(s);
        if !lines.is_empty() {
            return LyricsResult::Synced { lines };
        }
    }
    match e.plain_lyrics.as_deref().map(str::trim) {
        Some(p) if !p.is_empty() => LyricsResult::Plain { text: p.to_string() },
        _ => LyricsResult::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(duration: Option<f64>, synced: &str) -> Entry {
        Entry { duration, synced_lyrics: Some(synced.into()), plain_lyrics: Some("plain".into()), ..Default::default() }
    }

    #[test]
    fn prefers_synced_then_closest() {
        let all = vec![entry(Some(200.0), ""), entry(Some(205.0), "[00:01.00]a"), entry(Some(201.0), "[00:01.00]b")];
        let best = best_match(all, 200.0).unwrap();
        assert_eq!(best.duration, Some(201.0));
    }

    #[test]
    fn drops_far_durations() {
        assert!(best_match(vec![entry(Some(300.0), "[00:01.00]a")], 200.0).is_none());
        assert!(best_match(vec![entry(None, "[00:01.00]a")], 200.0).is_some());
        assert!(best_match(vec![entry(Some(300.0), "")], 0.0).is_some());
    }

    #[test]
    fn maps_entries() {
        assert_eq!(result(&Entry { instrumental: Some(true), ..entry(None, "[00:01.00]x") }), LyricsResult::None);
        assert!(matches!(result(&entry(None, "[00:01.00]x")), LyricsResult::Synced { .. }));
        assert_eq!(result(&entry(None, "")), LyricsResult::Plain { text: "plain".into() });
        assert_eq!(result(&Entry::default()), LyricsResult::None);
    }

    #[test]
    fn cache_round_trip_reads_swift_files() {
        let dir = std::env::temp_dir().join(format!("encore-lrclib-test-{}", std::process::id()));
        let client = LrcLib { cache_dir: dir.clone() };
        let track = TrackInfo { title: "T".into(), artist: "A".into(), album: "B".into(), ..Default::default() };
        // As Swift's JSONEncoder wrote it.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(client.cache_path(&track), br#"{"duration":233,"syncedLyrics":"[00:01.00]Hi"}"#).unwrap();
        assert!(matches!(client.read_cache(&track), Some(LyricsResult::Synced { .. })));
        client.write_cache(&track, &Entry::default());
        assert_eq!(client.read_cache(&track), Some(LyricsResult::None));
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(util::sha256_hex("A|T|B").len(), 64);
    }
}
