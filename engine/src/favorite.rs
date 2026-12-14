//! Favourite / like for the current track, where the player allows it: Music's favourite, or the like
//! button of a YouTube Music tab (needs "Allow JavaScript from Apple Events" in the browser). nil = not reachable.

use crate::models::TrackInfo;
use crate::{applescript, util, ytm_tab};
use std::sync::Mutex;

static SERIAL: Mutex<()> = Mutex::new(());

/// Reads, or flips and then reads, the favourite state. Blocks.
pub fn run(track: &TrackInfo, toggle: bool) -> Option<bool> {
    let source = track.source.as_deref()?;
    let out = if source == "com.apple.Music" {
        if !util::is_running(source) {
            return None;
        }
        let read = r#"tell application "Music" to return (favorited of current track) as text"#;
        let script = if toggle {
            format!("tell application \"Music\" to set favorited of current track to not (favorited of current track)\n{read}")
        } else {
            read.to_string()
        };
        let _serial = util::lock(&SERIAL);
        applescript::string(&script)
    } else {
        // Like-button state lives on the player bar; clicking it flips LIKE <-> INDIFFERENT.
        let js = format!(
            "(function(){{var r=document.querySelector('ytmusic-player-bar ytmusic-like-button-renderer');if(!r)return 'none';\
             var s=r.getAttribute('like-status');if({toggle}){{var b=r.querySelector('#button-shape-like button')||r.querySelector('.like');\
             if(!b)return 'none';b.click();return s==='LIKE'?'INDIFFERENT':'LIKE';}}return s;}})()"
        );
        ytm_tab::run(&js, source)
    };
    match out.as_deref() {
        Some("true" | "LIKE") => Some(true),
        Some("false" | "INDIFFERENT" | "DISLIKE") => Some(false),
        _ => None,
    }
}
