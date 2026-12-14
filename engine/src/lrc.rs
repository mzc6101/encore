//! LRC lyrics: line timestamps, an `[offset:ms]` tag, and enhanced-LRC `<mm:ss.xx>` word tags.

use crate::models::{LyricLine, LyricWord};

fn is_newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Parses LRC text into time-sorted lines. Supports several timestamps per line, `[mm:ss]`,
/// `[mm:ss.xx]`, `[mm:ss.xxx]` and `[offset:ms]`; metadata tags such as `[ar:...]` are ignored.
pub fn parse(lrc: &str) -> Vec<LyricLine> {
    let mut offset = 0.0;
    let mut entries: Vec<(f64, String, Vec<(f64, String)>)> = Vec::new();

    for raw in lrc.split(is_newline).filter(|l| !l.is_empty()) {
        let mut rest = raw;
        let mut times = Vec::new();
        while rest.starts_with('[') {
            let Some(close) = rest.find(']') else { break };
            let tag = &rest[1..close];
            rest = &rest[close + 1..];
            if let Some(t) = timestamp(tag) {
                times.push(t);
            } else if tag.to_lowercase().starts_with("offset:") {
                let value: String = tag.chars().skip(7).collect();
                if let Ok(ms) = value.trim().parse::<f64>() {
                    offset = ms / 1000.0;
                }
            }
        }
        if times.is_empty() {
            continue;
        }
        let words = word_tags(rest);
        let text = if words.is_empty() { rest.to_string() } else { words.iter().map(|w| w.1.as_str()).collect() };
        let text = text.trim().to_string();
        for t in times {
            entries.push((t, text.clone(), words.clone()));
        }
    }

    entries.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let leading_empty = entries.iter().take_while(|e| e.1.is_empty()).count();
    entries.drain(..leading_empty);

    let count = entries.len();
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let next = if i + 1 < count { entries[i + 1].0 } else { e.0 + 5.0 };
            let mut words: Vec<LyricWord> = Vec::new();
            for (j, w) in e.2.iter().enumerate() {
                if w.1.is_empty() {
                    continue;
                }
                let end = if j + 1 < e.2.len() { e.2[j + 1].0 } else { next.min(w.0 + 1.5) };
                words.push(LyricWord { start: (w.0 - offset).max(0.0), end: (end - offset).max(0.0), text: w.1.clone() });
            }
            if let Some(last) = words.last_mut() {
                last.text = last.text.trim().to_string();
            }
            LyricLine { id: i, time: (e.0 - offset).max(0.0), text: e.1.clone(), words }
        })
        .collect()
}

/// Enhanced LRC: "<00:12.30>Hel<00:12.55>lo <00:12.90>world" -> timed pieces; empty when there are no word tags.
fn word_tags(s: &str) -> Vec<(f64, String)> {
    if !s.contains('<') {
        return Vec::new();
    }
    let mut out: Vec<(f64, String)> = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>').map(|c| open + c) else { break };
        if let Some(last) = out.last_mut() {
            last.1.push_str(&rest[..open]);
        }
        let Some(t) = timestamp(&rest[open + 1..close]) else { return Vec::new() };
        out.push((t, String::new()));
        rest = &rest[close + 1..];
    }
    if let Some(last) = out.last_mut() {
        last.1.push_str(rest);
    }
    out
}

/// "mm:ss", "mm:ss.xx", "mm:ss.xxx" -> seconds; nil for non-time tags.
fn timestamp(tag: &str) -> Option<f64> {
    let mut parts = tag.split(':');
    let (m, s) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let m: i64 = m.parse().ok()?;
    let s: f64 = s.parse().ok()?;
    if !(s >= 0.0) {
        return None;
    }
    Some(m as f64 * 60.0 + s)
}

/// Index of the last line whose time <= t, or nil before the first line. Requires time-sorted lines.
pub fn active_index(lines: &[LyricLine], t: f64) -> Option<usize> {
    let (mut lo, mut hi) = (0, lines.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if lines[mid].time <= t {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_lines_and_metadata() {
        let lines = parse("[ar:Someone]\n[ti:Song]\n[00:01.00]First\r\n[00:03.50]Second\n[01:02.123]Third");
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].id, lines[0].time, lines[0].text.as_str()), (0, 1.0, "First"));
        assert_eq!(lines[1].time, 3.5);
        assert!((lines[2].time - 62.123).abs() < 1e-9);
        assert!(lines.iter().all(|l| l.words.is_empty()));
    }

    #[test]
    fn several_timestamps_sorted_and_leading_blanks_dropped() {
        let lines = parse("[00:00.00]\n[00:10.00][00:02.00]Chorus\n[00:05.00]Verse\n[00:07.00]");
        let got: Vec<_> = lines.iter().map(|l| (l.time, l.text.as_str())).collect();
        assert_eq!(got, vec![(2.0, "Chorus"), (5.0, "Verse"), (7.0, ""), (10.0, "Chorus")]);
        assert_eq!(lines.iter().map(|l| l.id).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn offset_shifts_every_line() {
        let lines = parse("[00:01.00]A\n[offset:500]\n[00:02.00]B");
        assert_eq!(lines[0].time, 0.5);
        assert_eq!(lines[1].time, 1.5);
    }

    #[test]
    fn word_tags() {
        let lines = parse("[00:12.00]<00:12.30>Hel<00:12.55>lo <00:12.90>world \n[00:20.00]Next");
        let l = &lines[0];
        assert_eq!(l.text, "Hello world");
        let words: Vec<_> = l.words.iter().map(|w| (w.start, w.end, w.text.as_str())).collect();
        assert_eq!(words, vec![(12.3, 12.55, "Hel"), (12.55, 12.9, "lo "), (12.9, 12.9 + 1.5, "world")]);
    }

    #[test]
    fn last_word_ends_at_next_line_when_sooner() {
        let lines = parse("[00:01.00]<00:01.00>Hi\n[00:01.50]There");
        assert_eq!(lines[0].words[0].end, 1.5);
    }

    #[test]
    fn bad_word_tag_falls_back_to_plain_text() {
        let lines = parse("[00:01.00]a <b> c");
        assert_eq!(lines[0].text, "a <b> c");
        assert!(lines[0].words.is_empty());
    }

    #[test]
    fn non_ascii_text() {
        let lines = parse("[00:01.00]  こんにちは 世界  \n[00:02.00]Ça va");
        assert_eq!(lines[0].text, "こんにちは 世界");
        assert_eq!(lines[1].text, "Ça va");
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp("01:02"), Some(62.0));
        assert_eq!(timestamp("00:05.5"), Some(5.5));
        assert_eq!(timestamp("ar:Someone"), None);
        assert_eq!(timestamp("1:2:3"), None);
        assert_eq!(timestamp("00:-1"), None);
    }

    #[test]
    fn active_line() {
        let lines = parse("[00:01.00]A\n[00:03.00]B\n[00:05.00]C");
        assert_eq!(active_index(&lines, 0.5), None);
        assert_eq!(active_index(&lines, 1.0), Some(0));
        assert_eq!(active_index(&lines, 4.0), Some(1));
        assert_eq!(active_index(&lines, 100.0), Some(2));
        assert_eq!(active_index(&[], 1.0), None);
    }
}
