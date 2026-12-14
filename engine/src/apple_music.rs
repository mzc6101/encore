//! Apple Music's own time-synced lyrics, with syllable timing where Apple has it. Needs the user's Apple Music
//! "media-user-token" (an active subscription); the developer token is the public one music.apple.com's web player uses.
//! Returns nil when there's no token, no catalog match or no lyrics, so the caller falls back to LRCLIB.

use crate::models::{LyricsResult, TrackInfo};
use crate::{http, track_match, ttml, util};
use regex::Regex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

const MISS_TTL: f64 = 24.0 * 3600.0;
const SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const API: &str = "https://amp-api.music.apple.com/v1/catalog";

static INDEX_JS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/assets/index[~-][A-Za-z0-9_-]+\.js").unwrap());
static JWT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+").unwrap());

pub struct AppleMusic {
    cache_dir: PathBuf,
    developer_token: Mutex<Option<String>>,
    misses: Mutex<HashMap<String, f64>>,
}

impl AppleMusic {
    pub fn new(cache_dir: PathBuf) -> Self {
        AppleMusic { cache_dir, developer_token: Mutex::new(None), misses: Mutex::new(HashMap::new()) }
    }

    pub fn lyrics(&self, track: &TrackInfo, storefront: &str, user_token: &str) -> Option<LyricsResult> {
        if user_token.is_empty() || track.title.is_empty() {
            return None;
        }
        let id = track.id();
        let cache_path = self.cache_dir.join(format!("am-{}.ttml", util::sha256_hex(&id)));
        if let Ok(cached) = std::fs::read_to_string(&cache_path) {
            return ttml::parse(&cached);
        }
        if util::lock(&self.misses).get(&id).is_some_and(|&missed| util::now() - missed < MISS_TTL) {
            return None;
        }
        let Some(song_id) = self.catalog_id(track, storefront) else {
            self.remember_miss(&id);
            return None;
        };
        let mut status = 0;
        let mut ttml_text = None;
        for attempt in 0..2 {
            let developer = self.token(attempt > 0)?;
            (ttml_text, status) = fetch(&song_id, storefront, &developer, user_token);
            if status != 401 && status != 403 {
                break;
            }
        }
        let parsed = ttml_text.as_deref().and_then(ttml::parse);
        let (Some(text), Some(result)) = (ttml_text, parsed) else {
            if status == 200 || status == 404 {
                self.remember_miss(&id); // not a network or auth failure
            }
            return None;
        };
        let _ = std::fs::create_dir_all(&self.cache_dir);
        crate::lrclib::write_atomic(&cache_path, text.as_bytes());
        Some(result)
    }

    /// Formats Apple offers this song in ("atmos", "lossless", "hi-res-lossless", ...). Needs no user token.
    pub fn audio_traits(&self, track: &TrackInfo, storefront: &str) -> Vec<String> {
        let (Some(id), Some(developer)) = (self.catalog_id(track, storefront), self.token(false)) else {
            return Vec::new();
        };
        let auth = format!("Bearer {developer}");
        let url = format!("{API}/{storefront}/songs/{id}");
        let headers = [("Authorization", auth.as_str()), ("Origin", "https://music.apple.com")];
        let Some(json) = http::get(&url, &[("extend", "audioTraits")], &headers).and_then(|r| r.json()) else {
            return Vec::new();
        };
        json["data"][0]["attributes"]["audioTraits"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }

    /// Catalog song ID from the public iTunes Search API, matched on title and lead artist.
    fn catalog_id(&self, track: &TrackInfo, storefront: &str) -> Option<String> {
        let term = format!("{} {}", track.title, track_match::lead_artist_name(&track.artist));
        let query = [("term", term.as_str()), ("entity", "song"), ("limit", "10"), ("country", storefront)];
        let results = http::json_results("https://itunes.apple.com/search", &query, "results");
        let gap = |r: &serde_json::Value| (r["trackTimeMillis"].as_f64().unwrap_or(0.0) / 1000.0 - track.duration).abs();
        let mut best: Option<&serde_json::Value> = None;
        for r in results.iter().filter(|r| track_match::matches(r["trackName"].as_str(), r["artistName"].as_str(), track)) {
            // Prefer the closest duration (same recording), when the player reports one.
            if best.is_none_or(|b| track.duration > 0.0 && gap(r) < gap(b)) {
                best = Some(r);
            }
        }
        best.and_then(|r| r["trackId"].as_i64()).map(|id| id.to_string())
    }

    /// The web player's developer token, read from its JavaScript bundle and kept for the session.
    fn token(&self, refresh: bool) -> Option<String> {
        if !refresh {
            if let Some(t) = util::lock(&self.developer_token).clone() {
                return Some(t);
            }
        }
        let get = |url: &str| http::get(url, &[], &[("User-Agent", SAFARI)]).map(|r| r.text());
        let page = get("https://music.apple.com/us/browse")?;
        let path = INDEX_JS.find(&page)?.as_str().to_string();
        let js = get(&format!("https://music.apple.com{path}"))?;
        let token = JWT.find(&js)?.as_str().to_string();
        *util::lock(&self.developer_token) = Some(token.clone());
        Some(token)
    }

    fn remember_miss(&self, id: &str) {
        let mut misses = util::lock(&self.misses);
        if misses.len() > 200 {
            misses.clear();
        }
        misses.insert(id.to_string(), util::now());
    }
}

fn fetch(song_id: &str, storefront: &str, developer: &str, user: &str) -> (Option<String>, u16) {
    let url = format!("{API}/{storefront}/songs/{song_id}/syllable-lyrics");
    let auth = format!("Bearer {developer}");
    let headers = [
        ("Authorization", auth.as_str()),
        ("media-user-token", user),
        ("Origin", "https://music.apple.com"),
        ("User-Agent", SAFARI),
    ];
    let Some(resp) = http::get(&url, &[], &headers) else { return (None, 0) };
    if resp.status != 200 {
        return (None, resp.status);
    }
    let Some(json) = resp.json() else { return (None, resp.status) };
    let attributes = &json["data"][0]["attributes"];
    if !attributes.is_object() {
        return (None, resp.status);
    }
    let ttml = attributes["ttml"].as_str().or_else(|| attributes["ttmlLocalizations"].as_str());
    (ttml.map(String::from), resp.status)
}
