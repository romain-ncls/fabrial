//! Running a chain live, between the system's audio callbacks.
//!
//! The system's audio thread must never wait, or every app's sound
//! stutters. So it only copies samples in and out of two lock-free ring
//! buffers, and a worker thread runs the chain between them. DeepFilterNet
//! can then take a millisecond, or allocate, without holding up the audio.
//!
//! ```text
//! audio thread: Input::push ──→ ring ──→ worker: chain ──→ ring ──→ Output::pull
//! ```
//!
//! The cost is a little delay: the output stays a margin behind, so the
//! worker has time to finish each block before it is due. The margin is at
//! least the size of the block the system asks for. When the worker is late
//! anyway, the output plays silence until the margin is back (a "gap").
//! When nothing reads the output for a while, what piled up is dropped, so
//! the delay doesn't grow. A smaller backlog that lasts a whole second is
//! dropped too.
//!
//! While the mic sends digital silence (muted, say) for over a second, the
//! chain has settled on silence too, so the worker stops running it and
//! passes the silence on. It runs again on the first sample of sound.
//!
//! When the computer is busy, an ordinary thread waits its turn and the
//! output runs dry. So the caller can raise the worker's priority, once
//! its chain is built (on Linux: real-time, as the audio system's own
//! threads run). A real-time thread that runs too long without pausing is
//! stopped by the system (rtkit allows 200 ms), so the worker hands the
//! chain a backlog in pieces and pauses briefly at least every 50 ms.
//!
//! Priority doesn't help when the core itself slows down (a laptop that
//! overheats): the chain then takes longer than the audio lasts. So the
//! worker times each run, and when the chain gets too slow its heavy stage
//! steps aside for a while (`light`): the noise comes through, but the
//! voice doesn't cut.
//!
//! None of this is tied to an audio system: PipeWire's streams call it on
//! Linux, and other systems' callbacks can later.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::levels::{Levels, Reading};
use crate::light::{self, Governor};
use crate::recorder::{self, RecordOptions};
use crate::{Chain, ChainFile};

/// How much each ring holds, in seconds.
const RING_SECONDS: usize = 2;

/// After this many seconds of digital silence in a row, the chain stops
/// running until sound comes back.
const IDLE_AFTER_SECONDS: usize = 1;

/// The most the chain gets at once, in ms of audio: more than a block, so
/// blocks aren't split, and short enough to run in a few ms.
const PIECE_MS: usize = 50;

/// The worker pauses this often at least, for `PAUSE`, even with a
/// backlog: a real-time thread must not run 200 ms without a pause.
const PAUSE_EVERY: Duration = Duration::from_millis(50);
const PAUSE: Duration = Duration::from_micros(100);

/// What the threads count, shared between them. Samples unless noted.
#[derive(Default)]
struct Counters {
    captured: AtomicU64,
    /// Input lost because the worker was too far behind.
    dropped: AtomicU64,
    processed: AtomicU64,
    /// Time the worker spent in the chain, in ns.
    busy_ns: AtomicU64,
    /// Digital silence passed on without running the chain.
    idle: AtomicU64,
    /// Run in light mode: the heavy stage stepped aside.
    light: AtomicU64,
    /// The longest single run of the chain since the last `Live::stats`.
    worst_ns: AtomicU64,
    played: AtomicU64,
    /// Times the output ran dry.
    gaps: AtomicU64,
    /// Output dropped to keep the delay down, or because nothing read it.
    skipped: AtomicU64,
    /// Output waiting, at the last read.
    waiting: AtomicU64,
    /// The size of the last read.
    block: AtomicU64,
}

/// A snapshot of the counters. Totals since the start, except `worst`.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub captured: u64,
    pub dropped: u64,
    pub processed: u64,
    pub busy: Duration,
    /// The longest single run of the chain since the previous snapshot.
    pub worst: Duration,
    /// Digital silence passed on without running the chain.
    pub idle: u64,
    /// Run in light mode, the heavy stage stepped aside (`light`).
    pub light: u64,
    pub played: u64,
    pub gaps: u64,
    pub skipped: u64,
    /// Processed samples waiting for the output, at its last read.
    pub waiting: u64,
    /// How many samples the output's last read asked for.
    pub block: u64,
}

/// The control side: stats, and stopping the worker (on drop).
pub struct Live {
    pub rate: u32,
    /// The chain's own delay, in samples.
    pub chain_latency: usize,
    counters: Arc<Counters>,
    levels: Arc<Levels>,
    apps: Apps,
    tap: Mutex<Option<Tap>>,
    recording: Switch,
    stop: Arc<AtomicBool>,
    worker: Option<(Thread, Join)>,
    recorder: Option<JoinHandle<()>>,
}

/// The worker's code, for `Worker::spawn` to run on a new thread.
pub type Body = Box<dyn FnOnce() + Send>;
/// Waits for the worker's thread to end.
pub type Join = Box<dyn FnOnce() + Send>;

/// How the worker's thread starts, and what raises its priority. The
/// default starts a plain thread and leaves its priority alone. An audio
/// system can start the thread itself, so that it may raise it (on Linux,
/// PipeWire's realtime module only raises threads it started).
pub struct Worker {
    /// Runs the body on a new thread.
    pub spawn: Box<dyn FnOnce(Body) -> Result<Join>>,
    /// Runs on the worker once its chain is built, before any audio.
    pub ready: Box<dyn FnOnce() + Send>,
}

impl Default for Worker {
    fn default() -> Self {
        Worker {
            spawn: Box::new(|body| {
                let handle = thread::Builder::new()
                    .name("fabrial-chain".into())
                    .spawn(body)
                    .context("starting the chain's thread")?;
                Ok(Box::new(move || {
                    let _ = handle.join();
                }))
            }),
            ready: Box::new(|| {}),
        }
    }
}

/// The audio thread's side of the input. Never waits or allocates.
pub struct Input {
    tx: Producer<f32>,
    worker: Thread,
    counters: Arc<Counters>,
}

/// The audio thread's side of the output. Never waits or allocates.
pub struct Output {
    rx: Consumer<f32>,
    counters: Arc<Counters>,
    margin: usize,
    filling: bool,
    /// One second of samples: how long a backlog must last to be dropped.
    second: usize,
    /// The least that waited at a read, and the samples read, this second.
    least: usize,
    read: usize,
}

/// How the worker runs its chain.
#[derive(Default)]
pub struct Options {
    /// The least delay the output keeps, in samples.
    pub margin: usize,
    /// Where and how calls are recorded (`recorder`); None, never.
    pub record: Option<RecordOptions>,
    /// Whether calls are recorded at the start (`Live::recording`).
    pub recording: bool,
    /// Never go light (`light`), however slow the chain gets. For tests.
    pub no_light: bool,
    /// Makes the chain this many times slower (1 or less: as it is), as on
    /// a laptop that overheats. For tests.
    pub slower: f32,
}

/// Starts the worker thread with `file`'s chain.
pub fn start(file: ChainFile, worker: Worker, opts: Options) -> Result<(Live, Input, Output)> {
    let Options {
        margin,
        record,
        recording,
        no_light,
        slower,
    } = opts;
    let recording = Switch::new(recording);
    let rate = file.rate;
    let levels = Arc::new(Levels::new(file.stages.len()));
    let capacity = rate as usize * RING_SECONDS;
    let (in_tx, mut in_rx) = RingBuffer::<f32>::new(capacity);
    let (mut out_tx, out_rx) = RingBuffer::<f32>::new(capacity);
    let counters = Arc::<Counters>::default();
    let stop = Arc::new(AtomicBool::new(false));
    // The worker hands the recorder (mic, output) pairs; pairs it can't
    // hand over are counted in `lost`.
    let lost = Arc::new(AtomicU64::new(0));
    let (mut pairs_tx, pairs_rx) = match record {
        Some(_) => {
            let (tx, rx) = RingBuffer::<[f32; 2]>::new(capacity);
            (Some(tx), Some(rx))
        }
        None => (None, None),
    };
    // While a popup watches (`Tap`), the worker hands it (mic, output)
    // pairs too, for the spectrum; what doesn't fit is dropped.
    let (mut tap_tx, tap_rx) = RingBuffer::<[f32; 2]>::new(rate as usize / 2);
    let tapping = Arc::new(AtomicBool::new(false));

    // The chain is built on the worker: DeepFilterNet's model can't move
    // between threads.
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let Worker { spawn, ready } = worker;
    let join = {
        let counters = counters.clone();
        let levels = levels.clone();
        let tapping = tapping.clone();
        let recording = recording.clone();
        let stop = stop.clone();
        let lost = lost.clone();
        spawn(Box::new(move || {
            let mut chain = match Chain::new(file) {
                Ok(c) => {
                    let _ = ready_tx.send(Ok((c.latency(), thread::current())));
                    c
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            // After the chain is built: loading DeepFilterNet's model
            // takes longer than a real-time thread may run.
            ready();
            let mut governor = (!no_light && chain.can_lighten()).then(|| Governor::new(rate));
            // Gaps the output counted, at the last run.
            let mut gaps = 0;
            let piece = (rate as usize * PIECE_MS / 1000).max(1);
            let mut buf = vec![0f32; piece];
            // The mic's samples, kept for the recorder and the tap before
            // the chain overwrites them.
            let mut mic = vec![0f32; piece];
            // Each stage's output energy, for the meters (`levels`).
            let mut energy = vec![0f32; chain.len()];
            let idle_after = rate as usize * IDLE_AFTER_SECONDS;
            // Digital silence in a row, in samples.
            let mut zeros = 0usize;
            let mut paused = Instant::now();
            while !stop.load(Relaxed) {
                if paused.elapsed() >= PAUSE_EVERY {
                    thread::sleep(PAUSE);
                    paused = Instant::now();
                }
                let n = in_rx.slots().min(piece);
                if n == 0 {
                    // Input::push wakes it; the timeout is only so it
                    // notices `stop`.
                    thread::park_timeout(Duration::from_millis(50));
                    continue;
                }
                let buf = &mut buf[..n];
                in_rx.pop_entire_slice(buf).expect("slots were counted");
                let tap = tapping.load(Relaxed);
                let record = pairs_tx.is_some() && recording.get();
                if record || tap {
                    mic[..n].copy_from_slice(buf);
                }
                let silent = buf.iter().all(|&s| s == 0.);
                if silent && zeros >= idle_after {
                    // `buf` already holds the silence the chain would send.
                    counters.idle.fetch_add(n as u64, Relaxed);
                    levels.silence(n, rate);
                } else {
                    let t = Instant::now();
                    let mic_energy = buf.iter().map(|x| x * x).sum::<f32>();
                    energy.fill(0.);
                    chain.process_metered(buf, &mut energy);
                    if slower > 1. {
                        // Busy, as a slower core would be, and pausing as
                        // the loop does.
                        let until = t + t.elapsed().mul_f32(slower);
                        while Instant::now() < until {
                            if paused.elapsed() >= PAUSE_EVERY {
                                thread::sleep(PAUSE);
                                paused = Instant::now();
                            }
                            std::hint::spin_loop();
                        }
                    }
                    let took = t.elapsed();
                    let ns = took.as_nanos() as u64;
                    counters.busy_ns.fetch_add(ns, Relaxed);
                    counters.worst_ns.fetch_max(ns, Relaxed);
                    levels.update(n, rate, mic_energy, &energy);
                    if let Some(g) = &mut governor {
                        if g.light() {
                            counters.light.fetch_add(n as u64, Relaxed);
                        }
                        let now_gaps = counters.gaps.load(Relaxed);
                        let ran_dry = now_gaps != gaps;
                        gaps = now_gaps;
                        match g.after_run(n, took, ran_dry, Instant::now()) {
                            Some(light::Switch::Light) => chain.set_light(true),
                            Some(light::Switch::Full) => chain.set_light(false),
                            None => {}
                        }
                        levels.set_light(g.light(), g.retry_at());
                    }
                }
                zeros = if silent { zeros.saturating_add(n) } else { 0 };
                let (_, left) = out_tx.push_partial_slice(buf);
                counters.skipped.fetch_add(left.len() as u64, Relaxed);
                if let Some(tx) = pairs_tx.as_mut().filter(|_| record) {
                    let room = tx.slots().min(n);
                    if let Ok(chunk) = tx.write_chunk_uninit(room) {
                        chunk.fill_from_iter(mic.iter().zip(buf.iter()).map(|(&m, &o)| [m, o]));
                    }
                    lost.fetch_add((n - room) as u64, Relaxed);
                }
                if tap {
                    let room = tap_tx.slots().min(n);
                    if let Ok(chunk) = tap_tx.write_chunk_uninit(room) {
                        chunk.fill_from_iter(mic.iter().zip(buf.iter()).map(|(&m, &o)| [m, o]));
                    }
                }
                // Last: once counted, the output, the recorder and the tap
                // have them.
                counters.processed.fetch_add(n as u64, Relaxed);
            }
        }))?
    };
    let (chain_latency, thread) = match ready_rx.recv() {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            join();
            return Err(e);
        }
        Err(_) => {
            join();
            return Err(anyhow!("the chain's thread stopped while starting"));
        }
    };

    let input = Input {
        tx: in_tx,
        worker: thread.clone(),
        counters: counters.clone(),
    };
    let output = Output {
        rx: out_rx,
        counters: counters.clone(),
        margin,
        filling: true,
        second: rate as usize,
        least: usize::MAX,
        read: 0,
    };
    let apps = Apps::default();
    let recorder = match (record, pairs_rx) {
        (Some(opts), Some(rx)) => {
            let listening = {
                let apps = apps.clone();
                move || !apps.get().is_empty()
            };
            let link = recorder::Link {
                pairs: rx,
                recording: recording.clone(),
                listening,
                lost,
                stop: stop.clone(),
            };
            match recorder::spawn(opts, rate, chain_latency, link) {
                Ok(r) => Some(r),
                Err(e) => {
                    stop.store(true, Relaxed);
                    thread.unpark();
                    join();
                    return Err(e);
                }
            }
        }
        _ => None,
    };
    let live = Live {
        rate,
        chain_latency,
        counters,
        levels,
        apps,
        tap: Mutex::new(Some(Tap {
            rx: tap_rx,
            on: tapping,
        })),
        recording,
        stop,
        worker: Some((thread, join)),
        recorder,
    };
    Ok((live, input, output))
}

/// The apps reading fabrial's mic, by name, as the audio system reports
/// them. Shared between threads; the audio system's side sets it.
#[derive(Clone, Default)]
pub struct Apps(Arc<Mutex<Vec<String>>>);

impl Apps {
    pub fn get(&self) -> Vec<String> {
        self.0.lock().map(|a| a.clone()).unwrap_or_default()
    }

    pub fn set(&self, apps: Vec<String>) {
        if let Ok(mut a) = self.0.lock() {
            *a = apps;
        }
    }
}

/// An on/off setting any thread can flip, the worker and the recorder
/// follow: recording calls.
#[derive(Clone, Default)]
pub struct Switch(Arc<AtomicBool>);

impl Switch {
    pub fn new(on: bool) -> Self {
        Self(Arc::new(AtomicBool::new(on)))
    }

    pub fn get(&self) -> bool {
        self.0.load(Relaxed)
    }

    pub fn set(&self, on: bool) {
        self.0.store(on, Relaxed);
    }
}

/// The mic's samples and the output's, in pairs, for the spectrum. The
/// worker only hands them over while `watch(true)`: while a popup looks.
pub struct Tap {
    rx: Consumer<[f32; 2]>,
    on: Arc<AtomicBool>,
}

impl Tap {
    pub fn watch(&self, on: bool) {
        self.on.store(on, Relaxed);
    }

    /// Hands the pairs that came since the last call to `f`, in order.
    pub fn drain(&mut self, mut f: impl FnMut(f32, f32)) {
        let n = self.rx.slots();
        if let Ok(chunk) = self.rx.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            for &[mic, out] in a.iter().chain(b) {
                f(mic, out);
            }
            chunk.commit_all();
        }
    }
}

/// The worker's levels and counters, and the apps listening, for other
/// threads: the tray icon, the popup. Reading never disturbs the worker.
#[derive(Clone)]
pub struct Probe {
    pub rate: u32,
    chain_latency: usize,
    counters: Arc<Counters>,
    levels: Arc<Levels>,
    apps: Apps,
    recording: Switch,
}

impl Probe {
    pub fn levels(&self) -> Reading {
        self.levels.read()
    }

    /// The apps reading fabrial's mic.
    pub fn apps(&self) -> Vec<String> {
        self.apps.get()
    }

    /// Calls are recorded.
    pub fn recording(&self) -> bool {
        self.recording.get()
    }

    /// Samples captured from the mic so far: unchanged, it sends nothing.
    pub fn captured(&self) -> u64 {
        self.counters.captured.load(Relaxed)
    }

    /// The time spent in the chain so far.
    pub fn busy(&self) -> Duration {
        Duration::from_nanos(self.counters.busy_ns.load(Relaxed))
    }

    /// Samples apps read from the output so far: unchanged, no app listens.
    pub fn played(&self) -> u64 {
        self.counters.played.load(Relaxed)
    }

    /// How late fabrial's mic is on the one it reads: the chain's delay,
    /// and what waits for the output on top of the block being read.
    pub fn delay(&self) -> Duration {
        let waiting = self.counters.waiting.load(Relaxed);
        let block = self.counters.block.load(Relaxed);
        let samples = self.chain_latency as u64 + waiting.saturating_sub(block);
        Duration::from_secs_f64(samples as f64 / f64::from(self.rate))
    }

    /// Times the output ran dry so far.
    pub fn gaps(&self) -> u64 {
        self.counters.gaps.load(Relaxed)
    }
}

impl Live {
    pub fn probe(&self) -> Probe {
        Probe {
            rate: self.rate,
            chain_latency: self.chain_latency,
            counters: self.counters.clone(),
            levels: self.levels.clone(),
            apps: self.apps.clone(),
            recording: self.recording.clone(),
        }
    }

    /// Where the audio system says which apps read fabrial's mic.
    pub fn apps(&self) -> Apps {
        self.apps.clone()
    }

    /// Whether calls are recorded: on and off while it runs. Without
    /// `Options::record`, nothing is recorded either way.
    pub fn recording(&self) -> Switch {
        self.recording.clone()
    }

    /// The pairs for the spectrum; there is one, for whoever takes it
    /// first.
    pub fn take_tap(&self) -> Option<Tap> {
        self.tap.lock().ok()?.take()
    }

    pub fn stats(&self) -> Stats {
        let c = &self.counters;
        Stats {
            captured: c.captured.load(Relaxed),
            dropped: c.dropped.load(Relaxed),
            processed: c.processed.load(Relaxed),
            busy: Duration::from_nanos(c.busy_ns.load(Relaxed)),
            worst: Duration::from_nanos(c.worst_ns.swap(0, Relaxed)),
            idle: c.idle.load(Relaxed),
            light: c.light.load(Relaxed),
            played: c.played.load(Relaxed),
            gaps: c.gaps.load(Relaxed),
            skipped: c.skipped.load(Relaxed),
            waiting: c.waiting.load(Relaxed),
            block: c.block.load(Relaxed),
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some((thread, join)) = self.worker.take() {
            thread.unpark();
            join();
        }
        // Last, so it gets everything the worker handed over, and closes
        // the call's files.
        if let Some(r) = self.recorder.take() {
            let _ = r.join();
        }
    }
}

impl Input {
    /// Hands captured samples to the chain.
    pub fn push(&mut self, samples: impl ExactSizeIterator<Item = f32>) {
        let n = samples.len();
        let room = self.tx.slots().min(n);
        if let Ok(chunk) = self.tx.write_chunk_uninit(room) {
            chunk.fill_from_iter(samples);
        }
        self.counters.captured.fetch_add(n as u64, Relaxed);
        self.counters.dropped.fetch_add((n - room) as u64, Relaxed);
        self.worker.unpark();
    }
}

impl Output {
    /// Gives the next `n` processed samples to `write`, in order. Plays
    /// silence while the worker is behind.
    pub fn pull(&mut self, n: usize, mut write: impl FnMut(f32)) {
        let margin = self.margin.max(n);
        let mut waiting = self.rx.slots();
        self.counters.waiting.store(waiting as u64, Relaxed);
        self.counters.block.store(n as u64, Relaxed);
        self.counters.played.fetch_add(n as u64, Relaxed);

        if self.filling {
            if waiting < n + margin {
                (0..n).for_each(|_| write(0.));
                return;
            }
            self.filling = false;
        }
        // Normally `margin` to `margin + 2n` wait here. More means nothing
        // read the output for a while: drop the oldest at once.
        if waiting > margin + 3 * n {
            let skip = waiting - (margin + n);
            if let Ok(chunk) = self.rx.read_chunk(skip) {
                chunk.commit_all();
            }
            self.counters.skipped.fetch_add(skip as u64, Relaxed);
            waiting -= skip;
        }
        // A smaller backlog that lasts (after the graph paused, say) is
        // dropped too, once a second at most, so the delay comes back down.
        self.least = self.least.min(waiting);
        self.read += n;
        if self.read >= self.second {
            if self.least > margin + 2 * n {
                let skip = self.least - (margin + n);
                if let Ok(chunk) = self.rx.read_chunk(skip) {
                    chunk.commit_all();
                }
                self.counters.skipped.fetch_add(skip as u64, Relaxed);
                waiting -= skip;
            }
            self.least = usize::MAX;
            self.read = 0;
        }
        let take = waiting.min(n);
        if let Ok(chunk) = self.rx.read_chunk(take) {
            chunk.into_iter().for_each(&mut write);
        }
        if take < n {
            (take..n).for_each(|_| write(0.));
            self.counters.gaps.fetch_add(1, Relaxed);
            self.filling = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq_chain() -> ChainFile {
        toml::from_str(
            r#"
            name = "test"
            rate = 48000
            [[stage]]
            type = "equalizer"
            bands = [{ type = "bell", mode = "bwc-bt", frequency = 1000, gain = 6, q = 1, slope = 2 }]
            [[stage]]
            type = "limiter"
            "#,
        )
        .unwrap()
    }

    fn margin(margin: usize) -> Options {
        Options {
            margin,
            ..Options::default()
        }
    }

    /// Plays the audio thread: pushes blocks, lets the worker run, pulls.
    /// The output must be the offline result, delayed by a fixed amount.
    #[test]
    fn output_is_the_chain_delayed() {
        let x: Vec<f32> = (0..48_000)
            .map(|i| 1.5 * ((i as f32 * 0.031).sin() + 0.3 * (i as f32 * 0.29).sin()))
            .collect();
        let mut offline = x.clone();
        let mut chain = Chain::new(eq_chain()).unwrap();
        chain.process(&mut offline);

        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(480)).unwrap();
        let block = 256;
        let mut y = Vec::new();
        for b in x.chunks(block) {
            input.push(b.iter().copied());
            // The worker needs a moment, like it gets between callbacks.
            let t = Instant::now();
            while live.stats().processed < live.stats().captured
                && t.elapsed() < Duration::from_secs(1)
            {
                thread::yield_now();
            }
            output.pull(b.len(), |s| y.push(s));
        }
        let stats = live.stats();
        assert_eq!(stats.gaps, 0);
        assert_eq!(stats.dropped, 0);

        // Find where the output starts, then compare sample by sample.
        let delay = y.iter().position(|&s| s != 0.).unwrap();
        let first = offline.iter().position(|&s| s != 0.).unwrap();
        let shift = delay - first;
        for i in 0..y.len() - shift {
            assert_eq!(y[i + shift], offline[i], "sample {i}");
        }
        // The margin, rounded up to whole blocks.
        assert!(shift >= 480 && shift < 480 + block, "shift {shift}");
    }

    /// The meters see the mic and each stage's output.
    #[test]
    fn the_probe_reads_the_levels() {
        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        let probe = live.probe();
        assert_eq!(probe.levels().pieces, 0);
        // A sine at 0.3: -13.5 dBFS.
        let x: Vec<f32> = (0..9600).map(|i| 0.3 * (i as f32 * 0.031).sin()).collect();
        for b in x.chunks(480) {
            input.push(b.iter().copied());
            while live.stats().processed < live.stats().captured {
                thread::yield_now();
            }
            output.pull(b.len(), |_| {});
        }
        let r = probe.levels();
        assert!(r.pieces > 0);
        assert!((r.mic + 13.5).abs() < 0.5, "{r:?}");
        // The EQ's bell is at 1 kHz, the sine at 237 Hz: about as loud after.
        assert_eq!(r.stages.len(), 2);
        assert!(r.stages.iter().all(|&db| (db + 13.5).abs() < 3.), "{r:?}");
        assert!(!r.light && r.retry_in.is_none());
        assert_eq!(probe.captured(), 9600);
    }

    /// The tap gets pairs only while watched: the mic's and the output's.
    #[test]
    fn the_tap_hands_pairs_while_watched() {
        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        let mut tap = live.take_tap().unwrap();
        assert!(live.take_tap().is_none(), "one tap only");
        let mut run = |blocks: usize| {
            for _ in 0..blocks {
                input.push((0..480).map(|i| 0.1 * (i as f32 * 0.05).sin()));
                while live.stats().processed < live.stats().captured {
                    thread::yield_now();
                }
                output.pull(480, |_| {});
            }
        };
        let count = |tap: &mut Tap| {
            let (mut n, mut mic) = (0, 0f32);
            tap.drain(|m, _| {
                n += 1;
                mic = mic.max(m.abs());
            });
            (n, mic)
        };
        run(10);
        assert_eq!(count(&mut tap).0, 0);
        tap.watch(true);
        run(10);
        let (n, mic) = count(&mut tap);
        assert_eq!(n, 4800);
        assert!((mic - 0.1).abs() < 0.01, "{mic}");
        tap.watch(false);
        run(10);
        assert_eq!(count(&mut tap).0, 0);
    }

    /// Sound, two seconds of digital silence, sound: the chain idles for
    /// part of the silence, and the output still matches it.
    #[test]
    fn digital_silence_idles_the_chain() {
        let sound = |i: usize| 0.3 * (i as f32 * 0.031).sin();
        let x: Vec<f32> = (0..48_000)
            .map(sound)
            .chain(std::iter::repeat_n(0., 96_000))
            .chain((0..48_000).map(sound))
            .collect();
        let mut offline = x.clone();
        Chain::new(eq_chain()).unwrap().process(&mut offline);

        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        let block = 480;
        let mut y = Vec::new();
        for b in x.chunks(block) {
            input.push(b.iter().copied());
            while live.stats().processed < live.stats().captured {
                thread::yield_now();
            }
            output.pull(b.len(), |s| y.push(s));
        }
        let stats = live.stats();
        assert_eq!(stats.gaps, 0);
        // One second of the silence runs the chain, the other is passed on.
        assert_eq!(stats.idle, 48_000);

        let shift = y.iter().position(|&s| s != 0.).unwrap()
            - offline.iter().position(|&s| s != 0.).unwrap();
        for i in 0..y.len() - shift {
            let d = (y[i + shift] - offline[i]).abs();
            assert!(d < 1e-6, "sample {i}: {} vs {}", y[i + shift], offline[i]);
        }
    }

    #[test]
    fn a_late_worker_leaves_a_gap_then_recovers() {
        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        let mut sink = |_| {};
        // Two blocks in: enough to start (a block plus the margin, which is
        // at least a block), and to play twice. The third read finds nothing.
        for _ in 0..2 {
            input.push([0.1f32; 128].into_iter());
        }
        while live.stats().processed < 256 {
            thread::yield_now();
        }
        output.pull(128, &mut sink);
        output.pull(128, &mut sink);
        assert_eq!(live.stats().gaps, 0);
        output.pull(128, &mut sink);
        assert_eq!(live.stats().gaps, 1);
        // The worker catches up: the output fills, then plays again.
        for _ in 0..4 {
            input.push([0.1f32; 128].into_iter());
        }
        while live.stats().processed < 768 {
            thread::yield_now();
        }
        output.pull(128, &mut sink);
        output.pull(128, &mut sink);
        assert_eq!(live.stats().gaps, 1);
    }

    #[test]
    fn a_lasting_backlog_is_dropped() {
        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        let settle = |live: &Live| {
            while live.stats().processed < live.stats().captured {
                thread::yield_now();
            }
        };
        // Three blocks pile up, as when the graph pauses the output: two
        // more than the margin (one block) needs, not enough to drop at once.
        for _ in 0..3 {
            input.push([0.1f32; 128].into_iter());
        }
        // Then a bit over a second of steady blocks.
        for _ in 0..400 {
            input.push([0.1f32; 128].into_iter());
            settle(&live);
            output.pull(128, |_| {});
        }
        let s = live.stats();
        assert_eq!(s.gaps, 0);
        assert_eq!(s.skipped, 256);
        assert_eq!(s.waiting, 256);
    }

    #[test]
    fn what_piles_up_is_dropped() {
        let (live, mut input, mut output) =
            start(eq_chain(), Worker::default(), margin(0)).unwrap();
        for _ in 0..100 {
            input.push([0.1f32; 128].into_iter());
        }
        while live.stats().processed < 12_800 {
            thread::yield_now();
        }
        let mut sink = |_| {};
        output.pull(128, &mut sink);
        let s = live.stats();
        assert_eq!(s.skipped, 12_800 - 256);
        assert_eq!(s.gaps, 0);
    }

    /// Runs a recording fabrial on silence, a second of sound, silence, its
    /// output read throughout, with or without an app linked to it. The
    /// call folders it made, in `dir`.
    fn record(dir: &std::path::Path, app: bool, on: bool) -> Vec<std::path::PathBuf> {
        let _ = std::fs::remove_dir_all(dir);
        let record = RecordOptions {
            dir: dir.to_path_buf(),
            max_bytes: u64::MAX,
            chain_text: "the chain".into(),
        };
        // Silence (two seconds: the recorder keeps the last one, whatever
        // happened in the first blocks), a second of sound, silence.
        let x: Vec<f32> = std::iter::repeat_n(0., 96_000)
            .chain((0..48_000).map(|i| 0.3 * (i as f32 * 0.031 + 0.5).sin()))
            .chain(std::iter::repeat_n(0., 96_000))
            .collect();
        let (live, mut input, mut output) = start(
            eq_chain(),
            Worker::default(),
            Options {
                record: Some(record),
                recording: on,
                ..margin(0)
            },
        )
        .unwrap();
        if app {
            live.apps().set(vec!["an app".into()]);
        }
        for b in x.chunks(480) {
            input.push(b.iter().copied());
            while live.stats().processed < live.stats().captured {
                thread::yield_now();
            }
            // PipeWire reads fabrial's mic whether an app is linked or not.
            output.pull(b.len(), |_| {});
            // About ten times real time: the recorder empties its ring every
            // 20 ms, and a mic never sends seconds of audio at once.
            thread::sleep(Duration::from_millis(1));
        }
        // Closing ends the call and its files.
        drop(live);
        std::fs::read_dir(dir)
            .map(|d| d.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn records_what_an_app_hears() {
        let dir = std::env::temp_dir().join(format!("fabrial-live-rec-{}", std::process::id()));
        let calls = record(&dir, true, true);
        assert_eq!(calls.len(), 1, "{calls:?}");
        let lines: Vec<String> = std::fs::read_to_string(calls[0].join("passages.txt"))
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(String::from)
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].ends_with("audible"), "{lines:?}");
        let len = |f: &str| {
            claxon::FlacReader::open(calls[0].join(f))
                .unwrap()
                .samples()
                .count()
        };
        // The second of sound, a second before and after (and the window
        // that ends it), in both files.
        let n = len("raw.flac");
        assert_eq!(n, len("processed.flac"));
        assert!((n as i64 - 3 * 48_000).abs() <= 480 * 2, "{n}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// No app linked, no call: what you say nearby isn't recorded, even
    /// though PipeWire reads fabrial's mic.
    #[test]
    fn nothing_is_recorded_without_an_app() {
        let dir = std::env::temp_dir().join(format!("fabrial-live-norec-{}", std::process::id()));
        let calls = record(&dir, false, true);
        assert!(calls.is_empty(), "{calls:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Recording switched off: an app listening, and still nothing kept.
    #[test]
    fn nothing_is_recorded_when_switched_off() {
        let dir = std::env::temp_dir().join(format!("fabrial-live-off-{}", std::process::id()));
        let calls = record(&dir, true, false);
        assert!(calls.is_empty(), "{calls:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
