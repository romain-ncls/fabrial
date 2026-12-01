//! The popup a click on the tray icon opens (see docs/roadmap.md).
//!
//! On Wayland it's a layer-shell surface: the compositor puts it by the
//! screen's corner, over every window, the way panels show their own
//! popups. Where the compositor can't (GNOME), it's a small ordinary
//! window. Esc, or a click elsewhere, closes it.
//!
//! A layer surface isn't told when a click lands elsewhere, and Hyprland
//! doesn't give it the keyboard when it appears. So, as panels do for
//! their menus:
//! - the popup takes the keyboard while it's open (Esc closes it);
//! - under it, an invisible surface covers each screen, panels included,
//!   and a click on it closes the popup. A second click on the tray icon
//!   lands there too, so the icon toggles the popup.

use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::layer_shell::{
    Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
};
use gpui::{
    App, Bounds, Context, FocusHandle, Hsla, KeyDownEvent, MouseButton, PathBuilder, Pixels, Point,
    Render, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas,
    div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};

/// The popup's size, in logical pixels.
const WIDTH: f32 = 380.;
const HEIGHT: f32 = 560.;
/// Its distance from the screen's edges (and from panels, which the
/// compositor keeps it clear of).
const MARGIN: f32 = 8.;

pub struct Options {
    /// Close by itself after this long. For tests.
    pub close_after: Option<Duration>,
}

/// Opens the popup and returns when it closes.
pub fn run(opts: Options) -> Result<()> {
    gpui_platform::application().run(move |cx: &mut App| {
        let close_after = opts.close_after;
        let build = move |window: &mut Window, cx: &mut App| {
            cx.new(|cx| Popup::new(window, cx, close_after))
        };
        // The catchers, on the layer under the popup's, then the popup.
        let mut catchers = Ok(());
        for display in cx.displays() {
            let opened = cx.open_window(catcher(display.bounds(), display.id()), |_, cx| {
                cx.new(|_| Catcher)
            });
            if let Err(e) = opened {
                catchers = Err(e);
                break;
            }
        }
        let opened = match catchers {
            Ok(()) => cx.open_window(layer_shell(), build.clone()).map(|_| ()),
            Err(e) => Err(e),
        };
        if let Err(e) = opened {
            let result = match e.downcast_ref::<LayerShellNotSupportedError>() {
                Some(_) => cx.open_window(ordinary_window(), build).map(|_| ()),
                None => Err(e),
            };
            if let Err(e) = result {
                eprintln!("fabrial: can't open the popup: {e:#}");
                cx.quit();
            }
        }
    });
    Ok(())
}

fn bounds(size: gpui::Size<Pixels>) -> Option<WindowBounds> {
    Some(WindowBounds::Windowed(Bounds {
        origin: point(px(0.), px(0.)),
        size,
    }))
}

fn layer_shell() -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: bounds(size(px(WIDTH), px(HEIGHT))),
        app_id: Some("fabrial".into()),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "fabrial".into(),
            layer: Layer::Overlay,
            anchor: Anchor::BOTTOM | Anchor::RIGHT,
            margin: Some((px(0.), px(MARGIN), px(MARGIN), px(0.))),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The invisible surface over a whole screen that catches clicks outside
/// the popup. Under the popup's layer, over everything else.
fn catcher(screen: Bounds<Pixels>, display: gpui::DisplayId) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: bounds(screen.size),
        display_id: Some(display),
        app_id: Some("fabrial".into()),
        window_background: WindowBackgroundAppearance::Transparent,
        focus: false,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "fabrial-dismiss".into(),
            layer: Layer::Top,
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            // Over the panels too, rather than beside them.
            exclusive_zone: Some(px(-1.)),
            keyboard_interactivity: KeyboardInteractivity::None,
            ..Default::default()
        }),
        ..Default::default()
    }
}

struct Catcher;

impl Render for Catcher {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("catcher")
            .size_full()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.quit())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.quit())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.quit())
    }
}

fn ordinary_window() -> WindowOptions {
    WindowOptions {
        window_bounds: bounds(size(px(WIDTH), px(HEIGHT))),
        app_id: Some("fabrial".into()),
        is_resizable: false,
        ..Default::default()
    }
}

struct Popup {
    start: Instant,
    close_after: Option<Duration>,
    focus: FocusHandle,
}

impl Popup {
    fn new(window: &mut Window, cx: &mut Context<Self>, close_after: Option<Duration>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            start: Instant::now(),
            close_after,
            focus,
        }
    }
}

mod color {
    pub const BG: u32 = 0x0D1526;
    pub const CARD: u32 = 0x121D33;
    pub const TABS: u32 = 0x0A1120;
    pub const TAB_ON: u32 = 0x1C2C4F;
    pub const TEXT: u32 = 0xE8EEFF;
    pub const MUTED: u32 = 0xA3B1D1;
    pub const MIC: u32 = 0x7183AE;
    pub const SENT: u32 = 0x7DB4FF;
    pub const FORK: u32 = 0x6EA8FF;
    /// Borders: 0x7DA5FF at about 10 to 16%.
    pub const LINE: u32 = 0x7DA5FF1A;
    pub const EDGE: u32 = 0x7DA5FF29;
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.start.elapsed();
        if self.close_after.is_some_and(|after| t >= after) {
            cx.quit();
        }
        window.request_animation_frame();
        let t = t.as_secs_f32();

        div()
            .id("popup")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.quit();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(color::BG))
            .border_1()
            .border_color(rgba(color::EDGE))
            .rounded(px(16.))
            .text_color(rgb(color::TEXT))
            .text_size(px(13.))
            .child(header())
            .child(tabs())
            .child(spectrum(t))
    }
}

fn header() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .pt(px(16.))
        .pb(px(12.))
        .child(
            div()
                .size(px(40.))
                .rounded(px(12.))
                .bg(rgb(0x15223D))
                .child(
                    canvas(
                        |_, _, _| (),
                        |bounds, (), window, _| {
                            let fork = fork(bounds, 26.);
                            window.paint_path(fork.0, rgba(0x4D8DFF29));
                            window.paint_path(fork.1, rgb(color::FORK));
                        },
                    )
                    .size_full(),
                ),
        )
        .child(
            div()
                .text_size(px(18.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("fabrial"),
        )
}

fn tabs() -> impl IntoElement {
    let tab = |label: &'static str, on: bool| {
        let t = div()
            .flex_1()
            .h(px(34.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .child(label);
        match on {
            true => t
                .bg(rgb(color::TAB_ON))
                .font_weight(gpui::FontWeight::SEMIBOLD),
            false => t.text_color(rgb(color::MUTED)),
        }
    };
    div()
        .mx(px(16.))
        .p(px(4.))
        .flex()
        .gap(px(4.))
        .rounded(px(11.))
        .bg(rgb(color::TABS))
        .border_1()
        .border_color(rgba(color::LINE))
        .child(tab("Live", true))
        .child(tab("Chain", false))
        .child(tab("Settings", false))
}

fn spectrum(t: f32) -> impl IntoElement {
    div()
        .mx(px(16.))
        .mt(px(12.))
        .p(px(12.))
        .rounded(px(12.))
        .bg(rgb(color::CARD))
        .border_1()
        .border_color(rgba(color::LINE))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(color::MUTED))
                .child("SPECTRUM"),
        )
        .child(
            canvas(
                move |_, _, _| (),
                move |bounds, (), window, _| {
                    let (mic, sent) = fake_spectrum(t);
                    for (levels, color, width) in [(mic, color::MIC, 1.5), (sent, color::SENT, 2.)]
                    {
                        let points = to_points(&levels, bounds);
                        if let Ok(area) = area(&points, bounds) {
                            let top = Hsla::from(rgb(color)).opacity(0.3);
                            let bottom = Hsla::from(rgb(color)).opacity(0.);
                            window.paint_path(
                                area,
                                linear_gradient(
                                    180.,
                                    linear_color_stop(top, 0.),
                                    linear_color_stop(bottom, 1.),
                                ),
                            );
                        }
                        if let Ok(line) = line(&points, width) {
                            window.paint_path(line, rgb(color));
                        }
                    }
                },
            )
            .w_full()
            .h(px(140.)),
        )
}

/// A stand-in until the service sends real levels: a voice that talks
/// and pauses, over a room's noise. dB per band, 60 Hz to 8 kHz.
fn fake_spectrum(t: f32) -> (Vec<f32>, Vec<f32>) {
    let cyc = (t * 0.06 / 0.07) % 6.4;
    let talking = cyc < 2.3 || (cyc > 3.1 && cyc < 5.0);
    let s = t;
    let syl = 0.25 + 0.75 * ((s * 6.1).sin() * (s * 1.7).cos()).abs().powf(0.6);
    let env = if talking { syl } else { 0. };
    let g = |f: f32, fc: f32, bw: f32, gain: f32| gain * (-((f / fc).log2() / bw).powi(2)).exp();
    let n = 46;
    let (mut mic, mut sent) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let f = 60. * (8000f32 / 60.).powf(i as f32 / (n - 1) as f32);
        let jit = 1.6 * (s * 3.1 + i as f32 * 1.7).sin() + (s * 5.3 + i as f32 * 0.6).sin();
        let noise = -62. - 2.2 * (f / 100.).log2() + jit + g(f, 115., 0.25, 7.);
        let voice = if env > 0. {
            -60. + g(f, 220., 0.9, 30.)
                + g(f, 700., 0.6, 22.)
                + g(f, 1300., 0.5, 16.)
                + g(f, 2600., 0.5, 12.)
                - if f > 4000. {
                    (f / 4000.).log2() * 14.
                } else {
                    0.
                }
                + 10. * env.log10()
                + jit * 0.6
        } else {
            -130.
        };
        let raw = 10. * (10f32.powf(noise / 10.) + 10f32.powf(voice / 10.)).log10();
        mic.push(raw);
        sent.push(match env > 0. {
            true => (voice + 9.).min(-14.),
            false => -130.,
        });
    }
    (mic, sent)
}

/// dB (−90 to −10) to points across `bounds`.
fn to_points(levels: &[f32], bounds: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    let (w, h) = (bounds.size.width, bounds.size.height);
    let last = (levels.len() - 1) as f32;
    levels
        .iter()
        .enumerate()
        .map(|(i, &db)| {
            let y = ((db + 90.) / 80.).clamp(0., 1.);
            point(
                bounds.origin.x + w * (i as f32 / last),
                bounds.origin.y + h * (1. - y) - px(1.),
            )
        })
        .collect()
}

/// A smooth curve through the points (Catmull-Rom, as cubic Béziers).
fn curve(b: &mut PathBuilder, p: &[Point<Pixels>]) {
    b.move_to(p[0]);
    for i in 0..p.len() - 1 {
        let p0 = p[i.saturating_sub(1)];
        let (p1, p2) = (p[i], p[i + 1]);
        let p3 = p[(i + 2).min(p.len() - 1)];
        let c1 = point(p1.x + (p2.x - p0.x) / 6., p1.y + (p2.y - p0.y) / 6.);
        let c2 = point(p2.x - (p3.x - p1.x) / 6., p2.y - (p3.y - p1.y) / 6.);
        b.cubic_bezier_to(p2, c1, c2);
    }
}

fn line(p: &[Point<Pixels>], width: f32) -> Result<gpui::Path> {
    let mut b = PathBuilder::stroke(px(width));
    curve(&mut b, p);
    Ok(b.build()?)
}

fn area(p: &[Point<Pixels>], bounds: Bounds<Pixels>) -> Result<gpui::Path> {
    let mut b = PathBuilder::fill();
    curve(&mut b, p);
    b.line_to(bounds.bottom_right());
    b.line_to(bounds.bottom_left());
    b.close();
    Ok(b.build()?)
}

/// The tuning fork, `side` pixels square, centred in `bounds`: its fill
/// and its outline. The same shape as the tray icon's (fabrial-tray).
fn fork(bounds: Bounds<Pixels>, side: f32) -> (gpui::Path, gpui::Path) {
    let k = side / 24.;
    let o = bounds.center() - point(px(side / 2.), px(side / 2.));
    let at = |x: f32, y: f32| point(o.x + px(x * k), o.y + px(y * k));
    let r = |v: f32| point(px(v * k), px(v * k));
    let draw = |b: &mut PathBuilder| {
        b.move_to(at(7.5, 12.));
        b.line_to(at(7.5, 3.));
        b.arc_to(r(1.5), px(0.), false, true, at(10.5, 3.));
        b.line_to(at(10.5, 12.));
        b.arc_to(r(1.5), px(0.), false, false, at(13.5, 12.));
        b.line_to(at(13.5, 3.));
        b.arc_to(r(1.5), px(0.), false, true, at(16.5, 3.));
        b.line_to(at(16.5, 12.));
        b.arc_to(r(4.5), px(0.), false, true, at(13.1, 16.36));
        b.line_to(at(13.1, 21.6));
        b.arc_to(r(1.1), px(0.), false, true, at(10.9, 21.6));
        b.line_to(at(10.9, 16.36));
        b.arc_to(r(4.5), px(0.), false, true, at(7.5, 12.));
        b.close();
    };
    let mut fill = PathBuilder::fill();
    draw(&mut fill);
    let mut outline = PathBuilder::stroke(px(1.3 * k));
    draw(&mut outline);
    (
        fill.build().expect("a fixed shape"),
        outline.build().expect("a fixed shape"),
    )
}
