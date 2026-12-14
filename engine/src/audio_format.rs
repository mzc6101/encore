//! Audio format badge text ("Lossless", "Hi-Res Lossless", "Dolby Atmos"); nothing for plain AAC.
//! Only Music exposes this, via AppleScript; other sources return nil.

use crate::apple_music::AppleMusic;
use crate::models::TrackInfo;
use crate::{applescript, util};
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

/// Blocks (AppleScript, then a catalog lookup).
pub fn current(track: &TrackInfo, catalog: &AppleMusic, storefront: &str) -> Option<String> {
    if track.source.as_deref() != Some("com.apple.Music") || !util::is_running("com.apple.Music") {
        return None;
    }
    let script = r#"tell application "Music" to tell current track to return (kind as text) & "|" & (bit rate as text) & "|" & (sample rate as text)"#;
    let raw = {
        let _serial = util::lock(&SERIAL);
        applescript::string(script)?
    };
    let parts: Vec<&str> = raw.split('|').collect();
    if parts.len() != 3 {
        return None;
    }
    let kind = parts[0].to_lowercase();
    let sample_rate: i64 = parts[2].parse().unwrap_or(0);
    // Music doesn't script the playing format, but with its default "Automatic" setting it plays Atmos whenever
    // the song has an Atmos version and the output supports it (Mac speakers, AirPods), so use the catalog's traits.
    if catalog.audio_traits(track, storefront).iter().any(|t| t == "atmos") {
        return Some("Dolby Atmos".into());
    }
    if kind.contains("lossless") || kind.contains("alac") {
        return Some(if sample_rate > 48000 { "Hi-Res Lossless" } else { "Lossless" }.into());
    }
    None // plain AAC: no badge
}
