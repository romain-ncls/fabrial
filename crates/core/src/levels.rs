//! The levels the chain's thread measures for the meters (the tray icon,
//! the popup): the mic's, and each stage's output.
//!
//! They have a meter's ballistics: a level jumps up at once and falls back
//! at `FALL_DB_PER_S`, so a reader that looks now and then still sees the
//! peaks it missed. The worker writes them after each piece of audio;
//! other threads read them without locks. Each value is stored on its own,
//! so a reader may see one piece's mic with the next piece's stages, which
//! no meter can show anyway.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How fast a level falls back, in dB per second.
pub const FALL_DB_PER_S: f32 = 40.;
/// The lowest level, in dBFS: digital silence reads as this.
pub const FLOOR_DB: f32 = -120.;

pub struct Levels {
    start: Instant,
    /// The mic's level, then each stage's output's, in dBFS (f32 bits).
    db: Vec<AtomicU32>,
    light: AtomicBool,
    /// When the heavy stage tries again, in ms since `start`. 0: never.
    retry_ms: AtomicU64,
    pieces: AtomicU64,
}

/// The levels, as a reader gets them.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    /// The mic's level, in dBFS.
    pub mic: f32,
    /// Each stage's output level, in dBFS, in the chain's order.
    pub stages: Vec<f32>,
    /// The heavy stage stepped aside (`live`'s light mode).
    pub light: bool,
    /// While light: how long until it tries again.
    pub retry_in: Option<Duration>,
    /// Pieces of audio measured so far: unchanged, nothing new came.
    pub pieces: u64,
}

impl Reading {
    /// What fabrial sends: the last stage's level.
    pub fn sent(&self) -> f32 {
        self.stages.last().copied().unwrap_or(self.mic)
    }
}

impl Levels {
    pub(crate) fn new(stages: usize) -> Self {
        Self {
            start: Instant::now(),
            db: (0..=stages)
                .map(|_| AtomicU32::new(FLOOR_DB.to_bits()))
                .collect(),
            light: AtomicBool::new(false),
            retry_ms: AtomicU64::new(0),
            pieces: AtomicU64::new(0),
        }
    }

    /// After the chain ran on a piece of `samples` samples at `rate`: the
    /// mic's energy (sum of squares), then each stage's output's.
    pub(crate) fn update(&self, samples: usize, rate: u32, mic: f32, stages: &[f32]) {
        let fall = FALL_DB_PER_S * samples as f32 / rate as f32;
        let n = samples.max(1) as f32;
        for (slot, &energy) in self.db.iter().zip(std::iter::once(&mic).chain(stages)) {
            let before = f32::from_bits(slot.load(Relaxed));
            slot.store(power_db(energy / n).max(before - fall).to_bits(), Relaxed);
        }
        self.pieces.fetch_add(1, Relaxed);
    }

    /// Digital silence passed on without running the chain: every level
    /// falls.
    pub(crate) fn silence(&self, samples: usize, rate: u32) {
        let fall = FALL_DB_PER_S * samples as f32 / rate as f32;
        for slot in &self.db {
            let before = f32::from_bits(slot.load(Relaxed));
            slot.store((before - fall).max(FLOOR_DB).to_bits(), Relaxed);
        }
        self.pieces.fetch_add(1, Relaxed);
    }

    /// Whether the heavy stage stepped aside, and when it tries again.
    pub(crate) fn set_light(&self, light: bool, retry_at: Option<Instant>) {
        self.light.store(light, Relaxed);
        let ms = retry_at.map_or(0, |t| t.duration_since(self.start).as_millis() as u64 + 1);
        self.retry_ms.store(ms, Relaxed);
    }

    pub fn read(&self) -> Reading {
        let mut db = self.db.iter().map(|s| f32::from_bits(s.load(Relaxed)));
        let mic = db.next().unwrap_or(FLOOR_DB);
        let light = self.light.load(Relaxed);
        let retry_in = match (light, self.retry_ms.load(Relaxed)) {
            (true, ms) if ms > 0 => {
                // Past (the chain stopped running, the mic muted): no
                // countdown stuck at 0.
                let at = self.start + Duration::from_millis(ms - 1);
                at.checked_duration_since(Instant::now())
                    .filter(|d| !d.is_zero())
            }
            _ => None,
        };
        Reading {
            mic,
            stages: db.collect(),
            light,
            retry_in,
            pieces: self.pieces.load(Relaxed),
        }
    }
}

/// Mean square to dBFS (a full-scale square wave is 0 dBFS).
pub(crate) fn power_db(p: f32) -> f32 {
    if p > 0. {
        (10. * p.log10()).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn a_level_jumps_up_then_falls_back_slowly() {
        let l = Levels::new(1);
        assert_eq!(l.read().mic, FLOOR_DB);
        // A sine at 0.3: mean square 0.045, -13.5 dBFS.
        let n = 960;
        l.update(n, RATE, 0.045 * n as f32, &[0.]);
        let r = l.read();
        assert!((r.mic + 13.47).abs() < 0.01, "{}", r.mic);
        assert_eq!(r.stages, [FLOOR_DB]);
        assert_eq!(r.sent(), FLOOR_DB);
        // Half a second of silence, through the chain or idle: 20 dB down.
        for _ in 0..12 {
            l.update(n, RATE, 0., &[0.]);
            l.silence(n, RATE);
        }
        let r = l.read();
        assert!(
            (r.mic + 13.47 + 0.48 * FALL_DB_PER_S).abs() < 0.01,
            "{}",
            r.mic
        );
        assert_eq!(r.pieces, 25);
        // It never falls below the floor.
        for _ in 0..1000 {
            l.silence(n, RATE);
        }
        assert_eq!(l.read().mic, FLOOR_DB);
    }

    #[test]
    fn light_says_when_it_tries_again() {
        let l = Levels::new(1);
        let now = Instant::now();
        l.set_light(true, Some(now + Duration::from_secs(10)));
        let r = l.read();
        assert!(r.light);
        let left = r.retry_in.unwrap();
        assert!(left > Duration::from_secs(9) && left <= Duration::from_secs(10));
        l.set_light(false, None);
        let r = l.read();
        assert!(!r.light && r.retry_in.is_none());
    }
}
