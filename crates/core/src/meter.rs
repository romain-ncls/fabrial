//! What the tray icon and the popup show about you and the room, from the
//! levels (`levels::Reading`) read now and then: whether you talk, and how
//! much noise the room makes.
//!
//! The thresholds come from the first take (docs/takes/2026-11-17-meeting.md)
//! and will move as more takes show where they belong.

use std::time::{Duration, Instant};

use crate::levels::{FLOOR_DB, Reading};

/// You talk while fabrial sends more than this. Between words it sends
/// nothing (the gate closes); your voice, mostly between -40 and -20 dBFS
/// on the mic, comes out 14 to 16 dB louder.
pub const TALKING_DB: f32 = -45.;
/// The fork is fullest when fabrial sends this (`loudness`).
pub const LOUDEST_DB: f32 = -10.;
/// The mic sent nothing for this long: it's gone (the headset is off).
const MIC_GONE_AFTER: Duration = Duration::from_secs(2);
/// The room is measured on the mic once you have been quiet this long, so
/// the end of your voice, as the level falls back, doesn't count.
const ROOM_AFTER_TALK: Duration = Duration::from_millis(1500);
/// The room's level is averaged over about this long.
const ROOM_SECONDS: f32 = 3.;
/// Bars of room noise: one per threshold the room is above, in dBFS. The
/// quiet room of the first take was at -84; voices nearby came in between
/// -69 and -48.
pub const NOISE_BARS_DB: [f32; 3] = [-70., -60., -50.];

#[derive(Default)]
pub struct Meter {
    room: Option<f32>,
    last_talk: Option<Instant>,
    last: Option<Instant>,
    /// The pieces last read (`Reading::pieces`), and when they changed.
    pieces: Option<u64>,
    mic_at: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    /// The mic sends sound: fabrial got some lately.
    pub mic_alive: bool,
    pub talking: bool,
    /// What fabrial sends, in dBFS.
    pub sent: f32,
    /// The room's level on the mic while you're quiet, in dBFS; None until
    /// it was measured.
    pub room: Option<f32>,
    /// 0 to 3: how noisy the room is (`NOISE_BARS_DB`).
    pub noise_bars: u8,
    /// The noise removal stepped aside, and when it tries again.
    pub light: bool,
    pub retry_in: Option<Duration>,
}

impl Meter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in a reading made at `now`.
    pub fn update(&mut self, r: &Reading, now: Instant) -> Status {
        if self.pieces != Some(r.pieces) {
            self.pieces = Some(r.pieces);
            self.mic_at = Some(now);
        }
        let mic_alive = self
            .mic_at
            .is_some_and(|t| now.duration_since(t) < MIC_GONE_AFTER);
        let sent = r.sent();
        let talking = sent > TALKING_DB;
        if talking {
            self.last_talk = Some(now);
        }
        let dt = self
            .last
            .map_or(0., |t| now.duration_since(t).as_secs_f32());
        self.last = Some(now);
        let quiet = self
            .last_talk
            .is_none_or(|t| now.duration_since(t) >= ROOM_AFTER_TALK);
        if quiet && r.mic > FLOOR_DB {
            self.room = Some(match self.room {
                None => r.mic,
                Some(room) => room + (1. - (-dt / ROOM_SECONDS).exp()) * (r.mic - room),
            });
        }
        let noise_bars = self.room.map_or(0, |room| {
            NOISE_BARS_DB.iter().filter(|&&db| room > db).count() as u8
        });
        Status {
            mic_alive,
            talking,
            sent,
            room: self.room,
            noise_bars,
            light: r.light,
            retry_in: r.retry_in,
        }
    }
}

/// How loud you talk, from 0 at `TALKING_DB` to 1 at `LOUDEST_DB`.
pub fn loudness(sent: f32) -> f32 {
    ((sent - TALKING_DB) / (LOUDEST_DB - TALKING_DB)).clamp(0., 1.)
}

/// How much the fork rings at a `loudness`: its near waves, then its far
/// ones, each 0 to 1.
pub fn waves(loudness: f32) -> (f32, f32) {
    (
        (loudness * 2.2).min(1.),
        (loudness * 2.2 - 1.2).clamp(0., 1.),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(mic: f32, sent: f32) -> Reading {
        Reading {
            mic,
            stages: vec![mic, sent],
            light: false,
            retry_in: None,
            pieces: 1,
        }
    }

    /// Twenty readings a second, as the tray reads them.
    fn run(m: &mut Meter, now: &mut Instant, secs: f32, mic: f32, sent: f32) -> Status {
        let mut s = m.update(&reading(mic, sent), *now);
        for _ in 0..(secs * 20.) as usize {
            *now += Duration::from_millis(50);
            s = m.update(&reading(mic, sent), *now);
        }
        s
    }

    #[test]
    fn talking_is_what_fabrial_sends() {
        let (mut m, mut now) = (Meter::new(), Instant::now());
        assert!(!run(&mut m, &mut now, 1., -80., FLOOR_DB).talking);
        assert!(run(&mut m, &mut now, 1., -30., -15.).talking);
        // Room noise the chain lets through, softened, isn't you.
        assert!(!run(&mut m, &mut now, 1., -55., -60.).talking);
    }

    #[test]
    fn the_mic_is_gone_when_nothing_comes() {
        let (mut m, mut now) = (Meter::new(), Instant::now());
        let mut r = reading(-60., FLOOR_DB);
        for _ in 0..60 {
            r.pieces += 1;
            assert!(m.update(&r, now).mic_alive);
            now += Duration::from_millis(50);
        }
        // Nothing new for over two seconds.
        assert!(!run(&mut m, &mut now, 2.5, -60., FLOOR_DB).mic_alive);
    }

    #[test]
    fn the_room_is_measured_between_phrases() {
        let (mut m, mut now) = (Meter::new(), Instant::now());
        // Nothing known before the mic sends anything.
        assert_eq!(run(&mut m, &mut now, 1., FLOOR_DB, FLOOR_DB).room, None);
        // A quiet room: no bars.
        let s = run(&mut m, &mut now, 10., -84., FLOOR_DB);
        assert!((s.room.unwrap() + 84.).abs() < 0.5);
        assert_eq!(s.noise_bars, 0);
        // Your voice doesn't count, nor its end.
        run(&mut m, &mut now, 5., -25., -10.);
        let s = run(&mut m, &mut now, 1., -40., FLOOR_DB);
        assert!((s.room.unwrap() + 84.).abs() < 0.5, "{:?}", s.room);
        // A coworker talking nearby, for a while: three bars.
        let s = run(&mut m, &mut now, 15., -48., FLOOR_DB);
        assert_eq!(s.noise_bars, 3, "{:?}", s.room);
        // A fan: one bar.
        let s = run(&mut m, &mut now, 20., -66., FLOOR_DB);
        assert_eq!(s.noise_bars, 1, "{:?}", s.room);
    }
}
