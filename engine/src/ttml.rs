//! Apple's TTML lyrics: `<p begin end>` lines holding `<span begin end>` syllables (itunes:timing="Word"),
//! plain line text (timing "Line"), or no timing at all ("None"). Background-vocal spans (ttm:role="x-bg") are skipped.

use crate::models::{LyricLine, LyricWord, LyricsResult};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

static WHITESPACE_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

pub fn parse(ttml: &str) -> Option<LyricsResult> {
    let mut reader = Reader::from_str(ttml);
    let mut d = Delegate::default();
    // Character data between tags, with entity references resolved, delivered in one piece.
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                d.characters(&mut text);
                d.start(&local_name(&e), &attributes(&e));
            }
            Ok(Event::Empty(e)) => {
                d.characters(&mut text);
                let name = local_name(&e);
                d.start(&name, &attributes(&e));
                d.end(&name);
            }
            Ok(Event::End(e)) => {
                d.characters(&mut text);
                let qualified = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                d.end(qualified.rsplit(':').next().unwrap_or(&qualified));
            }
            Ok(Event::Text(t)) => text.push_str(&t.decode().ok()?),
            Ok(Event::CData(c)) => text.push_str(&c.decode().ok()?),
            Ok(Event::GeneralRef(r)) => {
                if let Ok(Some(ch)) = r.resolve_char_ref() {
                    text.push(ch);
                } else {
                    let name = r.decode().ok()?;
                    text.push_str(quick_xml::escape::resolve_predefined_entity(&name)?);
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            Ok(_) => {}
        }
    }
    if d.lines.is_empty() {
        return None;
    }
    if d.timing.as_deref().map(str::to_lowercase).as_deref() == Some("none") {
        let text = d.lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join("\n");
        return Some(LyricsResult::Plain { text });
    }
    let mut lines = d.lines;
    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(LyricsResult::Synced {
        lines: lines
            .into_iter()
            .enumerate()
            .map(|(i, (time, text, words))| LyricLine { id: i, time, text, words })
            .collect(),
    })
}

fn local_name(e: &BytesStart) -> String {
    let q = String::from_utf8_lossy(e.name().as_ref()).into_owned();
    q.rsplit(':').next().unwrap_or(&q).to_string()
}

/// Attributes keyed by their qualified name ("begin", "itunes:timing", "ttm:role").
fn attributes(e: &BytesStart) -> HashMap<String, String> {
    e.attributes()
        .flatten()
        .filter_map(|a| {
            let key = String::from_utf8_lossy(a.key.as_ref()).into_owned();
            let value = a.unescape_value().ok()?.into_owned();
            Some((key, value))
        })
        .collect()
}

#[derive(Default)]
struct Delegate {
    timing: Option<String>,
    lines: Vec<(f64, String, Vec<LyricWord>)>,
    in_line: bool,
    line_begin: f64,
    line_text: String,
    words: Vec<LyricWord>,
    /// Open spans: (timed, background).
    spans: Vec<(bool, bool)>,
}

impl Delegate {
    fn start(&mut self, name: &str, attrs: &HashMap<String, String>) {
        match name {
            "tt" => self.timing = attrs.get("itunes:timing").cloned(),
            "p" => {
                self.in_line = true;
                self.line_text.clear();
                self.words.clear();
                self.spans.clear();
                self.line_begin = attrs.get("begin").and_then(|s| time(s)).unwrap_or(0.0);
            }
            "span" if self.in_line => {
                let background = attrs.get("ttm:role").map(String::as_str) == Some("x-bg")
                    || self.spans.last().is_some_and(|s| s.1);
                let begin = attrs.get("begin").and_then(|s| time(s));
                let end = attrs.get("end").and_then(|s| time(s));
                let timed = !background && begin.is_some();
                if let (true, Some(begin)) = (timed, begin) {
                    self.words.push(LyricWord { start: begin, end: end.unwrap_or(begin), text: String::new() });
                }
                self.spans.push((timed, background));
            }
            _ => {}
        }
    }

    /// Takes the pending character data (if any) and applies it to the open line.
    fn characters(&mut self, pending: &mut String) {
        if pending.is_empty() {
            return;
        }
        let s = std::mem::take(pending);
        if !self.in_line || self.spans.last().is_some_and(|s| s.1) {
            return;
        }
        if self.spans.last().is_some_and(|s| s.0) && !self.words.is_empty() {
            self.words.last_mut().unwrap().text.push_str(&s);
        } else if s.chars().all(char::is_whitespace) && !self.words.is_empty() {
            let last = self.words.last_mut().unwrap();
            if !last.text.ends_with(' ') {
                last.text.push(' '); // gap between words
            }
            self.line_text.push(' ');
            return;
        }
        self.line_text.push_str(&s);
    }

    fn end(&mut self, name: &str) {
        match name {
            "span" if self.in_line => {
                self.spans.pop();
            }
            "p" => {
                self.in_line = false;
                if let Some(last) = self.words.last_mut() {
                    last.text = last.text.trim().to_string();
                }
                let joined = if self.words.is_empty() {
                    self.line_text.clone()
                } else {
                    self.words.iter().map(|w| w.text.as_str()).collect()
                };
                let text = WHITESPACE_RUN.replace_all(&joined, " ").trim().to_string();
                self.lines.push((self.line_begin, text, std::mem::take(&mut self.words)));
            }
            _ => {}
        }
    }
}

/// "1:02.345", "0:01:02.345", "62.345" or "62.345s" -> seconds.
pub fn time(s: &str) -> Option<f64> {
    let v = s.strip_suffix('s').unwrap_or(s);
    let mut total = 0.0;
    for part in v.split(':').filter(|p| !p.is_empty()) {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" xmlns:ttm="http://www.w3.org/ns/ttml#metadata" itunes:timing="Word"><body><div>
<p begin="10.5" end="12"><span begin="10.5" end="10.9">Hel</span><span begin="10.9" end="11.2">lo</span> <span begin="11.3" end="12">world</span><span ttm:role="x-bg"><span begin="11.5" end="11.9">(ooh)</span></span></p>
<p begin="1:02.000" end="1:03"><span begin="1:02.000" end="1:02.500">Rock</span> <span begin="1:02.5" end="1:03">&amp; roll</span></p>
<p begin="5" end="6"><span begin="5" end="6">Earlier</span></p>
</div></body></tt>"#;

    #[test]
    fn word_timing() {
        let Some(LyricsResult::Synced { lines }) = parse(WORD) else { panic!("expected synced") };
        assert_eq!(lines.len(), 3);
        assert_eq!((lines[0].id, lines[0].time, lines[0].text.as_str()), (0, 5.0, "Earlier"));
        let l = &lines[1];
        assert_eq!(l.time, 10.5);
        assert_eq!(l.text, "Hello world");
        let words: Vec<_> = l.words.iter().map(|w| (w.start, w.end, w.text.as_str())).collect();
        assert_eq!(words, vec![(10.5, 10.9, "Hel"), (10.9, 11.2, "lo "), (11.3, 12.0, "world")]);
        assert_eq!(lines[2].time, 62.0);
        assert_eq!(lines[2].text, "Rock & roll");
    }

    #[test]
    fn line_timing() {
        let ttml = r#"<tt xmlns:itunes="x" itunes:timing="Line"><body><div><p begin="00:01.000" end="00:02">First   line</p><p begin="3s">Second</p></div></body></tt>"#;
        let Some(LyricsResult::Synced { lines }) = parse(ttml) else { panic!("expected synced") };
        assert_eq!(lines[0].text, "First line");
        assert!(lines[0].words.is_empty());
        assert_eq!(lines[1].time, 3.0);
    }

    #[test]
    fn untimed_is_plain() {
        let ttml = r#"<tt xmlns:itunes="x" itunes:timing="None"><body><div><p>One</p><p>Two</p></div></body></tt>"#;
        assert_eq!(parse(ttml), Some(LyricsResult::Plain { text: "One\nTwo".into() }));
    }

    #[test]
    fn empty_or_broken() {
        assert_eq!(parse("<tt><body></body></tt>"), None);
        assert_eq!(parse("<tt><p>unclosed</tt>"), None);
    }

    #[test]
    fn times() {
        assert_eq!(time("1:02.5"), Some(62.5));
        assert_eq!(time("0:01:02.5"), Some(62.5));
        assert_eq!(time("62.5s"), Some(62.5));
        assert_eq!(time("abc"), None);
    }
}
