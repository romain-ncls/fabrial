//! The socket the popup reads (`fabrial_core::wire`): a `Hello` when it
//! connects, then an `Update` about 30 times a second, one JSON message
//! per line.
//!
//! Two threads: one accepts popups, one sends the updates. The spectrum is
//! only worked out while a popup is connected: only then does the chain's
//! thread hand over samples (`live::Tap`).

use std::collections::VecDeque;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fabrial_core::live::{Probe, Tap};
use fabrial_core::meter::Meter;
use fabrial_core::spectrum::{self, Analyzer};
use fabrial_core::wire::{self, Hello, Message, Spectrum, Update};

/// The spectrum's bands.
pub const BANDS: usize = 48;
const EVERY: Duration = Duration::from_millis(33);
/// A popup that can't take an update this fast is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_millis(200);
/// The mic sent nothing for this long: it's gone.
const MIC_GONE_AFTER: Duration = Duration::from_secs(2);

type Clients = Arc<Mutex<Vec<UnixStream>>>;

/// The socket, open until dropped.
pub struct Server {
    path: PathBuf,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

/// Opens the socket of the fabrial named `hello.name`.
pub fn start(hello: Hello, probe: Probe, tap: Option<Tap>, recording: bool) -> Result<Server> {
    let path = wire::socket_path(&hello.name).context("no XDG_RUNTIME_DIR for the socket")?;
    let dir = path.parent().expect("a file in a folder");
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    // Left by a fabrial of this name that stopped without removing it:
    // `run` already made sure none runs.
    let _ = fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).with_context(|| format!("opening {}", path.display()))?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let clients = Clients::default();
    let accept = thread::Builder::new()
        .name("fabrial-socket".into())
        .spawn({
            let (stop, clients) = (stop.clone(), clients.clone());
            let hello = Message::Hello(hello);
            move || accept(listener, &hello, &clients, &stop)
        })?;
    let send = thread::Builder::new()
        .name("fabrial-status".into())
        .spawn({
            let (stop, clients) = (stop.clone(), clients.clone());
            move || send(probe, tap, recording, &clients, &stop)
        })?;
    Ok(Server {
        path,
        stop,
        threads: vec![accept, send],
    })
}

fn line(m: &Message) -> Vec<u8> {
    let mut l = serde_json::to_vec(m).expect("messages always serialize");
    l.push(b'\n');
    l
}

fn accept(listener: UnixListener, hello: &Message, clients: &Clients, stop: &AtomicBool) {
    let hello = line(hello);
    while !stop.load(Relaxed) {
        match listener.accept() {
            Ok((mut s, _)) => {
                let ok = s.set_nonblocking(false).is_ok()
                    && s.set_write_timeout(Some(WRITE_TIMEOUT)).is_ok()
                    && s.write_all(&hello).is_ok();
                if ok && let Ok(mut c) = clients.lock() {
                    c.push(s);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                eprintln!("fabrial: the popup's socket: {e}");
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

fn send(probe: Probe, mut tap: Option<Tap>, recording: bool, clients: &Clients, stop: &AtomicBool) {
    let mut meter = Meter::new();
    let mut analyzer = Analyzer::new(probe.rate, BANDS);
    let mut mic = VecDeque::with_capacity(spectrum::SIZE);
    let mut sent = VecDeque::with_capacity(spectrum::SIZE);
    let (mut captured, mut mic_at) = (probe.captured(), Instant::now());
    let (mut busy, mut busy_at, mut cpu) = (probe.busy(), Instant::now(), 0.);
    while !stop.load(Relaxed) {
        thread::sleep(EVERY);
        let now = Instant::now();
        // The meter follows the room even while nobody looks.
        let levels = probe.levels();
        let status = meter.update(&levels, now);
        if probe.captured() != captured {
            captured = probe.captured();
            mic_at = now;
        }
        if now.duration_since(busy_at) >= Duration::from_secs(1) {
            let b = probe.busy();
            cpu = (b - busy).as_secs_f32() / now.duration_since(busy_at).as_secs_f32();
            (busy, busy_at) = (b, now);
        }
        let watched = clients.lock().map(|c| !c.is_empty()).unwrap_or(false);
        let mut fresh = false;
        if let Some(tap) = &mut tap {
            tap.watch(watched);
            tap.drain(|m, s| {
                fresh = true;
                for (hist, v) in [(&mut mic, m), (&mut sent, s)] {
                    if hist.len() == spectrum::SIZE {
                        hist.pop_front();
                    }
                    hist.push_back(v);
                }
            });
        }
        if !watched {
            continue;
        }
        let spectrum = fresh.then(|| Spectrum {
            mic: analyzer.levels(mic.make_contiguous()),
            sent: analyzer.levels(sent.make_contiguous()),
        });
        let update = line(&Message::Update(Update {
            mic_alive: now.duration_since(mic_at) < MIC_GONE_AFTER,
            mic: levels.mic,
            stages: levels.stages,
            talking: status.talking,
            room: status.room,
            noise_bars: status.noise_bars,
            light: status.light,
            retry_in: status.retry_in.map(|d| d.as_secs_f32()),
            apps: probe.apps(),
            recording,
            cpu,
            gaps: probe.gaps(),
            delay_ms: probe.delay().as_secs_f32() * 1000.,
            spectrum,
        }));
        if let Ok(mut c) = clients.lock() {
            c.retain_mut(|s| s.write_all(&update).is_ok());
        }
    }
}
