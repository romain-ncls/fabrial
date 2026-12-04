//! The icon in the tray, kept up to date from the chain's levels and the
//! apps listening.
//!
//! A thread reads the levels 20 times a second and works out the icon's
//! look; the panel only hears of a change, at most 10 times a second, as
//! it redraws the icon each time.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fabrial_core::live::Probe;
use fabrial_core::meter::{Meter, Status, loudness};
use ksni::blocking::TrayMethods;

use crate::icon::{self, LEVELS, Look, State};

/// How often the levels are read.
const EVERY: Duration = Duration::from_millis(50);
/// The panel redraws the icon at each change: at most this often.
const AT_MOST_EVERY: Duration = Duration::from_millis(100);
/// The pictures the panel gets, in pixels; it scales the closest.
const SIZES: [u32; 5] = [16, 20, 24, 32, 48];

/// What a click on the icon (or its menu's "Open") does, with where the
/// panel says it was clicked: 0, 0 when it doesn't say.
pub type OnClick = Arc<dyn Fn(i32, i32) + Send + Sync>;

/// The icon, shown until dropped.
pub struct Tray {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Shows the icon for a fabrial named `name`, reading `probe`. A panel that
/// shows up later still gets it.
pub fn spawn(name: &str, probe: Probe, on_click: OnClick) -> Result<Tray> {
    let first = Look {
        state: State::Ready,
        noise: 0,
        aside: false,
    };
    let icons = pictures(&first);
    let item = Item {
        name: name.to_string(),
        icons: icons.clone(),
        tip: tip(&first, None, &[]),
        on_click,
    };
    let handle = item
        .assume_sni_available(true)
        .spawn()
        .context("showing the tray icon")?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = thread::Builder::new()
        .name("fabrial-tray".into())
        .spawn({
            let stop = stop.clone();
            move || watch(probe, handle, stop, (first, icons))
        })
        .context("starting the tray icon's thread")?;
    Ok(Tray {
        stop,
        thread: Some(thread),
    })
}

/// Keeps the icon up to date; `first` is the look it shows, drawn.
fn watch(
    probe: Probe,
    handle: ksni::blocking::Handle<Item>,
    stop: Arc<AtomicBool>,
    first: (Look, Vec<ksni::Icon>),
) {
    let mut meter = Meter::new();
    let mut shown = (first.0, tip(&first.0, None, &[]));
    let mut cache = HashMap::from([first]);
    let mut shown_at = Instant::now();
    while !stop.load(Relaxed) {
        thread::sleep(EVERY);
        let now = Instant::now();
        let status = meter.update(&probe.levels(), now);
        let apps = probe.apps();
        let look = look_for(&status, !apps.is_empty());
        let next = (look, tip(&look, status.retry_in, &apps));
        if next != shown && now.duration_since(shown_at) >= AT_MOST_EVERY {
            let icons = cache.entry(look).or_insert_with(|| pictures(&look)).clone();
            let text = next.1.clone();
            let updated = handle.update(move |item| {
                item.icons = icons;
                item.tip = text;
            });
            if updated.is_none() {
                // The tray service is gone.
                return;
            }
            shown = next;
            shown_at = now;
        }
    }
    handle.shutdown().wait();
}

/// The icon's look: talking only counts while an app listens, and the
/// room's noise too.
pub fn look_for(s: &Status, app: bool) -> Look {
    let mic = s.mic_alive;
    let state = match (mic, app, s.talking) {
        (false, _, _) => State::NoMic,
        (true, false, _) => State::Ready,
        (true, true, false) => State::InCall,
        (true, true, true) => {
            let k = loudness(s.sent) * f32::from(LEVELS);
            State::Talking((k.ceil() as u8).clamp(1, LEVELS))
        }
    };
    Look {
        state,
        noise: if mic && app { s.noise_bars } else { 0 },
        aside: mic && s.light,
    }
}

/// The text the panel shows over the icon.
fn tip(look: &Look, retry_in: Option<Duration>, apps: &[String]) -> String {
    let mut lines = vec![
        match look.state {
            State::NoMic => "No sound from the mic",
            State::Ready => "Ready: no app is listening",
            State::InCall => "Listening",
            State::Talking(_) => "Talking",
        }
        .to_string(),
    ];
    if !apps.is_empty() && look.state != State::NoMic {
        lines[0] = format!("{}: {}", lines[0], apps.join(", "));
    }
    if look.noise > 0 {
        lines.push(
            [
                "Some noise around you",
                "Noise around you",
                "Loud noise around you",
            ][usize::from(look.noise.min(3) - 1)]
            .into(),
        );
    }
    if look.aside {
        let back = retry_in.map_or(String::new(), |d| {
            format!(", back in {} s", d.as_secs_f32().ceil())
        });
        lines.push(format!(
            "Noise removal stepped aside: the laptop is too slow{back}"
        ));
    }
    lines.join("\n")
}

fn pictures(look: &Look) -> Vec<ksni::Icon> {
    SIZES
        .into_iter()
        .filter_map(|size| {
            Some(ksni::Icon {
                width: size as i32,
                height: size as i32,
                data: icon::argb32(look, size).ok()?,
            })
        })
        .collect()
}

struct Item {
    name: String,
    icons: Vec<ksni::Icon>,
    tip: String,
    on_click: OnClick,
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        self.name.clone()
    }
    fn title(&self) -> String {
        self.name.clone()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.name.clone(),
            description: self.tip.clone(),
            ..Default::default()
        }
    }
    fn activate(&mut self, x: i32, y: i32) {
        (self.on_click)(x, y);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            ksni::menu::StandardItem {
                label: format!("Open {}", self.name),
                activate: Box::new(|item: &mut Self| (item.on_click)(0, 0)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(talking: bool, sent: f32) -> Status {
        Status {
            mic_alive: true,
            talking,
            sent,
            room: Some(-55.),
            noise_bars: 2,
            light: false,
            retry_in: None,
        }
    }

    #[test]
    fn the_look_follows_the_call() {
        let quiet = status(false, -120.);
        let no_mic = Status {
            mic_alive: false,
            ..quiet.clone()
        };
        assert_eq!(look_for(&no_mic, true).state, State::NoMic);
        assert_eq!(look_for(&quiet, false).state, State::Ready);
        assert_eq!(look_for(&quiet, false).noise, 0);
        assert_eq!(look_for(&quiet, true).state, State::InCall);
        assert_eq!(look_for(&quiet, true).noise, 2);
        // Talking only counts while an app listens.
        assert_eq!(look_for(&status(true, -20.), false).state, State::Ready);
    }

    #[test]
    fn louder_is_more_steps() {
        let step = |sent| match look_for(&status(true, sent), true).state {
            State::Talking(k) => k,
            s => panic!("{s:?}"),
        };
        assert_eq!(step(-44.), 1);
        assert_eq!(step(-30.), 3);
        assert_eq!(step(-10.), LEVELS);
        assert_eq!(step(0.), LEVELS);
    }
}
