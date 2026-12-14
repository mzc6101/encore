//! Encore only follows Apple Music, Spotify and YouTube Music. Browser audio counts only when the browser has a
//! YouTube Music tab open (checked once per track from its tab list), or it's the installed YouTube Music web app.

use crate::models::TrackInfo;
use crate::{applescript, util};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const APPS: [&str; 2] = ["com.apple.Music", "com.spotify.client"];
/// Chromium web-app id of music.youtube.com (same in Chrome, Edge, Brave).
const YOUTUBE_MUSIC_WEB_APP: &str = ".app.cinhimbnkkaeohfgghhklpknlkffjgod";
const BROWSERS: [(&str, &str); 5] = [
    ("com.google.Chrome", "Google Chrome"),
    ("com.brave.Browser", "Brave Browser"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("company.thebrowser.Browser", "Arc"),
    ("com.apple.Safari", "Safari"),
];

static SERIAL: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub struct SourceFilter {
    verdicts: HashMap<String, bool>,
    pending: HashSet<String>,
}

/// What `allows` needs done: a browser to ask whether it has a YouTube Music tab.
pub struct Check {
    pub track_id: String,
    pub browser: &'static str,
}

impl SourceFilter {
    /// Some(true): show it; Some(false): ignore it; None: still checking the browser (see the returned check).
    pub fn allows(&mut self, track: &TrackInfo) -> (Option<bool>, Option<Check>) {
        let Some(source) = track.source.as_deref() else { return (Some(false), None) };
        if APPS.contains(&source) || source.ends_with(YOUTUBE_MUSIC_WEB_APP) {
            return (Some(true), None);
        }
        let browser = if source.starts_with("com.apple.WebKit") {
            Some("Safari")
        } else {
            BROWSERS.iter().find(|(id, _)| *id == source).map(|(_, name)| *name)
        };
        let Some(browser) = browser else { return (Some(false), None) };
        let id = track.id();
        if let Some(&verdict) = self.verdicts.get(&id) {
            return (Some(verdict), None);
        }
        if self.pending.insert(id.clone()) {
            return (None, Some(Check { track_id: id, browser }));
        }
        (None, None)
    }

    pub fn record(&mut self, track_id: &str, is_youtube_music: bool) {
        self.pending.remove(track_id);
        if self.verdicts.len() >= 200 {
            self.verdicts.clear();
        }
        self.verdicts.insert(track_id.to_string(), is_youtube_music);
    }
}

/// Asks the browser whether any tab is on music.youtube.com. Blocks.
pub fn has_youtube_music_tab(browser: &str) -> bool {
    let script = format!(
        r#"tell application "{browser}"
    repeat with w in windows
        repeat with t in tabs of w
            if (URL of t) contains "music.youtube.com" then return true
        end repeat
    end repeat
end tell
return false"#
    );
    let _serial = util::lock(&SERIAL);
    applescript::boolean(&script).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(source: Option<&str>) -> TrackInfo {
        TrackInfo { title: "T".into(), source: source.map(String::from), ..Default::default() }
    }

    #[test]
    fn verdicts() {
        let mut f = SourceFilter::default();
        assert_eq!(f.allows(&track(Some("com.apple.Music"))).0, Some(true));
        assert_eq!(f.allows(&track(Some("com.google.Chrome.app.cinhimbnkkaeohfgghhklpknlkffjgod"))).0, Some(true));
        assert_eq!(f.allows(&track(Some("com.apple.podcasts"))).0, Some(false));
        assert_eq!(f.allows(&track(None)).0, Some(false));
        let (v, check) = f.allows(&track(Some("com.google.Chrome")));
        assert_eq!(v, None);
        assert_eq!(check.unwrap().browser, "Google Chrome");
        // Asked once per track while the check is pending.
        assert!(f.allows(&track(Some("com.google.Chrome"))).1.is_none());
        f.record(&track(None).id(), true);
        assert_eq!(f.allows(&track(Some("com.google.Chrome"))).0, Some(true));
        assert_eq!(f.allows(&track(Some("com.apple.WebKit.GPU"))).0, Some(true));
    }
}
