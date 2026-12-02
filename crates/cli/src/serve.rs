//! The socket the popup reads (`fabrial_core::wire`): a `Hello` when it
//! connects, then an `Update` about 30 times a second, one JSON message
//! per line.
//!
//! Two threads: one accepts popups, one sends the updates. The spectrum is
//! only worked out while a popup is connected: only then does the chain's
//! thread hand over samples (`live::Tap`).

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fabrial_core::live::{Probe, Switch, Tap};
use fabrial_core::meter::Meter;
use fabrial_core::spectrum::{self, Analyzer};
use fabrial_core::wire::{self, Command, Hello, Message, Spectrum, TabsAt, Update};
use fabrial_pipewire::MoveApps;

use crate::settings;

/// The spectrum's bands.
const BANDS: usize = 48;
const EVERY: Duration = Duration::from_millis(33);
/// A popup that can't take an update this fast is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_millis(200);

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

/// The switches the popup flips, and where they're saved.
pub struct Controls {
    /// The fabrial's name, for its settings file.
    pub name: String,
    pub recording: Switch,
    pub move_apps: MoveApps,
    /// Where the popup's tabs go: only kept and saved, the popup uses it.
    pub tabs: Mutex<TabsAt>,
}

impl Controls {
    fn tabs(&self) -> TabsAt {
        self.tabs.lock().map(|t| *t).unwrap_or_default()
    }

    /// Applies a change and saves it, and only it: the other settings
    /// keep following the flags until they're changed too.
    fn apply(&self, command: Command) {
        // One change at a time: each reads the file and writes it back.
        let Ok(mut tabs) = self.tabs.lock() else {
            return;
        };
        let mut saved = settings::load(&self.name);
        match command {
            Command::SetRecording { on } => {
                self.recording.set(on);
                saved.record = Some(on);
            }
            Command::SetMoveApps { on } => {
                self.move_apps.set(on);
                saved.move_apps = Some(on);
            }
            Command::SetTabs { at } => {
                *tabs = at;
                saved.tabs = Some(at);
            }
        }
        if let Err(e) = settings::save(&self.name, &saved) {
            eprintln!("fabrial: the switches won't last past a restart: {e:#}");
        }
    }
}

/// Opens the socket of the fabrial named `hello.name`; it fills in
/// `hello.bands`.
pub fn start(
    mut hello: Hello,
    probe: Probe,
    tap: Option<Tap>,
    controls: Controls,
) -> Result<Server> {
    let analyzer = Analyzer::new(probe.rate, BANDS);
    hello.bands = analyzer.centres().to_vec();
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
    let controls = Arc::new(controls);
    let accept = thread::Builder::new()
        .name("fabrial-socket".into())
        .spawn({
            let (stop, clients, controls) = (stop.clone(), clients.clone(), controls.clone());
            let hello = Message::Hello(hello);
            move || accept(listener, &hello, &clients, &controls, &stop)
        })?;
    let send = thread::Builder::new()
        .name("fabrial-status".into())
        .spawn({
            let (stop, clients) = (stop.clone(), clients.clone());
            move || send(probe, tap, analyzer, &controls, &clients, &stop)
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

fn accept(
    listener: UnixListener,
    hello: &Message,
    clients: &Clients,
    controls: &Arc<Controls>,
    stop: &AtomicBool,
) {
    let hello = line(hello);
    while !stop.load(Relaxed) {
        match listener.accept() {
            Ok((mut s, _)) => {
                let ok = s.set_nonblocking(false).is_ok()
                    && s.set_write_timeout(Some(WRITE_TIMEOUT)).is_ok()
                    && s.write_all(&hello).is_ok();
                let reader = s.try_clone();
                if ok && let Ok(mut c) = clients.lock() {
                    c.push(s);
                }
                // The popup's commands, until it closes: on a thread of its
                // own, which ends with the popup.
                if let (true, Ok(reader)) = (ok, reader) {
                    let controls = controls.clone();
                    let _ = thread::Builder::new()
                        .name("fabrial-commands".into())
                        .spawn(move || {
                            for l in BufReader::new(reader).lines() {
                                let Ok(l) = l else {
                                    break;
                                };
                                match serde_json::from_str::<Command>(&l) {
                                    Ok(c) => controls.apply(c),
                                    Err(e) => eprintln!("fabrial: a command from the popup: {e}"),
                                }
                            }
                        });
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

fn send(
    probe: Probe,
    mut tap: Option<Tap>,
    mut analyzer: Analyzer,
    controls: &Controls,
    clients: &Clients,
    stop: &AtomicBool,
) {
    let mut meter = Meter::new();
    let mut mic = VecDeque::with_capacity(spectrum::SIZE);
    let mut sent = VecDeque::with_capacity(spectrum::SIZE);
    let (mut busy, mut busy_at, mut cpu) = (probe.busy(), Instant::now(), 0.);
    while !stop.load(Relaxed) {
        thread::sleep(EVERY);
        let now = Instant::now();
        // The meter follows the room even while nobody looks.
        let levels = probe.levels();
        let status = meter.update(&levels, now);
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
            // The next popup starts from what it hears, not from the last.
            mic.clear();
            sent.clear();
            continue;
        }
        let spectrum = fresh.then(|| Spectrum {
            mic: analyzer.levels(mic.make_contiguous()),
            sent: analyzer.levels(sent.make_contiguous()),
        });
        let update = line(&Message::Update(Update {
            mic_alive: status.mic_alive,
            mic: levels.mic,
            stages: levels.stages,
            // The levels stop where they were when the mic goes.
            talking: status.talking && status.mic_alive,
            room: status.room,
            light: status.light,
            retry_in: status.retry_in.map(|d| d.as_secs_f32()),
            apps: probe.apps(),
            recording: controls.recording.get(),
            move_apps: controls.move_apps.get(),
            tabs: controls.tabs(),
            cpu,
            gaps: probe.gaps(),
            delay_ms: probe.delay().as_secs_f32() * 1000.,
            spectrum,
        }));
        if let Ok(mut c) = clients.lock() {
            c.retain_mut(|s| {
                let ok = s.write_all(&update).is_ok();
                if !ok {
                    // Closed for its commands' thread too, so the popup
                    // sees it and connects again.
                    let _ = s.shutdown(Shutdown::Both);
                }
                ok
            });
        }
    }
}
