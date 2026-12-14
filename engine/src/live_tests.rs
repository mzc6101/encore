//! Live network checks against the real services (run on demand: `cargo test -- --ignored --nocapture`).
//! They use one well-known public track and no user data.

use crate::models::{LyricsResult, TrackInfo};

fn track() -> TrackInfo {
    TrackInfo {
        title: "Blinding Lights".into(),
        artist: "The Weeknd".into(),
        album: "After Hours".into(),
        duration: 200.0,
        artwork: None,
        source: None,
    }
}

fn scratch() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("encore-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore]
fn lrclib_finds_synced_lyrics() {
    let dir = scratch();
    let result = crate::lrclib::LrcLib::new(dir.clone()).lyrics(&track());
    let LyricsResult::Synced { lines } = &result else { panic!("{result:?}") };
    println!("lrclib: {} synced lines, first {:?}", lines.len(), lines.first().map(|l| (&l.text, l.time)));
    assert!(lines.len() > 10);
    let cached = std::fs::read_dir(&dir).unwrap().count();
    println!("lrclib cache files: {cached}");
    assert!(cached >= 1);
    // Second call is served from the cache.
    assert_eq!(crate::lrclib::LrcLib::new(dir).lyrics(&track()), result);
}

#[test]
#[ignore]
fn static_and_motion_artwork() {
    let url = crate::artwork::static_artwork_url(&track()).expect("static artwork url");
    println!("static artwork: {url}");
    let image = crate::artwork::download_image(&url).expect("image bytes");
    println!("downloaded {} bytes, width {}", image.len(), crate::util::image_width(&image));
    assert!(crate::util::image_width(&image) >= 1000);
    let motion = crate::artwork::MotionClient::default().motion_artwork(&track(), "us");
    println!("motion: {motion:?}");
}

#[test]
#[ignore]
fn apple_music_catalog_traits() {
    let am = crate::apple_music::AppleMusic::new(scratch());
    let traits = am.audio_traits(&track(), "us");
    println!("audio traits: {traits:?}");
    assert!(!traits.is_empty(), "developer token scrape or catalog lookup failed");
}
