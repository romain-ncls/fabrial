//! What the service sends (`fabrial_core::wire`), read on a thread of its
//! own and kept for the view. When the service isn't there, or goes away,
//! it tries again every half second.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use fabrial_core::wire::{self, Command, Hello, Message, Spectrum, Update};

#[derive(Default, Clone)]
pub struct Feed {
    pub connected: bool,
    /// Shared: the view copies the feed each frame.
    pub hello: Option<Arc<Hello>>,
    pub update: Option<Update>,
    /// The last spectrum that came: updates without one keep it.
    pub spectrum: Option<Spectrum>,
    /// Where commands go, while connected.
    writer: Option<Arc<UnixStream>>,
}

pub type Shared = Arc<Mutex<Feed>>;

/// Reads the socket of the fabrial named `name`.
pub fn spawn(name: String) -> Shared {
    let shared = Shared::default();
    let feed = shared.clone();
    thread::Builder::new()
        .name("fabrial-feed".into())
        .spawn(move || {
            loop {
                if let Some(stream) =
                    wire::socket_path(&name).and_then(|p| UnixStream::connect(p).ok())
                {
                    read(stream, &feed);
                }
                if let Ok(mut f) = feed.lock() {
                    f.connected = false;
                    f.writer = None;
                }
                thread::sleep(Duration::from_millis(500));
            }
        })
        .expect("starting a thread");
    shared
}

fn read(stream: UnixStream, feed: &Shared) {
    if let Ok(mut f) = feed.lock() {
        f.writer = stream.try_clone().ok().map(Arc::new);
    }
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(message) = serde_json::from_str::<Message>(&line) else {
            continue;
        };
        let Ok(mut f) = feed.lock() else {
            return;
        };
        f.connected = true;
        match message {
            Message::Hello(h) => f.hello = Some(Arc::new(h)),
            Message::Update(mut u) => {
                if let Some(s) = u.spectrum.take() {
                    f.spectrum = Some(s);
                }
                f.update = Some(u);
            }
        }
    }
}

/// Sends a command to the service; false when it isn't there.
pub fn send(feed: &Shared, command: &Command) -> bool {
    let writer = feed.lock().ok().and_then(|f| f.writer.clone());
    let Some(w) = writer else {
        return false;
    };
    let mut line = serde_json::to_vec(command).expect("commands always serialize");
    line.push(b'\n');
    (&*w).write_all(&line).is_ok()
}
