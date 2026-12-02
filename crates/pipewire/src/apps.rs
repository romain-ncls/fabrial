//! A person's name for an app that records: its desktop entry's ("Discord"),
//! found from the process PipeWire names (`application.process.binary`).
//! What a stream calls itself is often its audio engine's name: Discord's
//! and the browsers' are "WEBRTC VoiceEngine". Without a desktop entry,
//! that name it is.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// The name to show for a stream with these properties.
pub fn name(app_name: Option<&str>, binary: Option<&str>) -> String {
    binary
        .and_then(desktop_name)
        .or_else(|| app_name.map(String::from))
        .or_else(|| binary.map(String::from))
        .unwrap_or_else(|| "?".into())
}

/// The desktop entry's name for a process, looked up once per process.
fn desktop_name(binary: &str) -> Option<String> {
    static FOUND: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let found = FOUND.get_or_init(Default::default);
    if let Some(name) = found.lock().ok()?.get(binary) {
        return name.clone();
    }
    let name = find(binary, &entries());
    found.lock().ok()?.insert(binary.into(), name.clone());
    name
}

/// What a desktop entry says that matters here.
#[derive(Debug, Default, Clone, PartialEq)]
struct Entry {
    /// The file's name without `.desktop`.
    stem: String,
    name: String,
    exec: String,
    wm_class: String,
}

/// The entry for `binary`: the one named after it, else the one whose
/// windows are its, else one that runs it, the plainest (Brave's web apps
/// run `brave` too, with more arguments than Brave's own entry).
fn find(binary: &str, entries: &[Entry]) -> Option<String> {
    let same = |a: &str| a.eq_ignore_ascii_case(binary);
    let runs = |e: &Entry| {
        e.exec
            .split_whitespace()
            .next()
            .and_then(|cmd| cmd.rsplit('/').next())
            .is_some_and(same)
    };
    entries
        .iter()
        .find(|e| same(&e.stem))
        .or_else(|| entries.iter().find(|e| same(&e.wm_class)))
        .or_else(|| {
            entries
                .iter()
                .filter(|e| runs(e))
                .min_by_key(|e| e.exec.len())
        })
        .map(|e| e.name.clone())
}

/// The shown applications' entries, in the XDG data folders.
fn entries() -> Vec<Entry> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) if !d.is_empty() => dirs.push(d.into()),
        _ => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').map(PathBuf::from));
    let mut entries = Vec::new();
    for dir in dirs {
        let Ok(files) = std::fs::read_dir(dir.join("applications")) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            let Some(stem) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            if let Some(e) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| parse(stem, &text))
            {
                entries.push(e);
            }
        }
    }
    entries
}

/// The `[Desktop Entry]` group's keys, for an application that's shown.
fn parse(stem: &str, text: &str) -> Option<Entry> {
    let mut e = Entry {
        stem: stem.into(),
        ..Entry::default()
    };
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_entry) else {
            continue;
        };
        match key.trim() {
            "Name" => e.name = value.trim().into(),
            "Exec" => e.exec = value.trim().into(),
            "StartupWMClass" => e.wm_class = value.trim().into(),
            "NoDisplay" | "Hidden" if value.trim() == "true" => return None,
            "Type" if value.trim() != "Application" => return None,
            _ => {}
        }
    }
    (!e.name.is_empty()).then_some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(stem: &str, text: &str) -> Entry {
        parse(stem, text).unwrap()
    }

    #[test]
    fn a_process_finds_its_entry() {
        let entries = vec![
            entry(
                "discord",
                "[Desktop Entry]\nType=Application\nName=Discord\nExec=/usr/bin/discord --url -- %u\nStartupWMClass=discord",
            ),
            entry(
                "brave-abc-Default",
                "[Desktop Entry]\nType=Application\nName=Claude\nExec=/opt/brave.com/brave/brave --profile-directory=Default --app-id=abc",
            ),
            entry(
                "brave-browser",
                "[Desktop Entry]\nType=Application\nName=Brave\nExec=brave %U\nStartupWMClass=brave-browser\n[Desktop Action new-window]\nName=New Window",
            ),
        ];
        // Named after it, whatever the case.
        assert_eq!(find("Discord", &entries).as_deref(), Some("Discord"));
        // Run by several: the plainest; an action's name doesn't count.
        assert_eq!(find("brave", &entries).as_deref(), Some("Brave"));
        assert_eq!(find("pw-record", &entries), None);
    }

    #[test]
    fn hidden_entries_and_others_are_skipped() {
        assert!(
            parse(
                "x",
                "[Desktop Entry]\nType=Application\nName=X\nNoDisplay=true"
            )
            .is_none()
        );
        assert!(parse("x", "[Desktop Entry]\nType=Link\nName=X").is_none());
    }

    #[test]
    fn without_an_entry_the_stream_names_itself() {
        assert_eq!(
            name(Some("pw-record"), Some("pw-record-test-none")),
            "pw-record"
        );
        assert_eq!(name(None, None), "?");
    }
}
