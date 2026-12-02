//! The popup a click on the tray icon opens (see docs/roadmap.md). It
//! shows what the service sends over its socket (`fabrial_core::wire`).
//!
//! On Wayland it's a layer-shell surface: the compositor puts it by the
//! screen's edge, over every window, the way panels show their own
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
//!
//! Where it goes: by the screen corner nearest the click, under the icon,
//! when the panel says where the click was. Otherwise (some panels send
//! 0, 0), the bottom right corner of the screen the compositor picks.

mod feed;
mod paint;
mod view;

use std::time::Duration;

use anyhow::Result;
use gpui::layer_shell::{
    Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
};
use gpui::{
    App, Bounds, Context, DisplayId, IntoElement, MouseButton, Pixels, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, prelude::*,
    px, size,
};

/// The popup's size, in logical pixels.
const WIDTH: f32 = 380.;
const HEIGHT: f32 = 640.;
/// Its distance from the screen's edges (and from panels, which the
/// compositor keeps it clear of).
const MARGIN: f32 = 8.;

pub struct Options {
    /// The fabrial to show, by name (its socket's).
    pub name: String,
    /// Where the tray icon was clicked, on the screen, if the panel said.
    pub at: Option<(i32, i32)>,
    /// Close by itself after this long. For tests.
    pub close_after: Option<Duration>,
    /// How it opens: on which tab, with the details shown. For tests.
    pub start: Start,
}

#[derive(Clone, Copy, Default)]
pub struct Start {
    pub tab: Tab,
    /// The details shown, and the second stage open (the noise removal in
    /// awpro-v4).
    pub details: bool,
}

pub use view::Tab;

/// Opens the popup and returns when it closes.
pub fn run(opts: Options) -> Result<()> {
    let feed = feed::spawn(opts.name.clone());
    gpui_platform::application().run(move |cx: &mut App| {
        let (close_after, start) = (opts.close_after, opts.start);
        let build = move |window: &mut Window, cx: &mut App| {
            let feed = feed.clone();
            cx.new(|cx| view::Popup::new(window, cx, feed, close_after, start))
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
            Ok(()) => {
                let options = layer_shell(placement(opts.at, cx));
                cx.open_window(options, build.clone()).map(|_| ())
            }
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

/// Where the popup goes: its anchor, its margins (top, right, bottom,
/// left) and its screen.
struct Placement {
    anchor: Anchor,
    margin: (Pixels, Pixels, Pixels, Pixels),
    display: Option<DisplayId>,
}

fn placement(at: Option<(i32, i32)>, cx: &App) -> Placement {
    let m = px(MARGIN);
    let corner = Placement {
        anchor: Anchor::BOTTOM | Anchor::RIGHT,
        margin: (px(0.), m, m, px(0.)),
        display: None,
    };
    let Some((x, y)) = at else {
        return corner;
    };
    let p = point(px(x as f32), px(y as f32));
    let Some(display) = cx.displays().into_iter().find(|d| d.bounds().contains(&p)) else {
        return corner;
    };
    let b = display.bounds();
    let centre = b.center();
    let below = p.y < centre.y;
    let right = p.x > centre.x;
    // Under the icon, as far as the screen allows.
    let side = if right {
        b.right() - p.x
    } else {
        p.x - b.left()
    };
    let across = (side - px(WIDTH / 2.)).max(m);
    let (vertical, top, bottom) = match below {
        true => (Anchor::TOP, m, px(0.)),
        false => (Anchor::BOTTOM, px(0.), m),
    };
    let (horizontal, right_m, left_m) = match right {
        true => (Anchor::RIGHT, across, px(0.)),
        false => (Anchor::LEFT, px(0.), across),
    };
    Placement {
        anchor: vertical | horizontal,
        margin: (top, right_m, bottom, left_m),
        display: Some(display.id()),
    }
}

fn bounds(size: gpui::Size<Pixels>) -> Option<WindowBounds> {
    Some(WindowBounds::Windowed(Bounds {
        origin: point(px(0.), px(0.)),
        size,
    }))
}

fn layer_shell(at: Placement) -> WindowOptions {
    WindowOptions {
        titlebar: None,
        window_bounds: bounds(size(px(WIDTH), px(HEIGHT))),
        display_id: at.display,
        app_id: Some("fabrial".into()),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "fabrial".into(),
            layer: Layer::Overlay,
            anchor: at.anchor,
            margin: Some(at.margin),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The invisible surface over a whole screen that catches clicks outside
/// the popup. Under the popup's layer, over everything else.
fn catcher(screen: Bounds<Pixels>, display: DisplayId) -> WindowOptions {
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

fn ordinary_window() -> WindowOptions {
    WindowOptions {
        window_bounds: bounds(size(px(WIDTH), px(HEIGHT))),
        app_id: Some("fabrial".into()),
        is_resizable: false,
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
