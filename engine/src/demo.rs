//! ENCORE_DEMO=1: a made-up track with generated cover art and original lyrics, for screenshots with no personal or
//! third-party content. ENCORE_DEMO_NOLYRICS=1 shows the no-lyrics layout.

use crate::models::{LyricLine, LyricsResult, Snapshot, TrackInfo};
use crate::util;
use std::sync::Arc;

pub fn enabled() -> bool {
    util::env_set("ENCORE_DEMO")
}

pub fn snapshot() -> Snapshot {
    let track = TrackInfo {
        title: "Night Swim".into(),
        artist: "Encore Demo".into(),
        album: "Demo".into(),
        duration: 214.0,
        artwork: artwork().map(Arc::new),
        source: None,
    };
    Snapshot { track: Some(track), playing: true, elapsed: 64.0, timestamp: util::now() }
}

pub fn lyrics() -> LyricsResult {
    if util::env_set("ENCORE_DEMO_NOLYRICS") {
        return LyricsResult::None;
    }
    const LINES: [&str; 12] = [
        "City lights are fading slow",
        "Every window glowing gold",
        "We were running through the rain",
        "Calling out each other's names",
        "Hold the moment, let it stay",
        "Turn the radio up again",
        "All the streets are open wide",
        "Nothing left to hide tonight",
        "Underneath the silver sky",
        "We could stay up, you and I",
        "Every echo sounds like home",
        "Never have to walk alone",
    ];
    LyricsResult::Synced {
        lines: (0..72)
            .map(|i| LyricLine { id: i, time: i as f64 * 3.0, text: LINES[i % LINES.len()].into(), words: Vec::new() })
            .collect(),
    }
}

/// Abstract cover drawn on the fly: dusk gradient with soft glowing orbs, as a PNG.
fn artwork() -> Option<Vec<u8>> {
    const SIZE: usize = 1400;
    let s = SIZE as f64;
    // Sky, top to bottom.
    let stops = [(0.0, [0.06, 0.05, 0.22]), (0.6, [0.55, 0.12, 0.45]), (1.0, [0.98, 0.52, 0.32])];
    // (x, y from the bottom, radius, rgb, alpha), drawn in order over the sky.
    let glows = [
        (0.3, 0.32, 0.34, [1.0, 0.78, 0.4], 0.9),
        (0.72, 0.62, 0.26, [0.35, 0.85, 1.0], 0.6),
        (0.58, 0.18, 0.18, [1.0, 0.4, 0.6], 0.55),
    ];
    let mut rgb = vec![0u8; SIZE * SIZE * 3];
    for row in 0..SIZE {
        let t = row as f64 / s;
        let (a, b) = if t < stops[1].0 { (stops[0], stops[1]) } else { (stops[1], stops[2]) };
        let f = (t - a.0) / (b.0 - a.0);
        let sky: [f64; 3] = std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * f);
        let y = s - row as f64; // distance from the bottom, as Core Graphics draws
        for col in 0..SIZE {
            let mut px = sky;
            for (gx, gy, r, color, alpha) in glows {
                let d = ((col as f64 - gx * s).powi(2) + (y - gy * s).powi(2)).sqrt() / (r * s);
                if d < 1.0 {
                    let a = alpha * (1.0 - d);
                    for c in 0..3 {
                        px[c] = color[c] * a + px[c] * (1.0 - a);
                    }
                }
            }
            let i = (row * SIZE + col) * 3;
            for c in 0..3 {
                rgb[i + c] = (px[c].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, SIZE as u32, SIZE as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    writer.finish().ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn artwork_is_a_1400px_image() {
        let png = super::artwork().unwrap();
        assert_eq!(crate::util::image_width(&png), 1400);
    }
}
