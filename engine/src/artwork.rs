//! Artwork lookups against public catalogs (no account): Apple Music motion covers and sharp static covers.

use crate::models::TrackInfo;
use crate::{http, track_match, util};
use regex::Regex;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

static M3U8: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https://[^"\s]+\.m3u8"#).unwrap());
static APPLE_SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\d+x\d+bb").unwrap());

const PAGE_UA: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Safari/605.1.15";

/// Apple Music animated cover art without a token: find the song's album with the public iTunes Search API,
/// then read the motion video link from the album's public music.apple.com page. Cached per album, misses included.
#[derive(Default)]
pub struct MotionClient {
    cache: Mutex<HashMap<String, Option<String>>>,
}

impl MotionClient {
    /// HLS master playlist URL of the album's square motion artwork.
    pub fn motion_artwork(&self, track: &TrackInfo, storefront: &str) -> Option<String> {
        let album = album_page(track, storefront)?;
        if let Some(hit) = util::lock(&self.cache).get(&album) {
            return hit.clone();
        }
        let video = square_video(&album);
        let mut cache = util::lock(&self.cache);
        if cache.len() >= 100 {
            cache.clear(); // a few bytes each, but never unbounded
        }
        cache.insert(album, video.clone());
        video
    }
}

/// The album page of the first search hit whose title and lead artist both match, so we never animate the wrong cover.
fn album_page(track: &TrackInfo, storefront: &str) -> Option<String> {
    let term = format!("{} {}", track.title, track.artist);
    let query = [("term", term.as_str()), ("entity", "song"), ("limit", "8"), ("country", storefront)];
    http::json_results("https://itunes.apple.com/search", &query, "results")
        .iter()
        .find(|r| track_match::matches(r["trackName"].as_str(), r["artistName"].as_str(), track))
        .and_then(|r| r["collectionViewUrl"].as_str().map(String::from))
}

/// First HLS playlist after "motionDetailSquare" in the page's embedded data.
fn square_video(page: &str) -> Option<String> {
    let html = http::get(page, &[], &[("User-Agent", PAGE_UA)])?.text();
    let start = html.find("\"motionDetailSquare\"")? + "\"motionDetailSquare\"".len();
    let tail = util::prefix_chars(&html[start..], 4000).replace("\\u002F", "/");
    M3U8.find(&tail).map(|m| m.as_str().to_string())
}

/// Sharp static cover when the player only gives a thumbnail (YouTube Music sends 120 px): Apple's catalog first
/// (2000 px), then Deezer's (1400 px). Both are public, no account. The hit must match title and lead artist.
pub fn static_artwork_url(track: &TrackInfo) -> Option<String> {
    let lead = track_match::lead_artist_name(&track.artist);
    let term = format!("{} {}", track.title, lead);
    let apple = http::json_results(
        "https://itunes.apple.com/search",
        &[("term", term.as_str()), ("entity", "song"), ("limit", "8")],
        "results",
    );
    if let Some(hit) = apple.iter().find(|r| track_match::matches(r["trackName"].as_str(), r["artistName"].as_str(), track)) {
        if let Some(s) = hit["artworkUrl100"].as_str() {
            return Some(APPLE_SIZE.replace_all(s, "/2000x2000bb").into_owned());
        }
    }
    let q = format!("{} {}", lead, track.title);
    let deezer = http::json_results("https://api.deezer.com/search", &[("q", q.as_str()), ("limit", "5")], "data");
    let hit = deezer
        .iter()
        .find(|r| track_match::matches(r["title"].as_str(), r["artist"]["name"].as_str(), track))?;
    hit["album"]["cover_xl"].as_str().map(|s| s.replace("1000x1000", "1400x1400"))
}

/// Downloads an image; nil unless the bytes decode as one.
pub fn download_image(url: &str) -> Option<Vec<u8>> {
    let resp = http::get(url, &[], &[])?;
    (resp.status < 400 && util::is_image(&resp.body)).then_some(resp.body)
}
