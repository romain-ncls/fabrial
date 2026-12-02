//! The recorder: during calls, what fabrial gets from the mic and what it
//! sends, side by side, keeping only the passages worth listening to.
//!
//! - **During calls:** while an app is linked to fabrial's mic (as the
//!   audio system reports it, `live::Apps`; level meters don't count).
//!   Being read isn't enough: PipeWire runs fabrial's mic with the mic it
//!   reads, listened to or not. And only while recording is switched on
//!   (`live::Live::recording`): switched off, the call ends at once. Each
//!   call goes to a folder named after its first passage (local time):
//!   - `raw.flac`: the mic as fabrial got it;
//!   - `processed.flac`: what fabrial sent, sample-aligned with `raw.flac`
//!     (the chain's delay removed), so `fabrial render <folder>` and the
//!     analysis scripts take the folder as a take;
//!   - `passages.txt`: where each passage sits in the files, its time of
//!     day, and why it was kept;
//!   - `chain.toml`: the chain that made `processed.flac`.
//! - **What it keeps:** every moment where fabrial's output is audible
//!   (above -70 dBFS over 10 ms: your voice, or noise that got through),
//!   with a second before and after; passages closer than two seconds join.
//!   And, at most every five minutes, ten seconds where the mic hears
//!   something (above -60 dBFS) while fabrial sends silence: background
//!   noise the chain removed, to try other settings on.
//! - **How much:** the newest calls, up to a size; older folders are
//!   deleted, only folders it made.
//!
//! It runs on its own thread at an ordinary priority. The chain's thread
//! hands it each sample pair through a lock-free ring and never waits: if
//! the recorder falls behind, pairs are lost (and counted), not the call.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::Local;
use rtrb::Consumer;

use crate::flac::FlacWriter;
use crate::live::{Apps, Switch};

/// Output above this (dBFS over 10 ms) is kept: someone hears it.
const KEEP_DB: f32 = -70.;
/// Mic above this while the output is silent counts as background noise.
const NOISE_DB: f32 = -60.;
/// Kept around each audible moment, in 10 ms windows.
const PRE: usize = 100;
const POST: u64 = 100;
/// A background-noise sample: its length in windows, and how often.
const NOISE_WINDOWS: u64 = 1000;
const NOISE_EVERY: Duration = Duration::from_secs(5 * 60);
/// A call is on while an app was linked this recently, and ends (its
/// files are closed) once none has been for this long.
const ACTIVE_FOR: Duration = Duration::from_secs(2);
const CALL_GAP: Duration = Duration::from_secs(30);

/// What `fabrial run --record` asks for.
#[derive(Debug, Clone)]
pub struct RecordOptions {
    /// Where calls go, one folder each.
    pub dir: PathBuf,
    /// The most all calls in `dir` may take; the oldest go first.
    pub max_bytes: u64,
    /// The chain file as written, saved with each call.
    pub chain_text: String,
}

/// What ties the recorder to the chain's thread.
pub(crate) struct Link {
    /// (mic, output) samples in the order the chain processed them, the
    /// output the chain's delay late.
    pub pairs: Consumer<[f32; 2]>,
    /// Whether calls are recorded at all.
    pub recording: Switch,
    /// The apps linked to fabrial's mic.
    pub apps: Apps,
    /// Pairs the chain's thread couldn't hand over.
    pub lost: Arc<AtomicU64>,
    pub stop: Arc<AtomicBool>,
}

/// Starts the recorder's thread; the chain delays by `latency` samples.
pub(crate) fn spawn(
    opts: RecordOptions,
    rate: u32,
    latency: usize,
    link: Link,
) -> Result<JoinHandle<()>> {
    let Link {
        mut pairs,
        recording,
        apps,
        lost,
        stop,
    } = link;
    let (dir, max_bytes) = (opts.dir.clone(), opts.max_bytes);
    thread::Builder::new()
        .name("fabrial-recorder".into())
        .spawn(move || {
            let mut rec = Recorder::new(opts, rate, latency);
            let mut active_at: Option<Instant> = None;
            let mut was_on = false;
            loop {
                let stopping = stop.load(Relaxed);
                // Switched on or off while it runs: off ends the call at
                // once, and nothing is kept until it's back on.
                let on = recording.get();
                if on != was_on {
                    match on {
                        true => {
                            rec.resume();
                            match fs::create_dir_all(&dir) {
                                Ok(()) => eprintln!(
                                    "fabrial: recording calls into {} (up to {:.1} GB)",
                                    dir.display(),
                                    max_bytes as f64 / 1e9
                                ),
                                Err(e) => eprintln!(
                                    "fabrial: can't create the recordings folder {}: {e}",
                                    dir.display()
                                ),
                            }
                        }
                        false => {
                            rec.end_call(lost.swap(0, Relaxed));
                            active_at = None;
                            eprintln!("fabrial: recording stopped");
                        }
                    }
                    was_on = on;
                }
                // The pairs first, then whether an app listens: samples
                // that arrived just before it was linked count as in the call.
                let n = pairs.slots();
                if on && !apps.is_empty() {
                    active_at = Some(Instant::now());
                }
                let active = active_at.is_some_and(|t| t.elapsed() < ACTIVE_FOR);
                if let Ok(chunk) = pairs.read_chunk(n) {
                    if on {
                        let (a, b) = chunk.as_slices();
                        for &[mic, out] in a.iter().chain(b) {
                            rec.sample(mic, out, active);
                        }
                    }
                    chunk.commit_all();
                }
                let ended = active_at.is_none_or(|t| t.elapsed() >= CALL_GAP);
                if stopping || ended {
                    rec.end_call(lost.swap(0, Relaxed));
                }
                if stopping {
                    break;
                }
                // Switched off, nothing comes: it only watches the switch.
                thread::sleep(Duration::from_millis(if on { 20 } else { 250 }));
            }
        })
        .context("starting the recorder's thread")
}

/// Where the current passage stands.
struct Passage {
    /// Its start in the files, in samples.
    start: u64,
    /// Its time of day.
    clock: String,
    /// Window up to which it is kept.
    until: u64,
    voice: bool,
}

/// One call's folder and files, opened at its first passage.
struct Call {
    folder: PathBuf,
    raw: FlacWriter,
    out: FlacWriter,
    passages: usize,
}

struct Recorder {
    opts: RecordOptions,
    rate: u32,
    /// Samples per 10 ms window.
    window: usize,
    /// The mic, delayed by the chain's latency to line up with the output.
    delay: VecDeque<f32>,
    /// The window being filled, as (mic, output) pairs.
    current: Vec<[f32; 2]>,
    /// Windows since the call started.
    windows: u64,
    /// The last `PRE` windows not kept, to give a passage what came before.
    pre: VecDeque<[f32; 2]>,
    /// Windows since the last passage ended (None: no passage yet).
    since_end: Option<u64>,
    passage: Option<Passage>,
    /// The last passage, written to passages.txt once it can't grow.
    finished: Option<Passage>,
    call: Option<Call>,
    last_noise: Option<Instant>,
    /// After a write error: no more recording, said once.
    broken: bool,
}

impl Recorder {
    fn new(opts: RecordOptions, rate: u32, latency: usize) -> Self {
        let window = (rate as usize / 100).max(1);
        Self {
            opts,
            rate,
            window,
            delay: VecDeque::from(vec![0.; latency]),
            current: Vec::with_capacity(window),
            windows: 0,
            pre: VecDeque::with_capacity(PRE * window),
            since_end: None,
            passage: None,
            finished: None,
            call: None,
            last_noise: None,
            broken: false,
        }
    }

    /// Switched back on: after a write error it tries again, and the mic
    /// it held back for the chain's delay is from before, so it goes.
    fn resume(&mut self) {
        self.broken = false;
        self.delay.iter_mut().for_each(|s| *s = 0.);
    }

    fn sample(&mut self, mic: f32, out: f32, active: bool) {
        self.delay.push_back(mic);
        let mic = self.delay.pop_front().unwrap_or(0.);
        if !active || self.broken {
            // Between calls: nothing before or after carries over.
            self.current.clear();
            self.pre.clear();
            if self.passage.is_some() {
                self.guard(|r| r.end_passage());
            }
            return;
        }
        self.current.push([mic, out]);
        if self.current.len() == self.window {
            self.guard(|r| r.end_window());
            self.current.clear();
        }
    }

    /// Runs `f`; on an error, says so once and stops recording.
    fn guard(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) {
        if let Err(e) = f(self) {
            eprintln!("fabrial: recording stopped: {e:#}");
            self.broken = true;
            self.call = None;
            self.passage = None;
        }
    }

    fn end_window(&mut self) -> Result<()> {
        let level = |c: usize| {
            let sq: f32 = self.current.iter().map(|p| p[c] * p[c]).sum();
            10. * (sq / self.window as f32).max(1e-12).log10()
        };
        let (mic_db, out_db) = (level(0), level(1));
        let w = self.windows;
        self.windows += 1;
        let voice = out_db > KEEP_DB;

        if let Some(p) = &mut self.passage {
            if voice {
                p.until = p.until.max(w + POST);
                p.voice = true;
            }
            let done = w >= p.until;
            self.write_current()?;
            if done {
                self.end_passage()?;
            }
            return Ok(());
        }

        let noise = !voice
            && mic_db > NOISE_DB
            && self.last_noise.is_none_or(|t| t.elapsed() >= NOISE_EVERY);
        if voice || noise {
            if noise {
                self.last_noise = Some(Instant::now());
            }
            self.start_passage(w, voice)?;
            self.write_current()?;
            return Ok(());
        }

        self.pre.extend(self.current.iter().copied());
        if self.pre.len() > PRE * self.window {
            self.pre.drain(..self.window);
        }
        if let Some(n) = &mut self.since_end {
            *n += 1;
        }
        Ok(())
    }

    fn start_passage(&mut self, w: u64, voice: bool) -> Result<()> {
        if self.call.is_none() {
            self.open_call()?;
        }
        // When the last passage ended at most `PRE` windows ago, the whole
        // gap is in `pre`: the two join. Otherwise the last one is done, and
        // its line is written before anything else goes in the files.
        let joins = self.since_end.is_some_and(|n| n as usize <= PRE);
        let prev = self.finished.take();
        if let (false, Some(prev)) = (joins, &prev) {
            self.write_line(prev)?;
        }
        let before = Duration::from_secs_f64(self.pre.len() as f64 / self.rate as f64);
        let call = self.call.as_mut().expect("opened above");
        let start = call.raw.len();
        let (raw, out): (Vec<f32>, Vec<f32>) = self.pre.drain(..).map(|[m, o]| (m, o)).unzip();
        call.raw.write(&raw)?;
        call.out.write(&out)?;
        let until = w + if voice { POST } else { NOISE_WINDOWS };
        self.passage = Some(match prev {
            Some(mut prev) if joins => {
                prev.until = until;
                prev.voice |= voice;
                prev
            }
            _ => Passage {
                start,
                clock: (Local::now() - before).format("%H:%M:%S").to_string(),
                until,
                voice,
            },
        });
        Ok(())
    }

    fn write_current(&mut self) -> Result<()> {
        let call = self.call.as_mut().expect("a passage has a call");
        let (raw, out): (Vec<f32>, Vec<f32>) = self.current.iter().map(|&[m, o]| (m, o)).unzip();
        call.raw.write(&raw)?;
        call.out.write(&out)
    }

    fn end_passage(&mut self) -> Result<()> {
        if let Some(p) = self.passage.take() {
            self.finished = Some(p);
            self.since_end = Some(0);
            if let Some(call) = &mut self.call {
                call.raw.sync()?;
                call.out.sync()?;
            }
        }
        Ok(())
    }

    fn open_call(&mut self) -> Result<()> {
        let folder = self
            .opts
            .dir
            .join(Local::now().format("%Y-%m-%d-%H%M%S").to_string());
        fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
        fs::write(folder.join("chain.toml"), &self.opts.chain_text)?;
        fs::write(
            folder.join("passages.txt"),
            "# start (s, in raw.flac and processed.flac)  time of day  length (s)  kept for\n",
        )?;
        self.call = Some(Call {
            raw: FlacWriter::create(&folder.join("raw.flac"), self.rate)?,
            out: FlacWriter::create(&folder.join("processed.flac"), self.rate)?,
            folder,
            passages: 0,
        });
        Ok(())
    }

    fn write_line(&mut self, p: &Passage) -> Result<()> {
        let call = self.call.as_mut().expect("a passage has a call");
        let end = call.raw.len();
        let rate = self.rate as f64;
        let line = format!(
            "{:.2}  {}  {:.2}  {}\n",
            p.start as f64 / rate,
            p.clock,
            (end - p.start) as f64 / rate,
            if p.voice {
                "audible"
            } else {
                "background noise"
            }
        );
        let mut f = OpenOptions::new()
            .append(true)
            .open(call.folder.join("passages.txt"))?;
        f.write_all(line.as_bytes())?;
        call.passages += 1;
        Ok(())
    }

    /// Closes the call's files, if a call is open, then trims old calls.
    fn end_call(&mut self, lost: u64) {
        self.current.clear();
        self.pre.clear();
        self.windows = 0;
        self.since_end = None;
        if self.passage.is_some() {
            self.guard(|r| r.end_passage());
        }
        if let Some(p) = self.finished.take() {
            self.guard(|r| r.write_line(&p));
        }
        let Some(call) = self.call.take() else {
            return;
        };
        let secs = call.raw.len() as f64 / self.rate as f64;
        let (folder, passages) = (call.folder.clone(), call.passages);
        if let Err(e) = call.raw.finish().and_then(|_| call.out.finish()) {
            eprintln!("fabrial: recording stopped: {e:#}");
            self.broken = true;
            return;
        }
        let lost = if lost > 0 {
            format!(
                "; {:.1} s not recorded (the recorder fell behind)",
                lost as f64 / self.rate as f64
            )
        } else {
            String::new()
        };
        eprintln!(
            "fabrial: recorded a call: {} passages, {:.0} s, in {}{lost}",
            passages,
            secs,
            folder.display()
        );
        if let Err(e) = trim(&self.opts.dir, self.opts.max_bytes, &folder) {
            eprintln!("fabrial: removing old recordings: {e:#}");
        }
    }
}

/// Deletes the oldest calls in `dir` until they fit in `max_bytes`. Only
/// folders the recorder made (a date-time name, a passages.txt), and never
/// `keep`.
fn trim(dir: &Path, max_bytes: u64, keep: &Path) -> Result<()> {
    let mut calls = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if is_call(&path) {
            let size: u64 = fs::read_dir(&path)?
                .filter_map(|e| e.ok()?.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum();
            calls.push((path, size));
        }
    }
    // Names are dates: oldest first.
    calls.sort();
    let mut total: u64 = calls.iter().map(|(_, s)| s).sum();
    for (path, size) in calls {
        if total <= max_bytes {
            break;
        }
        if path == keep {
            continue;
        }
        fs::remove_dir_all(&path).with_context(|| format!("deleting {}", path.display()))?;
        total -= size;
    }
    Ok(())
}

/// A folder the recorder made: named YYYY-MM-DD-HHMMSS, with passages.txt.
fn is_call(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = name.split('-').collect();
    path.is_dir()
        && parts.len() == 4
        && [4, 2, 2, 6]
            .iter()
            .zip(&parts)
            .all(|(&len, p)| p.len() == len && digits(p))
        && path.join("passages.txt").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fabrial-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn read(path: &Path) -> Vec<i32> {
        let mut r = claxon::FlacReader::open(path).unwrap();
        r.samples().map(|s| s.unwrap()).collect()
    }

    fn only_call(dir: &Path) -> PathBuf {
        let calls: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(calls.len(), 1, "{calls:?}");
        calls[0].clone()
    }

    /// (start, length, why) of each line of passages.txt.
    fn passages(call: &Path) -> Vec<(f64, f64, String)> {
        fs::read_to_string(call.join("passages.txt"))
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|l| {
                let f: Vec<&str> = l.split("  ").collect();
                (
                    f[0].parse().unwrap(),
                    f[2].parse().unwrap(),
                    f[3].to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn keeps_what_is_heard_and_a_sample_of_noise() {
        let dir = temp_dir("recorder");
        // A low rate keeps it quick: 48 samples per 10 ms window.
        let rate = 4800;
        let secs = |s: f64| (s * rate as f64) as usize;
        let latency = 10;
        // The mic: quiet floor, voice, a pause short enough to join, voice,
        // a long pause, background noise the chain removes, silence.
        let mut mic = Vec::new();
        let mut heard = Vec::new();
        let tone = |i: usize, a: f32| a * (i as f32 * 0.3 + 0.5).sin();
        for (len, level, out) in [
            (3., 1e-4, false),
            (1., 0.1, true),
            (1.5, 1e-4, false),
            (1., 0.1, true),
            (5., 1e-4, false),
            (0.5, 0.02, false),
            (12., 1e-4, false),
        ] {
            for i in 0..secs(len) {
                mic.push(tone(i, level));
                heard.push(out);
            }
        }
        let opts = RecordOptions {
            dir: dir.clone(),
            max_bytes: u64::MAX,
            chain_text: "name = \"test\"\n".into(),
        };
        let mut rec = Recorder::new(opts, rate, latency);
        // The chain sends the voice, `latency` samples late, and silence
        // otherwise (its gate).
        for i in 0..mic.len() {
            let out = match i.checked_sub(latency) {
                Some(j) if heard[j] => mic[j],
                _ => 0.,
            };
            rec.sample(mic[i], out, true);
        }
        rec.end_call(0);

        let call = only_call(&dir);
        assert_eq!(
            fs::read_to_string(call.join("chain.toml")).unwrap(),
            "name = \"test\"\n"
        );
        let p = passages(&call);
        assert_eq!(p.len(), 2, "{p:?}");
        // Voice, pause, voice: one passage, a second before and after.
        assert_eq!(p[0].0, 0.);
        assert!((p[0].1 - 5.5).abs() < 0.02, "{p:?}");
        assert_eq!(p[0].2, "audible");
        // Then ten seconds of the noise, with the second before it.
        assert!((p[1].0 - p[0].1).abs() < 0.02, "{p:?}");
        assert!((p[1].1 - 11.).abs() < 0.02, "{p:?}");
        assert_eq!(p[1].2, "background noise");

        // Both files line up: where the chain sent the voice, it's the mic.
        let (raw, out) = (
            read(&call.join("raw.flac")),
            read(&call.join("processed.flac")),
        );
        assert_eq!(raw.len(), out.len());
        assert!((raw.len() as f64 / rate as f64 - p[0].1 - p[1].1).abs() < 0.02);
        let voice: Vec<usize> = (0..out.len()).filter(|&i| out[i] != 0).collect();
        assert!(voice.len() > 2 * rate as usize - 10, "{}", voice.len());
        assert!(voice.iter().all(|&i| raw[i] == out[i]));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn trims_the_oldest_calls_it_made() {
        let dir = temp_dir("trim");
        let call = |name: &str, bytes: usize| {
            let d = dir.join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("passages.txt"), "").unwrap();
            fs::write(d.join("raw.flac"), vec![0u8; bytes]).unwrap();
            d
        };
        let old = call("2026-11-01-090000", 1000);
        let mid = call("2026-11-02-090000", 1000);
        let new = call("2026-11-03-090000", 1000);
        // Not the recorder's: never touched.
        let other = dir.join("my-take");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("raw.flac"), vec![0u8; 5000]).unwrap();
        fs::write(other.join("passages.txt"), "").unwrap();

        trim(&dir, 2100, &new).unwrap();
        assert!(!old.exists() && mid.exists() && new.exists() && other.exists());
        // The call just recorded stays, even alone over the limit.
        trim(&dir, 10, &new).unwrap();
        assert!(!mid.exists() && new.exists() && other.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
