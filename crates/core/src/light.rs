//! When to go light. The chain's heavy stage, DeepFilterNet, costs little
//! on a quiet room and most when there are voices to remove: a loud
//! coworker behind you makes it run in full on every frame. A laptop that
//! overheats also slows its cores down, unevenly. Together, the chain's
//! runs can take longer than the output's margin: the output runs dry, and
//! the voice cuts in and out. In light mode the heavy stage steps aside: the
//! room comes through, but the voice stays whole.
//!
//! What counts is the gaps, not the load: on a take, a chain made twice as
//! slow took up to 74% of a core and never left a gap, while the call that
//! cut averaged 59% with runs of up to 105 ms. So the chain goes light at
//! the second gap within 2 s that it caused: the output ran dry while the
//! chain was busy, or right after a run that took longer than its audio. A
//! gap with an idle chain comes from elsewhere (the mic, the audio system),
//! and a lone gap is barely heard.
//!
//! It tries again 10 s later. A retry that fails within a minute doubles
//! the wait, up to a minute.

use std::time::{Duration, Instant};

/// A gap with the chain this busy, on average, is the chain's doing. On
/// the busiest stretch of a take, at full speed, it averaged up to 39%
/// over 10 s.
const BUSY: f32 = 0.35;
/// The average's time constant, in seconds of audio.
const AVERAGE_SECONDS: f32 = 0.5;
/// Two gaps the chain caused this close together send it light.
const GAPS_WITHIN: Duration = Duration::from_secs(2);
/// On a retry, the average starts here, near `BUSY`: a laptop still too
/// slow is caught at its first gaps, while the heavy stage warms up unheard.
const RETRY_FROM: f32 = 0.3;
/// Seconds of audio before the first decision: the first runs are slow,
/// and the output starts with a gap, anyway.
const SETTLE_SECONDS: f32 = 2.;
const FIRST_WAIT: Duration = Duration::from_secs(10);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// A retry that holds this long starts the waits over.
const HELD: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
pub(crate) enum Switch {
    Light,
    Full,
}

pub(crate) struct Governor {
    rate: f32,
    /// The chain's time over the audio's, averaged.
    load: f32,
    /// Seconds of audio run so far, up to `SETTLE_SECONDS`.
    seen: f32,
    /// The last gap the chain caused.
    last_gap: Option<Instant>,
    light_since: Option<Instant>,
    wait: Duration,
    retried_at: Option<Instant>,
}

impl Governor {
    pub fn new(rate: u32) -> Self {
        Self {
            rate: rate as f32,
            load: 0.,
            seen: 0.,
            last_gap: None,
            light_since: None,
            wait: FIRST_WAIT,
            retried_at: None,
        }
    }

    pub fn light(&self) -> bool {
        self.light_since.is_some()
    }

    /// When the heavy stage tries again, while it's light.
    pub fn retry_at(&self) -> Option<Instant> {
        self.light_since.map(|t| t + self.wait)
    }

    /// After the chain ran on `samples` in `took`, and whether the output
    /// ran dry since the last run: whether to switch.
    pub fn after_run(
        &mut self,
        samples: usize,
        took: Duration,
        ran_dry: bool,
        now: Instant,
    ) -> Option<Switch> {
        let secs = samples as f32 / self.rate;
        if secs == 0. {
            return None;
        }
        let ratio = took.as_secs_f32() / secs;
        let a = 1. - (-secs / AVERAGE_SECONDS).exp();
        self.load += a * (ratio - self.load);
        if self.seen < SETTLE_SECONDS {
            self.seen += secs;
            return None;
        }
        let mut too_slow = false;
        if ran_dry && (self.load > BUSY || ratio > 1.) {
            too_slow = self
                .last_gap
                .is_some_and(|t| now.duration_since(t) < GAPS_WITHIN);
            self.last_gap = Some(now);
        }
        match self.light_since {
            None if too_slow => {
                self.wait = match self.retried_at {
                    Some(t) if now.duration_since(t) < HELD => (self.wait * 2).min(LONGEST_WAIT),
                    _ => FIRST_WAIT,
                };
                self.light_since = Some(now);
                self.last_gap = None;
                Some(Switch::Light)
            }
            Some(t) if now.duration_since(t) >= self.wait => {
                self.light_since = None;
                self.retried_at = Some(now);
                self.load = RETRY_FROM;
                Some(Switch::Full)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = 1024;

    /// The audio's clock, and the switches so far with when they came.
    struct Sim {
        g: Governor,
        t0: Instant,
        clock: Duration,
        switches: Vec<(f32, Switch)>,
    }

    impl Sim {
        fn new() -> Self {
            let mut s = Sim {
                g: Governor::new(48_000),
                t0: Instant::now(),
                clock: Duration::ZERO,
                switches: Vec::new(),
            };
            s.run(5., 0.2, false);
            s
        }

        /// One block, taking `load` of its length; it leaves a gap when it
        /// takes longer than it lasts, or with `gap`.
        fn block(&mut self, load: f32, gap: bool) {
            let block = Duration::from_secs_f32(BLOCK as f32 / 48_000.);
            self.clock += block;
            let dry = gap || load > 1.;
            let now = self.t0 + self.clock;
            if let Some(s) = self.g.after_run(BLOCK, block.mul_f32(load), dry, now) {
                self.switches.push((self.clock.as_secs_f32(), s));
            }
        }

        /// `secs` of such blocks.
        fn run(&mut self, secs: f32, load: f32, gap: bool) {
            let end = self.clock + Duration::from_secs_f32(secs);
            while self.clock < end {
                self.block(load, gap);
            }
        }

        fn kinds(&self) -> Vec<&Switch> {
            self.switches.iter().map(|(_, s)| s).collect()
        }
    }

    #[test]
    fn a_chain_that_keeps_up_stays_full() {
        let mut s = Sim::new();
        // Gaps that come from elsewhere: the mic stalls, say.
        s.run(60., 0.1, true);
        for load in [0.2, 0.45, 0.9] {
            s.run(600., load, false);
        }
        // One slow run now and then, each leaving a lone gap.
        for _ in 0..30 {
            s.run(5., 0.2, false);
            s.block(1.5, false);
        }
        assert!(s.switches.is_empty(), "{:?}", s.switches);
    }

    #[test]
    fn gaps_from_a_slow_chain_go_light_then_retries_wait_longer() {
        let mut s = Sim::new();
        // Like the call that cut: the chain takes longer than the audio.
        s.run(0.2, 1.2, false);
        assert_eq!(s.kinds(), [&Switch::Light]);
        assert!(s.switches[0].0 - 5. < 0.1, "{:?}", s.switches);
        assert!(s.g.light());
        // Light, it is fast: 10 s on, it tries the heavy stage again, which
        // is still too slow and goes light again at once, for 20 s this time.
        s.run(40., 1.2, false);
        let times: Vec<_> = s.switches.iter().map(|(t, _)| t - 5.).collect();
        assert_eq!(
            s.kinds(),
            [
                &Switch::Light,
                &Switch::Full,
                &Switch::Light,
                &Switch::Full,
                &Switch::Light
            ]
        );
        assert!(times[2] - times[1] < 0.05, "{times:?}");
        assert!((times[3] - times[2] - 20.).abs() < 0.05, "{times:?}");
    }

    #[test]
    fn gaps_while_busy_go_light() {
        let mut s = Sim::new();
        // Busy, and gaps every half second: uneven runs, as on a laptop
        // that overheats.
        for _ in 0..4 {
            s.run(0.5, 0.6, false);
            s.block(0.6, true);
        }
        assert_eq!(s.kinds(), [&Switch::Light]);
    }

    #[test]
    fn a_retry_that_holds_starts_the_waits_over() {
        let mut s = Sim::new();
        s.run(1., 1.2, false);
        assert!(s.g.light());
        // The laptop cools down: the retry holds.
        s.run(80., 0.2, false);
        assert_eq!(s.kinds(), [&Switch::Light, &Switch::Full]);
        // Slow again, much later: light, and the first wait again.
        s.run(1., 1.2, false);
        s.run(11., 0.01, false);
        assert_eq!(
            s.kinds(),
            [&Switch::Light, &Switch::Full, &Switch::Light, &Switch::Full]
        );
        let t: Vec<_> = s.switches.iter().map(|(t, _)| *t).collect();
        assert!((t[3] - t[2] - 10.).abs() < 0.05, "{t:?}");
    }

    #[test]
    fn the_first_seconds_decide_nothing() {
        let mut s = Sim {
            g: Governor::new(48_000),
            t0: Instant::now(),
            clock: Duration::ZERO,
            switches: Vec::new(),
        };
        s.run(1.9, 1.5, true);
        assert!(s.switches.is_empty());
    }
}
