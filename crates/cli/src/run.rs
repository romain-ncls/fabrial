//! `fabrial run`: the chain live, as a virtual mic named "fabrial".

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use fabrial_core::ChainFile;
use fabrial_core::recorder::RecordOptions;
use fabrial_core::spectrum::Analyzer;
use fabrial_core::wire::{Hello, StageInfo, TabsAt};

#[derive(clap::Args)]
pub struct Args {
    /// The chain file.
    #[arg(short, long)]
    chain: PathBuf,
    /// The mic to read, by PipeWire node name, and no other: while it is
    /// missing, nothing is read. Default: the system's default
    /// mic.
    #[arg(long)]
    mic: Option<String>,
    /// The least time the chain's thread gets for each block, in ms. It adds
    /// to the delay.
    #[arg(long, default_value_t = 10.)]
    margin: f32,
    /// Seconds between stats lines; 0 to print one only when something goes
    /// wrong (gaps, lost audio, the mic going silent).
    #[arg(long, default_value_t = 10)]
    stats: u64,
    /// Leave apps where they are. By default, apps that record from the mic
    /// are moved onto the "fabrial" mic. The popup's switch, once flipped,
    /// wins over this (~/.config/fabrial/<name>.toml).
    #[arg(long)]
    no_move: bool,
    /// The name apps show for the virtual mic; its PipeWire node is
    /// `<name>_source`. Only one run per name: a second one, for tests,
    /// needs another name, and another mic to read.
    #[arg(long, default_value = fabrial_pipewire::DEFAULT_NAME)]
    name: String,
    /// Record calls, one folder each: the mic and what fabrial sends, only
    /// where fabrial's output is audible (with a second around), plus now
    /// and then a sample of background noise it removed. Off by default. A
    /// service turns it on with FABRIAL_RECORD=1 (a drop-in:
    /// `systemctl --user edit fabrial`). The popup's switch, once flipped,
    /// wins over this (~/.config/fabrial/<name>.toml).
    #[arg(long, env = "FABRIAL_RECORD", value_parser = clap::builder::BoolishValueParser::new())]
    record: bool,
    /// Where calls are recorded. Default: $XDG_DATA_HOME/fabrial/recordings
    /// (~/.local/share/fabrial/recordings).
    #[arg(long, value_name = "FOLDER", env = "FABRIAL_RECORD_DIR")]
    record_dir: Option<PathBuf>,
    /// The most the recorded calls may take, in GB; the oldest go first.
    #[arg(
        long,
        default_value_t = 5.,
        value_name = "GB",
        env = "FABRIAL_RECORD_MAX_GB"
    )]
    record_max_gb: f64,
    /// No tray icon. Without a panel to show it, fabrial runs without one
    /// anyway.
    #[arg(long)]
    no_tray: bool,
    /// For tests: makes the chain this many times slower, as on a laptop
    /// that overheats.
    #[arg(long, hide = true, value_name = "FACTOR", default_value_t = 1.)]
    test_slower: f32,
    /// For tests: never skip the noise removal, however slow the chain
    /// gets; the output runs dry instead.
    #[arg(long, hide = true)]
    test_no_light: bool,
}

pub fn run(a: Args) -> Result<()> {
    let record_dir = match a.record_dir {
        Some(d) => d,
        None => default_record_dir()?,
    };
    // Where calls go is always known, so recording can be switched on
    // while fabrial runs.
    let record = Some(RecordOptions {
        dir: record_dir.clone(),
        max_bytes: (a.record_max_gb * 1e9) as u64,
        chain_text: std::fs::read_to_string(&a.chain)
            .with_context(|| format!("reading {}", a.chain.display()))?,
    });
    // The switches as the popup left them, else as the flags say.
    let saved = crate::settings::load(&a.name);
    let recording = saved.record.unwrap_or(a.record);
    let move_apps = saved.move_apps.unwrap_or(!a.no_move);
    let chain = ChainFile::load(&a.chain)?;
    let hello = hello(&a.name, &chain, &record_dir);
    fabrial_pipewire::run(fabrial_pipewire::Options {
        name: a.name,
        chain,
        mic: a.mic,
        margin_ms: a.margin,
        stats_every: (a.stats > 0).then(|| Duration::from_secs(a.stats)),
        move_apps,
        record,
        recording,
        no_light: a.test_no_light,
        slower: a.test_slower,
        started: Some(started(hello, saved.tabs.unwrap_or_default(), !a.no_tray)),
    })
}

/// What the popup learns when it connects.
fn hello(name: &str, chain: &ChainFile, record_dir: &std::path::Path) -> Hello {
    Hello {
        name: name.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        chain: chain.name.clone(),
        stages: chain
            .stages
            .iter()
            .map(|s| {
                let (name, settings) = s.summary();
                StageInfo {
                    kind: s.kind().to_string(),
                    name,
                    settings,
                    heavy: s.kind() == "deepfilternet3",
                }
            })
            .collect(),
        bands: Analyzer::new(chain.rate, crate::serve::BANDS)
            .centres()
            .to_vec(),
        record_dir: record_dir.display().to_string(),
    }
}

/// Once the chain runs: the popup's socket, and the tray icon. Without a
/// runtime folder, a panel or a session bus, fabrial runs on without them.
fn started(hello: Hello, tabs: TabsAt, tray: bool) -> fabrial_pipewire::Started {
    Box::new(move |live, move_apps| {
        let name = hello.name.clone();
        let controls = crate::serve::Controls {
            name: name.clone(),
            recording: live.recording(),
            move_apps,
            tabs: std::sync::Mutex::new(tabs),
        };
        let server = crate::serve::start(hello, live.probe(), live.take_tap(), controls)
            .inspect_err(|e| eprintln!("fabrial: no socket for the popup: {e:#}"))
            .ok();
        let tray = tray
            .then(|| crate::tray::start(&name, live.probe()))
            .and_then(|t| {
                t.inspect_err(|e| eprintln!("fabrial: no tray icon: {e:#}"))
                    .ok()
            });
        Box::new((server, tray))
    })
}

/// $XDG_DATA_HOME/fabrial/recordings, or ~/.local/share/fabrial/recordings:
/// recordings are data to keep and listen to, not a cache.
fn default_record_dir() -> Result<PathBuf> {
    let data = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        // The spec ignores a relative path.
        Some(d) if d.is_absolute() => d,
        _ => {
            let home =
                std::env::var_os("HOME").context("no HOME to record into: give --record-dir")?;
            PathBuf::from(home).join(".local/share")
        }
    };
    Ok(data.join("fabrial/recordings"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        a: Args,
    }

    #[test]
    fn recording_is_a_toggle_off_by_default() {
        let record = |var: Option<&str>, flag: bool| {
            // SAFETY: no other test reads or writes this variable.
            unsafe {
                match var {
                    Some(v) => std::env::set_var("FABRIAL_RECORD", v),
                    None => std::env::remove_var("FABRIAL_RECORD"),
                }
            }
            let mut argv = vec!["fabrial", "--chain", "c.toml"];
            if flag {
                argv.push("--record");
            }
            Cli::try_parse_from(argv).unwrap().a.record
        };
        assert!(!record(None, false));
        assert!(record(None, true));
        for on in ["1", "true", "yes", "on"] {
            assert!(record(Some(on), false), "{on}");
        }
        for off in ["0", "false", "no", "off"] {
            assert!(!record(Some(off), false), "{off}");
        }
    }
}
