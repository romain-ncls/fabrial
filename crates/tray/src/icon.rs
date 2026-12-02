//! The icon: a tuning fork, drawn for each state.
//!
//! - **No mic:** grey, struck through. fabrial runs, but its mic is gone
//!   (the headset is off).
//! - **Ready:** grey. No app is listening.
//! - **In a call:** blue. An app listens, you're quiet.
//! - **Talking:** a light-blue outline; the fork brightens with the level
//!   fabrial sends, and rings: waves on each side, more as it gets louder.
//! - **Noise**, in any state: a badge of one to three bars, how much room
//!   noise fabrial takes out.
//! - **Aside:** an amber dot, the noise removal stepped aside.
//!
//! A panel shows an icon at its own size, on its own colour, and a picture
//! can't know either. So the shapes are mid-tones that read on dark and
//! light panels, and while talking a faint dark edge keeps the light-blue
//! outline visible on a light one. The panel reads the picture again at
//! each change, so the level comes in a few steps (`LEVELS`), not as a
//! continuous value.

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

/// The steps of the talking level.
pub const LEVELS: u8 = 6;

/// What the icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Look {
    pub state: State,
    /// Bars of room noise taken out: 0 (no badge) to 3.
    pub noise: u8,
    /// The noise removal stepped aside: the laptop is too slow for it.
    pub aside: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    NoMic,
    Ready,
    InCall,
    /// The level fabrial sends, 1 to `LEVELS`.
    Talking(u8),
}

/// The fork: two long prongs with round tips, close together, joined in a
/// small U on a long stem, in a 24×24 box. Wider apart, or on a shorter
/// stem, it reads as a letter U.
const FORK: &str = "M7.5 12V3A1.5 1.5 0 0 1 10.5 3V12A1.5 1.5 0 0 0 13.5 12V3\
    A1.5 1.5 0 0 1 16.5 3V12A4.5 4.5 0 0 1 13.1 16.36V21.6A1.1 1.1 0 0 1 10.9 21.6\
    V16.36A4.5 4.5 0 0 1 7.5 12Z";
/// The waves, close to the prongs, then farther.
const WAVES_NEAR: &str = "M5.2 4Q3.6 7 5.2 10M18.8 4Q20.4 7 18.8 10";
const WAVES_FAR: &str = "M2.6 3Q0.6 7 2.6 11M21.4 3Q23.4 7 21.4 11";

const GREY: &str = "#8692AC";
const BLUE: &str = "#6EA8FF";
const LIGHT_BLUE: &str = "#A8D4FF";
const BRIGHT: &str = "#7DB4FF";
const AMBER: &str = "#F2B544";
const BADGE: &str = "#0B1322";
const BAR_OFF: &str = "#34466E";
/// The faint dark edge under light strokes, for light panels.
const EDGE: &str = "#0C162C";

/// Up to this size, the icon is drawn for small sizes (`small_svg`).
pub const SMALL_UP_TO: u32 = 20;

/// The fork for small sizes, on a 16-pixel grid: a solid silhouette, bold,
/// its prongs 3 px wide with a 2 px gap between them, on whole pixels.
/// Drawn as the larger icon, the gap closes and the outline blurs into the
/// fill.
const SMALL_FORK: &str = "M4 8.5V2.5A1.5 1.5 0 0 1 7 2.5V8.5A1 1 0 0 0 9 8.5V2.5\
    A1.5 1.5 0 0 1 12 2.5V8.5A4 4 0 0 1 9 12.37V14.5A1 1 0 0 1 7 14.5V12.37A4 4 0 0 1 4 8.5Z";
const SMALL_NEAR: &str = "M2.3 3.2Q1.1 5.5 2.3 7.8M13.7 3.2Q14.9 5.5 13.7 7.8";
const SMALL_FAR: &str = "M0.6 2.2Q-0.8 5.5 0.6 8.8M15.4 2.2Q16.8 5.5 15.4 8.8";
/// Talking, from the quietest step to the loudest: blue to nearly white.
const SMALL_QUIET: (u8, u8, u8) = (0x6E, 0xA8, 0xFF);
const SMALL_LOUD: (u8, u8, u8) = (0xD2, 0xE9, 0xFF);

/// The icon as SVG, `size` pixels square.
pub fn svg(look: &Look, size: u32) -> String {
    if size <= SMALL_UP_TO {
        return small_svg(look, size);
    }
    // Lines stay about 1.6 px wide at panel sizes, finer on larger icons.
    let w = if size <= 24 { 1.6 } else { 1.35 };
    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 24 24">"#
    );
    let path = |s: &mut String, d: &str, attrs: &str| {
        s.push_str(&format!(r#"<path d="{d}" {attrs}/>"#));
    };
    match look.state {
        State::NoMic | State::Ready => {
            let attrs = format!(
                r#"fill="none" stroke="{GREY}" stroke-width="{w}" stroke-linejoin="round""#
            );
            path(&mut s, FORK, &attrs);
            if look.state == State::NoMic {
                let attrs = format!(
                    r#"stroke="{GREY}" stroke-width="{}" stroke-linecap="round""#,
                    w + 0.2
                );
                path(&mut s, "M3 3 21 21", &attrs);
            }
        }
        State::InCall => {
            let attrs = format!(
                r#"fill="{BLUE}" fill-opacity="0.16" stroke="{BLUE}" stroke-width="{w}" stroke-linejoin="round""#
            );
            path(&mut s, FORK, &attrs);
        }
        State::Talking(level) => {
            let level = f32::from(level.clamp(1, LEVELS)) / f32::from(LEVELS);
            let near = (level * 2.2).min(1.);
            let far = (level * 2.2 - 1.2).clamp(0., 1.);
            // The dark edges first, under everything.
            let edge = |s: &mut String, d: &str, width: f32, opacity: f32| {
                let attrs = format!(
                    r#"fill="none" stroke="{EDGE}" stroke-opacity="{opacity}" stroke-width="{width}" stroke-linejoin="round" stroke-linecap="round""#
                );
                path(s, d, &attrs);
            };
            edge(&mut s, FORK, w + 1.6, 0.55);
            edge(&mut s, WAVES_NEAR, w + 0.7, 0.3 * near);
            if far > 0. {
                edge(&mut s, WAVES_FAR, w + 0.7, 0.3 * far);
            }
            let attrs = format!(
                r#"fill="{BRIGHT}" fill-opacity="{}" stroke="{LIGHT_BLUE}" stroke-width="{w}" stroke-linejoin="round""#,
                0.2 + 0.8 * level
            );
            path(&mut s, FORK, &attrs);
            let wave = |s: &mut String, d: &str, opacity: f32| {
                let attrs = format!(
                    r#"fill="none" stroke="{LIGHT_BLUE}" stroke-opacity="{opacity}" stroke-width="{}" stroke-linecap="round""#,
                    w - 0.1
                );
                path(s, d, &attrs);
            };
            wave(&mut s, WAVES_NEAR, near);
            if far > 0. {
                wave(&mut s, WAVES_FAR, far);
            }
        }
    }
    if look.noise > 0 {
        s.push_str(&format!(
            r#"<rect x="14.6" y="14.6" width="9.4" height="9.4" rx="2.6" fill="{BADGE}"/>"#
        ));
        for (i, (y, h)) in [(19.6, 2.8), (17.8, 4.6), (16., 6.4)]
            .into_iter()
            .enumerate()
        {
            let fill = if (i as u8) < look.noise {
                BRIGHT
            } else {
                BAR_OFF
            };
            s.push_str(&format!(
                r#"<rect x="{}" y="{y}" width="2" height="{h}" rx="0.5" fill="{fill}"/>"#,
                16.1 + 2.7 * i as f32
            ));
        }
    }
    if look.aside {
        s.push_str(&format!(
            r#"<circle cx="20.6" cy="3.4" r="3.2" fill="{AMBER}" stroke="{BADGE}" stroke-width="1.2"/>"#
        ));
    }
    s.push_str("</svg>");
    s
}

/// The icon for small sizes (a 16 px panel's), on a 16-unit grid: a solid
/// fork, talking shown by its colour (lighter as it gets louder) and its
/// waves; the noise as bare bars in a corner; the amber dot.
fn small_svg(look: &Look, size: u32) -> String {
    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 16 16">"#
    );
    let path = |s: &mut String, d: &str, attrs: String| {
        s.push_str(&format!(r#"<path d="{d}" {attrs}/>"#));
    };
    let hex = |(r, g, b): (u8, u8, u8)| format!("#{r:02X}{g:02X}{b:02X}");
    match look.state {
        State::NoMic | State::Ready => {
            path(&mut s, SMALL_FORK, format!(r#"fill="{GREY}""#));
            if look.state == State::NoMic {
                path(
                    &mut s,
                    "M2 2 14 14",
                    format!(r#"stroke="{GREY}" stroke-width="1.5" stroke-linecap="round""#),
                );
            }
        }
        State::InCall => path(&mut s, SMALL_FORK, format!(r#"fill="{BLUE}""#)),
        State::Talking(level) => {
            let k = f32::from(level.clamp(1, LEVELS) - 1) / f32::from(LEVELS - 1);
            let mix =
                |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * k).round() as u8;
            let (q, l) = (SMALL_QUIET, SMALL_LOUD);
            let color = hex((mix(q.0, l.0), mix(q.1, l.1), mix(q.2, l.2)));
            // A faint dark edge, for light panels.
            path(
                &mut s,
                SMALL_FORK,
                format!(r#"fill="none" stroke="{EDGE}" stroke-opacity="0.8" stroke-width="1.5""#),
            );
            path(&mut s, SMALL_FORK, format!(r#"fill="{color}""#));
            let level = f32::from(level.clamp(1, LEVELS)) / f32::from(LEVELS);
            let near = (level * 2.2).min(1.);
            let far = (level * 2.2 - 1.2).clamp(0., 1.);
            for (d, opacity) in [(SMALL_NEAR, near), (SMALL_FAR, far)] {
                if opacity > 0. {
                    path(
                        &mut s,
                        d,
                        format!(
                            r#"fill="none" stroke="{color}" stroke-opacity="{opacity}" stroke-width="1.3" stroke-linecap="round""#
                        ),
                    );
                }
            }
        }
    }
    if look.noise > 0 {
        for (i, h) in [2., 3.5, 5.].into_iter().enumerate() {
            let fill = if (i as u8) < look.noise {
                BRIGHT
            } else {
                BAR_OFF
            };
            s.push_str(&format!(
                r#"<rect x="{}" y="{}" width="1.1" height="{h}" rx="0.3" fill="{fill}"/>"#,
                12.2 + 1.5 * i as f32,
                15.5 - h
            ));
        }
    }
    if look.aside {
        s.push_str(&format!(
            r#"<circle cx="13.5" cy="2.5" r="2.2" fill="{AMBER}"/>"#
        ));
    }
    s.push_str("</svg>");
    s
}

/// The icon, drawn `size` pixels square (premultiplied RGBA).
pub fn pixmap(look: &Look, size: u32) -> Result<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(&svg(look, size), &usvg::Options::default())
        .context("drawing the tray icon")?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("an empty tray icon")?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Ok(pixmap)
}

/// The icon as the tray protocol (StatusNotifierItem) wants it: ARGB32,
/// each pixel's bytes in that order, not premultiplied.
pub fn argb32(look: &Look, size: u32) -> Result<Vec<u8>> {
    let pixmap = pixmap(look, size)?;
    Ok(pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.alpha(), c.red(), c.green(), c.blue()]
        })
        .collect())
}

/// Every look, for tests and previews.
pub fn all_looks() -> Vec<Look> {
    let plain = |state| Look {
        state,
        noise: 0,
        aside: false,
    };
    let mut looks = vec![
        plain(State::NoMic),
        plain(State::Ready),
        plain(State::InCall),
    ];
    looks.extend((1..=LEVELS).map(|l| plain(State::Talking(l))));
    looks.extend((1..=3).map(|noise| Look {
        noise,
        ..plain(State::Talking(4))
    }));
    looks.push(Look {
        aside: true,
        ..plain(State::InCall)
    });
    looks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_look_draws_at_panel_sizes() {
        for look in all_looks() {
            for size in [16, 22, 24, 32, 48, 64] {
                let p = pixmap(&look, size).unwrap();
                assert!(
                    p.pixels().iter().any(|p| p.alpha() > 0),
                    "{look:?} at {size} px is empty"
                );
            }
        }
    }

    /// Talking louder brightens the fork.
    #[test]
    fn louder_is_brighter() {
        let light = |level| {
            let look = Look {
                state: State::Talking(level),
                noise: 0,
                aside: false,
            };
            pixmap(&look, 48)
                .unwrap()
                .pixels()
                .iter()
                .map(|p| u64::from(p.green()))
                .sum::<u64>()
        };
        for level in 1..LEVELS {
            assert!(light(level + 1) > light(level), "level {level}");
        }
    }

    /// Alpha first, then red, green, blue, not premultiplied: inside a prong
    /// of the loudest fork, the fill's colour, opaque. At 96 px: at panel
    /// sizes the outline covers the prongs.
    #[test]
    fn argb32_is_in_the_protocol_order() {
        let look = Look {
            state: State::Talking(LEVELS),
            noise: 0,
            aside: false,
        };
        let size = 96;
        let px = argb32(&look, size).unwrap();
        assert_eq!(px.len(), (size * size * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * size + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        assert_eq!(at(36, 32), [255, 0x7D, 0xB4, 0xFF]);
        // A corner, outside everything.
        assert_eq!(at(0, 95)[0], 0);
    }

    /// At 16 px the prongs sit on whole pixels, with the gap between them
    /// open: drawn as the larger icon, it closed.
    #[test]
    fn the_small_fork_keeps_its_gap() {
        let look = Look {
            state: State::Ready,
            noise: 0,
            aside: false,
        };
        let p = pixmap(&look, 16).unwrap();
        let alpha = |x: u32, y: u32| p.pixel(x, y).unwrap().alpha();
        for y in 3..8 {
            assert_eq!(alpha(5, y), 255, "left prong at {y}");
            assert_eq!(alpha(10, y), 255, "right prong at {y}");
            assert_eq!(alpha(7, y), 0, "gap at {y}");
            assert_eq!(alpha(8, y), 0, "gap at {y}");
        }
    }
}
