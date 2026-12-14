//! Loose but safe matching of catalog results to the playing track, and title cleaning for lyric lookups.

use crate::models::TrackInfo;
use regex::Regex;
use std::sync::LazyLock;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

static BRACKETED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*[\(\[][^\)\]]*[\)\]]").unwrap());

/// Lowercased letters and digits only, with bracketed extras like "(Remastered)" and diacritics dropped.
pub fn normalize(s: &str) -> String {
    BRACKETED
        .replace_all(s, "")
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// "Drake, Future & X feat. Y" -> "Drake"
pub fn lead_artist_name(s: &str) -> String {
    let first = s.split([',', '&']).next().unwrap_or(s);
    let first = first.split(" feat").next().unwrap_or(first);
    first.trim().to_string()
}

/// Edits like "(Slowed)" usually have their own cover, so they only match the same kind of edit.
const EDIT_WORDS: [&str; 6] = ["slowed", "sped up", "speed up", "reverb", "nightcore", "remix"];

pub fn matches(title: Option<&str>, artist: Option<&str>, track: &TrackInfo) -> bool {
    let (Some(title), Some(artist)) = (title, artist) else { return false };
    let want = normalize(&track.title);
    let got = normalize(title);
    let lead = normalize(&lead_artist_name(&track.artist));
    if lead.is_empty() || want.is_empty() || normalize(&lead_artist_name(artist)) != lead {
        return false;
    }
    let a = track.title.to_lowercase();
    let b = title.to_lowercase();
    if !EDIT_WORDS.iter().all(|w| a.contains(w) == b.contains(w)) {
        return false;
    }
    got == want
        || (got.chars().count().min(want.chars().count()) >= 4 && (got.contains(&want) || want.contains(&got)))
}

static TITLE_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*[\(\[][^\)\]]*\b(official|lyrics?|audio|video|visuali[sz]er|hd|hq|4k|mv|m/v|remaster(ed)?|explicit|feat\.?|ft\.?|featuring)\b[^\)\]]*[\)\]]",
    )
    .unwrap()
});
static TITLE_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*[-|]\s*(official\s+(music\s+)?(video|audio)|lyric video|lyrics|audio|visuali[sz]er)\s*$|\s+(feat\.?|ft\.?|featuring)\s.*$",
    )
    .unwrap()
});
static ARTIST_NOISE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*-\s*topic\s*$|\s*VEVO\s*$|\s+(feat\.?|ft\.?|featuring)\s.*$").unwrap());

fn strip(s: &str, regexes: &[&Regex]) -> String {
    let mut out = s.to_string();
    for re in regexes {
        out = re.replace_all(&out, "").into_owned();
    }
    let out = out.trim();
    if out.is_empty() { s.to_string() } else { out.to_string() }
}

/// "Song (Official Video)" -> "Song", "Song feat. X" -> "Song"
pub fn cleaned_title(s: &str) -> String {
    strip(s, &[&TITLE_NOISE, &TITLE_SUFFIX])
}

/// "Artist - Topic" -> "Artist", "ArtistVEVO" -> "Artist"
pub fn cleaned_artist(s: &str) -> String {
    strip(s, &[&ARTIST_NOISE])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str) -> TrackInfo {
        TrackInfo { title: title.into(), artist: artist.into(), ..Default::default() }
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize("Café del Mar (Remastered 2011)"), "cafedelmar");
        assert_eq!(normalize("Beyoncé"), "beyonce");
        assert_eq!(normalize("Don't Stop [Live]"), "dontstop");
        assert_eq!(normalize("東京"), "東京");
    }

    #[test]
    fn lead_artist() {
        assert_eq!(lead_artist_name("Drake, Future & X feat. Y"), "Drake");
        assert_eq!(lead_artist_name("Simon & Garfunkel"), "Simon");
        assert_eq!(lead_artist_name("Calvin Harris feat. Rihanna"), "Calvin Harris");
        assert_eq!(lead_artist_name("  Adele "), "Adele");
    }

    #[test]
    fn matching() {
        let t = track("Blinding Lights", "The Weeknd");
        assert!(matches(Some("Blinding Lights"), Some("The Weeknd"), &t));
        assert!(matches(Some("Blinding Lights (Remastered)"), Some("The Weeknd & Someone"), &t));
        assert!(!matches(Some("Blinding Lights"), Some("Someone Else"), &t));
        assert!(!matches(Some("Blinding Lights (Slowed)"), Some("The Weeknd"), &t));
        assert!(!matches(None, Some("The Weeknd"), &t));
        // Containment needs at least 4 normalized characters on the shorter side.
        assert!(matches(Some("Hello - Single Version"), Some("Adele"), &track("Hello", "Adele")));
        assert!(!matches(Some("Hi there"), Some("Adele"), &track("Hi", "Adele")));
        assert!(!matches(Some("x"), Some("y"), &track("", "y")));
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(cleaned_title("Song Name (Official Music Video)"), "Song Name");
        assert_eq!(cleaned_title("Song Name [Lyrics]"), "Song Name");
        assert_eq!(cleaned_title("Song Name - Official Audio"), "Song Name");
        assert_eq!(cleaned_title("Song Name feat. Other"), "Song Name");
        assert_eq!(cleaned_title("Song Name (Remastered 2009)"), "Song Name");
        assert_eq!(cleaned_title("Song Name (Live at Wembley)"), "Song Name (Live at Wembley)");
        assert_eq!(cleaned_title("(Official Video)"), "(Official Video)");
        assert_eq!(cleaned_title("Video Games"), "Video Games");
    }

    #[test]
    fn cleans_artists() {
        assert_eq!(cleaned_artist("Artist - Topic"), "Artist");
        assert_eq!(cleaned_artist("ArtistVEVO"), "Artist");
        assert_eq!(cleaned_artist("Artist feat. Someone"), "Artist");
        assert_eq!(cleaned_artist("Topic"), "Topic");
    }
}
