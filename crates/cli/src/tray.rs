//! The tray icon, and the popup a click on it opens: `fabrial popup`, a
//! second process of this same binary, so the window can't take the mic
//! down with it (see docs/roadmap.md).

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use anyhow::{Context, Result};
use fabrial_core::live::Probe;

/// Shows the icon for the fabrial named `name`.
pub fn start(name: &str, probe: Probe) -> Result<fabrial_tray::Tray> {
    let open = Arc::new(AtomicBool::new(false));
    let who = name.to_string();
    let on_click: fabrial_tray::OnClick = Arc::new(move |x, y| {
        // While it's open, clicks outside it, the icon included, close it.
        if open.swap(true, SeqCst) {
            return;
        }
        match popup(&who, x, y) {
            Ok(mut child) => {
                let open = open.clone();
                std::thread::spawn(move || {
                    let _ = child.wait();
                    open.store(false, SeqCst);
                });
            }
            Err(e) => {
                eprintln!("fabrial: can't open the popup: {e:#}");
                open.store(false, SeqCst);
            }
        }
    });
    fabrial_tray::spawn(name, probe, on_click)
}

fn popup(name: &str, x: i32, y: i32) -> Result<Child> {
    let mut cmd = Command::new(this_binary()?);
    cmd.args(["popup", "--name", name, "--at", &format!("{x},{y}")])
        .envs(session_env())
        .stdin(Stdio::null());
    cmd.spawn().context("starting `fabrial popup`")
}

/// This binary. After an upgrade replaced it, the new one at the same
/// path: Linux names a replaced binary "<path> (deleted)".
fn this_binary() -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe().context("finding fabrial's binary")?;
    let s = exe.to_string_lossy();
    Ok(match s.strip_suffix(" (deleted)") {
        Some(path) => path.into(),
        None => exe,
    })
}

/// The graphical session's variables as systemd's user manager has them
/// now. The service may have started (with PipeWire) before the session
/// did, without them; the popup needs them to find the display.
fn session_env() -> Vec<(String, String)> {
    let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(k, _)| {
            matches!(
                *k,
                "WAYLAND_DISPLAY" | "DISPLAY" | "XDG_CURRENT_DESKTOP" | "XDG_SESSION_TYPE"
            )
        })
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}
