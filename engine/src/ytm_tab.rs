//! Talks to the open YouTube Music page (tab or installed web app) through the browser's AppleScript.
//! Needs the browser's "Allow JavaScript from Apple Events"; every call returns nil when that's off.

use crate::models::TrackInfo;
use crate::{applescript, track_match, util};
use regex::Regex;
use std::sync::{LazyLock, Mutex};

const CHROMIUM: [(&str, &str); 4] = [
    ("com.google.Chrome", "Google Chrome"),
    ("com.brave.Browser", "Brave Browser"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("company.thebrowser.Browser", "Arc"),
];

/// One script at a time, like the serial queue it replaces.
static SERIAL: Mutex<()> = Mutex::new(());
static GOOGLE_SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=w\d+-h\d+").unwrap());

fn tab_loop(app: &str, exec: &str) -> String {
    format!(
        r#"tell application "{app}"
    repeat with w in windows
        repeat with t in tabs of w
            if (URL of t) contains "music.youtube.com" then return ({exec})
        end repeat
    end repeat
end tell
return """#
    )
}

/// Runs `js` (single quotes only) in the first music.youtube.com tab of the browser that's playing. Blocks.
pub fn run(js: &str, source: &str) -> Option<String> {
    let script = if let Some((prefix, app)) = CHROMIUM.iter().find(|(prefix, _)| source.starts_with(prefix)) {
        if !util::is_running(prefix) {
            return None;
        }
        tab_loop(app, &format!("execute t javascript \"{js}\""))
    } else if source.starts_with("com.apple.Safari") || source.starts_with("com.apple.WebKit") {
        if !util::is_running("com.apple.Safari") {
            return None;
        }
        tab_loop("Safari", &format!("do JavaScript \"{js}\" in t"))
    } else {
        return None;
    };
    let _serial = util::lock(&SERIAL);
    applescript::string(&script).filter(|s| !s.is_empty())
}

/// The page's own cover for the playing song, at full size (Google's image URLs take any size).
pub fn artwork_url(track: &TrackInfo) -> Option<String> {
    let js = "(function(){var m=navigator.mediaSession&&navigator.mediaSession.metadata;\
              if(!m||!m.artwork||!m.artwork.length)return '';return m.title+'\\\\n'+m.artwork[m.artwork.length-1].src;})()";
    let out = run(js, track.source.as_deref()?)?;
    let parts: Vec<&str> = out.split('\n').collect();
    if parts.len() != 2 || track_match::normalize(parts[0]) != track_match::normalize(&track.title) {
        return None;
    }
    Some(GOOGLE_SIZE.replace_all(parts[1], "=w1400-h1400").into_owned())
}
