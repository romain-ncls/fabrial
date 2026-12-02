//! The popup's content: a header with the fork, three tabs (Live, Chain,
//! Settings), details hidden until asked for. The design is the canvas's
//! v3: v1's style (segmented tabs, bordered cards) with v2's layout.

use std::path::Path;
use std::time::{Duration, Instant};

use fabrial_core::wire::{Command, Hello, TabsAt, Update};
use gpui::{
    AnyElement, App, ClickEvent, Context, FocusHandle, FontWeight, Hsla, IntoElement, KeyDownEvent,
    Render, SharedString, Window, canvas, div, prelude::*, px, rgb, rgba,
};

use crate::feed::{Feed, Shared};
use crate::paint::{self, BOTTOM_DB, Icon, TOP_DB};

mod color {
    pub const BG: u32 = 0x0D1526;
    pub const CARD: u32 = 0x121D33;
    pub const TABS: u32 = 0x0A1120;
    pub const TAB_ON: u32 = 0x1C2C4F;
    pub const ICON_BOX: u32 = 0x15223D;
    pub const TEXT: u32 = 0xE8EEFF;
    pub const MUTED: u32 = 0xA3B1D1;
    pub const FAINT: u32 = 0x8A99BD;
    pub const BLUE: u32 = 0x5B9BFF;
    pub const SENT: u32 = 0x7DB4FF;
    pub const MIC: u32 = 0x7183AE;
    pub const LIGHT_BLUE: u32 = 0xA8D4FF;
    pub const IN_CALL: u32 = 0x6EA8FF;
    pub const GREY: u32 = 0x8692AC;
    pub const CHIP_TEXT: u32 = 0xBFD9FF;
    pub const AMBER: u32 = 0xF2B544;
    pub const AMBER_TEXT: u32 = 0xF7D08A;
    pub const AMBER_NOTE: u32 = 0xE9D3A6;
    pub const RED: u32 = 0xFF6B6B;
    pub const RED_TEXT: u32 = 0xFFC9C9;
    pub const DFN_CARD: u32 = 0x14234A;
    /// With alpha, as 0xRRGGBBAA.
    pub const LINE: u32 = 0x7DA5FF1A;
    pub const EDGE: u32 = 0x7DA5FF29;
    pub const CHIP: u32 = 0x4D8DFF24;
    pub const DFN_BORDER: u32 = 0x5B9BFF52;
    pub const AMBER_CARD: u32 = 0xF2B5440F;
    pub const AMBER_BORDER: u32 = 0xF2B5444D;
    pub const AMBER_CHIP: u32 = 0xF2B54424;
    pub const RED_CHIP: u32 = 0xFF6B6B1A;
    pub const RED_BORDER: u32 = 0xFF6B6B47;
    pub const TRACK: u32 = 0x2A3756;
}

/// What fabrial sends above this counts as talking (`meter::TALKING_DB`),
/// and the fork is fullest at `LOUDEST_DB`, as the tray icon.
const TALKING_DB: f32 = -45.;
const LOUDEST_DB: f32 = -10.;

/// How often the popup is redrawn: as often as the service sends updates.
const FRAME: Duration = Duration::from_millis(33);

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Live,
    Chain,
    Settings,
}

pub struct Popup {
    feed: Shared,
    tab: Tab,
    details: bool,
    open_stage: Option<usize>,
    /// The spectrum as drawn: it follows what comes in smoothly.
    shown: (Vec<f32>, Vec<f32>),
    /// Switches just flipped, and when (`Switch`).
    pending: [Option<(bool, Instant)>; 2],
    /// The popup sits by a panel below it: `TabsAt::Auto` puts the tabs at
    /// its bottom.
    by_bottom: bool,
    /// Where the tabs go: as saved when it opened, as just chosen (until
    /// the service says so too), else as the service says.
    tabs_saved: TabsAt,
    tabs_pending: Option<(TabsAt, Instant)>,
    start: Instant,
    close_after: Option<Duration>,
    focus: FocusHandle,
}

impl Popup {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        feed: Shared,
        close_after: Option<Duration>,
        start: crate::Start,
        by_bottom: bool,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Redrawn as often as the service sends updates: smoother would only
        // cost more: 60 fps took 10% of a core, this takes 5%.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            feed,
            tab: start.tab,
            details: start.details,
            open_stage: start.details.then_some(1),
            shown: (Vec::new(), Vec::new()),
            pending: [None; 2],
            by_bottom,
            tabs_saved: start.tabs,
            tabs_pending: None,
            start: Instant::now(),
            close_after,
            focus,
        }
    }

    /// Moves the drawn spectrum towards the last one that came: quickly up,
    /// slowly down, as a meter.
    fn smooth(&mut self, feed: &Feed) {
        let Some(s) = &feed.spectrum else {
            return;
        };
        for (shown, target) in [(&mut self.shown.0, &s.mic), (&mut self.shown.1, &s.sent)] {
            if shown.len() != target.len() {
                *shown = target.clone();
                continue;
            }
            for (v, &t) in shown.iter_mut().zip(target) {
                let k = if t > *v { 0.75 } else { 0.15 };
                *v += k * (t - *v);
            }
        }
    }
}

impl Render for Popup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self
            .close_after
            .is_some_and(|after| self.start.elapsed() >= after)
        {
            cx.quit();
        }
        let feed = self.feed.lock().map(|f| f.clone()).unwrap_or_default();
        self.smooth(&feed);
        if let Some(u) = &feed.update {
            self.settle(u);
        }
        let body = match (&feed.hello, &feed.update) {
            (Some(h), Some(u)) if feed.connected => match self.tab {
                Tab::Live => self.live(h, u, cx),
                Tab::Chain => self.chain(h, u, cx),
                Tab::Settings => self.settings(h, u, cx),
            },
            _ => not_running(),
        };
        let bottom = match self.tabs_at(feed.update.as_ref()) {
            TabsAt::Top => false,
            TabsAt::Bottom => true,
            TabsAt::Auto => self.by_bottom,
        };
        let tabs = self.tabs(bottom, cx);
        // What is between the header and the tabs scrolls when it does not
        // fit.
        let body = div()
            .id("body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .pb(px(16.))
            .child(body);
        let popup = div()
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
            .overflow_hidden()
            .bg(rgb(color::BG))
            .border_1()
            .border_color(rgba(color::EDGE))
            .rounded(px(16.))
            .font_family("Inter")
            .text_color(rgb(color::TEXT))
            .text_size(px(13.))
            .child(header(&feed));
        match bottom {
            true => popup.child(body).child(tabs),
            false => popup.child(tabs).child(body),
        }
    }
}

/// The fork's look: (fill, its opacity, outline, near waves, far waves).
fn fork_look(feed: &Feed) -> (u32, f32, u32, f32, f32) {
    let Some(u) = feed.update.as_ref().filter(|_| feed.connected) else {
        return (color::GREY, 0., color::GREY, 0., 0.);
    };
    let sent = u.stages.last().copied().unwrap_or(u.mic);
    match (u.apps.is_empty(), u.talking) {
        (true, _) => (color::GREY, 0., color::GREY, 0., 0.),
        (false, false) => (color::BLUE, 0.16, color::IN_CALL, 0., 0.),
        (false, true) => {
            let lvl = ((sent - TALKING_DB) / (LOUDEST_DB - TALKING_DB)).clamp(0., 1.);
            (
                color::SENT,
                0.2 + 0.8 * lvl,
                color::LIGHT_BLUE,
                (lvl * 2.2).min(1.),
                (lvl * 2.2 - 1.2).clamp(0., 1.),
            )
        }
    }
}

fn header(feed: &Feed) -> impl IntoElement {
    let (fill, fill_opacity, outline, near, far) = fork_look(feed);
    let rec = feed
        .update
        .as_ref()
        .is_some_and(|u| feed.connected && u.recording && !u.apps.is_empty());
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
                .flex_shrink_0()
                .rounded(px(12.))
                .bg(rgb(color::ICON_BOX))
                .border_1()
                .border_color(rgba(if near > 0. { 0x7DB4FF8C } else { color::LINE }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            let (inside, edge) = paint::fork(bounds, 26., 1.3);
                            if fill_opacity > 0. {
                                window.paint_path(
                                    inside,
                                    Hsla::from(rgb(fill)).opacity(fill_opacity),
                                );
                            }
                            window.paint_path(edge, rgb(outline));
                            for (far, opacity) in [(false, near), (true, far)] {
                                if opacity > 0. {
                                    let w = paint::waves(bounds, 26., far);
                                    window.paint_path(
                                        w,
                                        Hsla::from(rgb(color::LIGHT_BLUE)).opacity(opacity),
                                    );
                                }
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("fabrial"),
        )
        .when(rec, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(24.))
                    .px(px(10.))
                    .rounded_full()
                    .bg(rgba(color::RED_CHIP))
                    .border_1()
                    .border_color(rgba(color::RED_BORDER))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(color::RED_TEXT))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(color::RED)))
                    .child("REC"),
            )
        })
}

impl Popup {
    /// The tabs, at the popup's top or bottom (`TabsAt`).
    fn tabs(&self, bottom: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = |which: Tab, label: &'static str, icon: Icon, cx: &mut Context<Self>| {
            let on = self.tab == which;
            div()
                .id(label)
                .flex_1()
                .h(px(34.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_color(rgb(if on { color::TEXT } else { color::MUTED }))
                .when(on, |d| {
                    d.bg(rgb(color::TAB_ON)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |d| d.hover(|s| s.text_color(rgb(color::TEXT))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.tab = which;
                    cx.notify();
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            let c = if on { color::TEXT } else { color::MUTED };
                            window.paint_path(paint::icon(bounds, icon), rgb(c));
                        },
                    )
                    .size(px(15.)),
                )
                .child(label)
        };
        div()
            .flex_shrink_0()
            .mx(px(16.))
            .when(bottom, |d| d.mt(px(8.)).mb(px(16.)))
            .p(px(4.))
            .flex()
            .gap(px(4.))
            .rounded(px(11.))
            .bg(rgb(color::TABS))
            .border_1()
            .border_color(rgba(color::LINE))
            .child(tab(Tab::Live, "Live", Icon::Live, cx))
            .child(tab(Tab::Chain, "Chain", Icon::Chain, cx))
            .child(tab(Tab::Settings, "Settings", Icon::Settings, cx))
    }

    /// Where the tabs go: as just chosen, until the service says so too (or
    /// a moment passes); else as the service says; else as saved.
    fn tabs_at(&self, u: Option<&Update>) -> TabsAt {
        match (self.tabs_pending, u) {
            (Some((at, since)), _) if since.elapsed() < PENDING_FOR => at,
            (_, Some(u)) => u.tabs,
            _ => self.tabs_saved,
        }
    }

    fn live(&self, h: &Hello, u: &Update, cx: &mut Context<Self>) -> AnyElement {
        let sent = u.stages.last().copied().unwrap_or(u.mic);
        let (word, word_color, dot) = match (u.mic_alive, u.talking) {
            (false, _) => ("No sound from the mic", color::AMBER_TEXT, color::AMBER),
            (true, true) => ("Speaking", 0xCFE6FF, color::BLUE),
            (true, false) => ("Quiet", color::MUTED, 0x3A4A70),
        };
        let details = self.details;
        div()
            .flex()
            .flex_col()
            .child(self.spectrum(h))
            .child(
                div()
                    .mx(px(16.))
                    .mt(px(12.))
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(word_color))
                            .child(div().size(px(8.)).rounded_full().bg(rgb(dot)))
                            .child(word),
                    )
                    .child(
                        div()
                            .id("details")
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .h(px(28.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(rgba(0x7DA5FF33))
                            .bg(rgb(color::ICON_BOX))
                            .text_size(px(12.5))
                            .text_color(rgb(0xC9D5F0))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(color::TAB_ON)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.details = !this.details;
                                cx.notify();
                            }))
                            .child("Details")
                            .child(
                                div()
                                    .text_size(px(8.))
                                    .text_color(rgb(color::FAINT))
                                    .child(if details { "▲" } else { "▼" }),
                            ),
                    ),
            )
            .when(details, |d| {
                let tile = |label: &'static str, value: String| {
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(rgb(color::CARD))
                        .border_1()
                        .border_color(rgba(color::LINE))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(color::MUTED))
                                .child(label),
                        )
                        .child(
                            div()
                                .mt(px(3.))
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(value),
                        )
                };
                d.child(
                    div()
                        .mx(px(16.))
                        .mt(px(10.))
                        .grid()
                        .grid_cols(3)
                        .gap(px(8.))
                        .child(tile("Mic", db(u.mic)))
                        .child(tile("Sent", db(sent)))
                        .child(tile("Room noise", u.room.map_or("—".into(), db)))
                        .child(tile("Delay", format!("{:.0} ms", u.delay_ms)))
                        .child(tile("CPU", format!("{:.0}%", u.cpu * 100.)))
                        .child(tile("Gaps", u.gaps.to_string())),
                )
                .child(
                    div()
                        .mx(px(16.))
                        .mt(px(8.))
                        .text_size(px(11.5))
                        .text_color(rgb(color::MUTED))
                        .child(format!("Chain {}, {} stages", h.chain, h.stages.len())),
                )
            })
            .child(listening(u))
            .into_any_element()
    }

    fn spectrum(&self, h: &Hello) -> impl IntoElement {
        let (mic, sent) = self.shown.clone();
        let details = self.details;
        // The same height with the details open: what is under it stays put.
        let chart = 140.;
        let legend = |label: &'static str, c: u32| {
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(div().w(px(12.)).h(px(2.)).rounded(px(1.)).bg(rgb(c)))
                .child(label)
        };
        // Where a frequency sits across the chart: the bands are log-spaced
        // and drawn at even steps.
        let n = h.bands.len().max(2) as f32;
        let (lo, hi) = (
            h.bands.first().copied().unwrap_or(60.),
            h.bands.last().copied().unwrap_or(8000.),
        );
        let at = move |f: f32| ((f / lo).ln() / (hi / lo).ln()).clamp(0., 1.) * (n - 1.) / (n - 1.);
        div()
            .mx(px(16.))
            .mt(px(12.))
            .p(px(12.))
            .pb(px(10.))
            .rounded(px(12.))
            .bg(rgb(color::CARD))
            .border_1()
            .border_color(rgba(color::LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(8.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(color::MUTED))
                            .child("SPECTRUM"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .text_size(px(11.))
                            .text_color(rgb(color::MUTED))
                            .child(legend("Mic", color::MIC))
                            .child(legend("Sent", color::SENT)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(chart))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                if let Some(g) = paint::grid(bounds, &[0.25, 0.5, 0.75]) {
                                    window.paint_path(g, rgba(color::LINE));
                                }
                                for (levels, c, width, fill) in
                                    [(&mic, color::MIC, 1.5, 0.16), (&sent, color::SENT, 2., 0.3)]
                                {
                                    let points = paint::to_points(levels, bounds);
                                    if let Some(a) = paint::area(&points, bounds) {
                                        let top = Hsla::from(rgb(c)).opacity(fill);
                                        let bottom = Hsla::from(rgb(c)).opacity(0.);
                                        window.paint_path(
                                            a,
                                            gpui::linear_gradient(
                                                180.,
                                                gpui::linear_color_stop(top, 0.),
                                                gpui::linear_color_stop(bottom, 1.),
                                            ),
                                        );
                                    }
                                    if let Some(l) = paint::line(&points, width) {
                                        window.paint_path(l, rgb(c));
                                    }
                                }
                            },
                        )
                        .size_full(),
                    )
                    .when(details, |d| {
                        let step = (TOP_DB - BOTTOM_DB) / 4.;
                        d.children((1..4).map(|i| {
                            let value = TOP_DB - step * i as f32;
                            div()
                                .absolute()
                                .right(px(0.))
                                .top(px(chart * i as f32 / 4. - 14.))
                                .text_size(px(10.))
                                .text_color(rgb(color::FAINT))
                                .child(db(value))
                        }))
                    }),
            )
            // Always there, empty without the details, so that opening them
            // moves nothing above them.
            .child(
                div()
                    .relative()
                    .h(px(14.))
                    .mt(px(4.))
                    .text_size(px(10.))
                    .text_color(rgb(color::FAINT))
                    .when(details, |d| {
                        d.children(
                            [(100., "100"), (500., "500"), (1000., "1k"), (2000., "2k")].map(
                                |(f, label)| {
                                    div().absolute().left(gpui::relative(at(f))).child(label)
                                },
                            ),
                        )
                        .child(div().absolute().right(px(0.)).child("8k Hz"))
                    }),
            )
    }

    fn chain(&self, h: &Hello, u: &Update, cx: &mut Context<Self>) -> AnyElement {
        // The line's dashes move with time (`flow`).
        let t = self.start.elapsed().as_secs_f32();
        let label = |text: String, lit: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(18.))
                .child(
                    div().w(px(16.)).flex().justify_center().child(
                        div()
                            .size(px(10.))
                            .rounded_full()
                            .when(lit, |d| {
                                d.bg(rgb(color::BLUE))
                                    .shadow(vec![glow(rgb(color::BLUE).into(), 8.)])
                            })
                            .when(!lit, |d| {
                                d.bg(rgb(color::BG)).border_2().border_color(rgb(0x6F82B0))
                            }),
                    ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(color::MUTED))
                        .child(text),
                )
        };
        let apps = match u.apps.len() {
            0 => "no app".to_string(),
            1 => "1 app".to_string(),
            n => format!("{n} apps"),
        };
        let mut rows = Vec::with_capacity(h.stages.len());
        for (i, s) in h.stages.iter().enumerate() {
            let input = match i {
                0 => u.mic,
                _ => u.stages.get(i - 1).copied().unwrap_or(u.mic),
            };
            let output = u.stages.get(i).copied().unwrap_or(input);
            rows.push(self.stage(i, s, input, output, u, cx));
        }
        div()
            .relative()
            .mx(px(16.))
            .mt(px(14.))
            .child(
                div()
                    .absolute()
                    .left(px(7.))
                    .top(px(8.))
                    .bottom(px(8.))
                    .w(px(2.))
                    .child(
                        canvas(|_, _, _| (), move |b, (), window, _| flow(b, t, window))
                            .size_full(),
                    ),
            )
            .child(label("Headset mic".into(), false))
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(rows),
            )
            .child(
                div()
                    .mt(px(6.))
                    .child(label(format!("fabrial mic · {apps}"), true)),
            )
            .into_any_element()
    }

    fn stage(
        &self,
        i: usize,
        s: &fabrial_core::wire::StageInfo,
        input: f32,
        output: f32,
        u: &Update,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.open_stage == Some(i);
        let aside = s.heavy && u.light;
        let lvl = ((output + 60.) / 60.).clamp(0., 1.);
        let (bg, border, dot) = match (aside, s.heavy) {
            (true, _) => (
                rgba(color::AMBER_CARD),
                rgba(color::AMBER_BORDER),
                rgb(color::AMBER),
            ),
            (false, true) => (
                rgb(color::DFN_CARD),
                rgba(color::DFN_BORDER),
                rgb(color::BLUE),
            ),
            _ => (rgb(color::CARD), rgba(color::LINE), rgb(color::BLUE)),
        };
        let retry = u
            .retry_in
            .map_or(String::new(), |s| format!(" · {} s", s.ceil()));
        let change = output - input;
        let metric = match s.kind.as_str() {
            "deepfilternet3" if aside => "CPU now low".to_string(),
            "deepfilternet3" => format!("CPU {:.0}%", u.cpu * 100.),
            "expander" if change < -3. => format!("Closed, {}", db(change)),
            "expander" => "Open".to_string(),
            _ => format!("{} change", signed_db(change)),
        };
        div()
            .flex()
            .gap(px(10.))
            .child(
                div().w(px(16.)).flex_shrink_0().flex().justify_center().pt(px(14.)).child(
                    div()
                        .size(px(12.))
                        .rounded_full()
                        // Solid, dimmer when the stage is quiet: the line stays behind it.
                        .bg(over_bg(dot, if aside { 1. } else { 0.35 + 0.65 * lvl }))
                        .border_2()
                        .border_color(rgb(color::BG))
                        // It glows with the stage's level, as a light would.
                        .when(aside || lvl > 0.4, |d| {
                            d.shadow(vec![glow(Hsla::from(dot), 4. + 8. * lvl)])
                        }),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .rounded(px(10.))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        div()
                            .id(("stage", i))
                            .h(px(40.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.open_stage = if this.open_stage == Some(i) { None } else { Some(i) };
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if aside { 0xF7E3BC } else { color::TEXT }))
                                    .child(SharedString::from(s.name.clone())),
                            )
                            .when(aside, |d| {
                                d.child(
                                    div()
                                        .px(px(6.))
                                        .rounded(px(6.))
                                        .bg(rgba(color::AMBER_CHIP))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(color::AMBER_TEXT))
                                        .child(format!("Stepped aside{retry}")),
                                )
                            })
                            .when(!aside, |d| {
                                d.child(
                                    div()
                                        .w(px(64.))
                                        .h(px(4.))
                                        .rounded(px(2.))
                                        .bg(rgb(color::TABS))
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(lvl))
                                                .rounded(px(2.))
                                                .bg(rgb(color::SENT)),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(8.))
                                    .text_color(rgb(color::FAINT))
                                    .child(if open { "▲" } else { "▼" }),
                            ),
                    )
                    .when(open, |d| {
                        d.child(
                            div()
                                .px(px(12.))
                                .pb(px(10.))
                                .text_size(px(12.))
                                .text_color(rgb(color::MUTED))
                                .when(aside, |d| {
                                    d.child(
                                        div()
                                            .mb(px(6.))
                                            .text_color(rgb(color::AMBER_NOTE))
                                            .child("The laptop is too slow for it right now. Your voice goes through whole; the room too, softened by the gate."),
                                    )
                                })
                                .child(SharedString::from(s.settings.clone()))
                                .child(
                                    div()
                                        .mt(px(6.))
                                        .pt(px(6.))
                                        .border_t_1()
                                        .border_color(rgba(color::LINE))
                                        .flex()
                                        .justify_between()
                                        .text_color(rgb(color::TEXT))
                                        .child(format!("in {} → out {}", db(input), db(output)))
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(color::CHIP_TEXT))
                                                .child(metric),
                                        ),
                                ),
                        )
                    }),
            )
    }
}

/// The chain's line: dashes flowing down it, from the mic to the apps, as
/// the sound does. Lit 6 px, dim 6 px, moving 26 px a second.
fn flow(bounds: gpui::Bounds<gpui::Pixels>, t: f32, window: &mut Window) {
    const PERIOD: f32 = 12.;
    const LIT: f32 = 6.;
    window.paint_quad(gpui::fill(bounds, rgba(0x5B9BFF26)));
    let height = f32::from(bounds.size.height);
    let mut y = (t * 26.) % PERIOD - PERIOD;
    while y < height {
        let (top, bottom) = (y.max(0.), (y + LIT).min(height));
        if bottom > top {
            let dash = gpui::Bounds {
                origin: bounds.origin + gpui::point(px(0.), px(top)),
                size: gpui::size(bounds.size.width, px(bottom - top)),
            };
            window.paint_quad(gpui::fill(dash, rgba(0x5B9BFFBF)));
        }
        y += PERIOD;
    }
}

/// `c` as if laid at `k` (0 to 1) over the popup's background: solid, so
/// what's behind doesn't show through.
fn over_bg(c: gpui::Rgba, k: f32) -> gpui::Rgba {
    let bg = rgb(color::BG);
    let mix = |a: f32, b: f32| a + (b - a) * k;
    gpui::Rgba {
        r: mix(bg.r, c.r),
        g: mix(bg.g, c.g),
        b: mix(bg.b, c.b),
        a: 1.,
    }
}

/// A soft glow around a dot, of its colour.
fn glow(color: Hsla, radius: f32) -> gpui::BoxShadow {
    gpui::BoxShadow {
        color: color.opacity(0.8),
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(radius),
        spread_radius: px(0.),
        inset: false,
    }
}

fn listening(u: &Update) -> impl IntoElement {
    let sent = u.stages.last().copied().unwrap_or(u.mic);
    let lvl = if u.talking {
        ((sent - TALKING_DB) / (LOUDEST_DB - TALKING_DB)).clamp(0., 1.)
    } else {
        0.
    };
    div()
        .mx(px(16.))
        .mt(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mb(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color::MUTED))
                        .child("LISTENING"),
                )
                .child(
                    div()
                        .px(px(7.))
                        .rounded_full()
                        .bg(rgba(color::CHIP))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color::CHIP_TEXT))
                        .child(u.apps.len().to_string()),
                ),
        )
        .when(u.apps.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(color::MUTED))
                    .child("No app is listening."),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(u.apps.iter().map(|app| {
                    let initial = app
                        .chars()
                        .next()
                        .map_or("?".into(), |c| c.to_uppercase().to_string());
                    let bar = |k: f32| {
                        div()
                            .w(px(3.))
                            .h(px(3. + 11. * lvl * k))
                            .rounded(px(1.))
                            .bg(rgb(color::BLUE))
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(10.))
                        .bg(rgb(color::CARD))
                        .border_1()
                        .border_color(rgba(color::LINE))
                        .child(
                            div()
                                .size(px(26.))
                                .rounded(px(7.))
                                .bg(rgb(0x1D3566))
                                .text_color(rgb(0xA8CCFF))
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(initial),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(SharedString::from(app.clone())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_end()
                                .gap(px(2.))
                                .h(px(14.))
                                .child(bar(0.7))
                                .child(bar(1.))
                                .child(bar(0.8)),
                        )
                })),
        )
}

impl Popup {
    fn settings(&self, h: &Hello, u: &Update, cx: &mut Context<Self>) -> AnyElement {
        let section = |title: &'static str| {
            div()
                .mb(px(8.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::MUTED))
                .child(title)
        };
        let card = || {
            div()
                .rounded(px(12.))
                .bg(rgb(color::CARD))
                .border_1()
                .border_color(rgba(color::LINE))
                .overflow_hidden()
        };
        let recording = self.shown_switch(Switch::Recording, u.recording);
        let move_apps = self.shown_switch(Switch::MoveApps, u.move_apps);
        let flip_recording = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.flip(Switch::Recording, !recording);
            cx.notify();
        });
        let flip_move_apps = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.flip(Switch::MoveApps, !move_apps);
            cx.notify();
        });
        let tabs_at = self.tabs_at(Some(u));
        let mut choices = Vec::with_capacity(3);
        for (id, label, at) in [
            ("tabs-top", "Top", TabsAt::Top),
            ("tabs-bottom", "Bottom", TabsAt::Bottom),
            ("tabs-auto", "Auto", TabsAt::Auto),
        ] {
            let pick = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_tabs(at);
                cx.notify();
            });
            choices.push(choice(id, label, tabs_at == at, pick));
        }
        let dir = h.record_dir.clone();
        div()
            .mx(px(16.))
            .mt(px(14.))
            .flex()
            .flex_col()
            .child(section("RECORDING"))
            .child(
                card()
                    .child(switch_row(
                        "record",
                        "Record calls",
                        "Only while someone talks. It records people nearby too.",
                        recording,
                        flip_recording,
                    ))
                    .child(div().mx(px(12.)).h(px(1.)).bg(rgba(color::LINE)))
                    .child(
                        div()
                            .id("folder")
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(12.))
                            .py(px(10.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0x16233F)))
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                open_folder(&dir, cx);
                            }))
                            .child(
                                div()
                                    .size(px(32.))
                                    .rounded(px(9.))
                                    .bg(rgb(0x1A2A4C))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(color::SENT))
                                    .child("▤"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(color::MUTED))
                                            .child("Recordings are kept in"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .font_family("JetBrains Mono")
                                            .text_color(rgb(color::CHIP_TEXT))
                                            .truncate()
                                            .child(home_relative(&h.record_dir)),
                                    ),
                            )
                            .child(div().text_color(rgb(color::SENT)).child("↗")),
                    ),
            )
            .child(div().mt(px(14.)).child(section("APPS")))
            .child(card().child(switch_row(
                "move",
                "Move apps onto fabrial",
                "And back to the headset when it stops.",
                move_apps,
                flip_move_apps,
            )))
            .child(div().mt(px(14.)).child(section("POPUP")))
            .child(
                card().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .p(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Tabs"),
                                )
                                .child(
                                    div()
                                        .mt(px(2.))
                                        .text_size(px(12.))
                                        .text_color(rgb(color::MUTED))
                                        .child("Auto: on the side nearest the tray icon."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .p(px(3.))
                                .gap(px(2.))
                                .rounded(px(8.))
                                .bg(rgb(color::TABS))
                                .border_1()
                                .border_color(rgba(color::LINE))
                                .children(choices),
                        ),
                ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .text_size(px(11.5))
                    .text_color(rgb(color::FAINT))
                    .child(format!("fabrial {}", h.version)),
            )
            .into_any_element()
    }

    /// A switch as shown: as just flipped, until the service says so too
    /// (or a moment passes), else as the service says.
    fn shown_switch(&self, which: Switch, from_service: bool) -> bool {
        match self.pending[which as usize] {
            Some((on, at)) if at.elapsed() < PENDING_FOR => on,
            _ => from_service,
        }
    }

    fn set_tabs(&mut self, at: TabsAt) {
        self.tabs_pending =
            crate::feed::send(&self.feed, &Command::SetTabs { at }).then(|| (at, Instant::now()));
    }

    fn flip(&mut self, which: Switch, on: bool) {
        let command = match which {
            Switch::Recording => Command::SetRecording { on },
            Switch::MoveApps => Command::SetMoveApps { on },
        };
        self.pending[which as usize] =
            crate::feed::send(&self.feed, &command).then(|| (on, Instant::now()));
    }

    /// Forgets a flip once the service shows it.
    fn settle(&mut self, u: &Update) {
        for (which, now) in [
            (Switch::Recording, u.recording),
            (Switch::MoveApps, u.move_apps),
        ] {
            if self.pending[which as usize].is_some_and(|(on, _)| on == now) {
                self.pending[which as usize] = None;
            }
        }
        if self.tabs_pending.is_some_and(|(at, _)| at == u.tabs) {
            self.tabs_pending = None;
        }
    }
}

/// The switches the settings have.
#[derive(Clone, Copy)]
enum Switch {
    Recording = 0,
    MoveApps = 1,
}

/// A flip waits this long for the service to show it.
const PENDING_FOR: Duration = Duration::from_secs(2);

/// One choice of a small segmented control, as the tabs are drawn.
fn choice(
    id: &'static str,
    label: &'static str,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(rgb(if on { color::TEXT } else { color::MUTED }))
        .when(on, |d| {
            d.bg(rgb(color::TAB_ON)).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!on, |d| d.hover(|s| s.text_color(rgb(color::TEXT))))
        .on_click(on_click)
        .child(label)
}

fn switch_row(
    id: &'static str,
    title: &'static str,
    what: &'static str,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(12.))
        .p(px(12.))
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(px(12.))
                        .text_color(rgb(color::MUTED))
                        .child(what),
                ),
        )
        .child(switch(on))
}

fn switch(on: bool) -> impl IntoElement {
    div()
        .relative()
        .w(px(44.))
        .h(px(26.))
        .flex_shrink_0()
        .rounded_full()
        .bg(rgb(if on { color::BLUE } else { color::TRACK }))
        .child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(if on { 21. } else { 3. }))
                .size(px(20.))
                .rounded_full()
                .bg(rgb(0xF4F8FF)),
        )
}

fn not_running() -> AnyElement {
    div()
        // The body scrolls, so it has no height to fill: it takes the
        // popup's.
        .h(px(440.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(32.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("fabrial isn't running"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(rgb(color::MUTED))
                .text_center()
                .child("Its service starts with PipeWire. Apps get the headset's mic as it is."),
        )
        .into_any_element()
}

/// Opens the recordings' folder in the file manager, making it first if no
/// call was recorded yet.
fn open_folder(dir: &str, cx: &mut App) {
    let path = Path::new(dir);
    let _ = std::fs::create_dir_all(path);
    cx.open_with_system(path);
}

/// The path with the home folder as `~`.
fn home_relative(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_string(),
    }
}

/// A level, "−23 dB"; digital silence, "−∞ dB".
fn db(v: f32) -> String {
    match v {
        v if v <= -89. => "−∞ dB".into(),
        v if v < -0.5 => format!("−{:.0} dB", -v),
        v => format!("{:.0} dB", v),
    }
}

/// A change in level, "+1.2 dB", "−0.4 dB".
fn signed_db(v: f32) -> String {
    match v {
        v if v > 0.05 => format!("+{v:.1} dB"),
        v if v < -0.05 => format!("−{:.1} dB", -v),
        _ => "0.0 dB".into(),
    }
}
