//! `fabrial run`: the chain live, as a virtual mic named "fabrial".

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use fabrial_core::ChainFile;
use fabrial_core::recorder::RecordOptions;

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
    /// are moved onto the "fabrial" mic.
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
    /// `systemctl --user edit fabrial`).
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
    let record = match a.record {
        true => Some(RecordOptions {
            dir: match a.record_dir {
                Some(d) => d,
                None => default_record_dir()?,
            },
            max_bytes: (a.record_max_gb * 1e9) as u64,
            chain_text: std::fs::read_to_string(&a.chain)
                .with_context(|| format!("reading {}", a.chain.display()))?,
        }),
        false => None,
    };
    let name = a.name.clone();
    fabrial_pipewire::run(fabrial_pipewire::Options {
        name: a.name,
        chain: ChainFile::load(&a.chain)?,
        mic: a.mic,
        margin_ms: a.margin,
        stats_every: (a.stats > 0).then(|| Duration::from_secs(a.stats)),
        move_apps: !a.no_move,
        record,
        no_light: a.test_no_light,
        slower: a.test_slower,
        started: (!a.no_tray).then(|| tray(name)),
    })
}

/// Shows the tray icon once the chain runs. Without a panel, or a session
/// bus, fabrial runs on without it.
fn tray(name: String) -> fabrial_pipewire::Started {
    Box::new(move |probe| match crate::tray::start(&name, probe) {
        Ok(tray) => Box::new(tray),
        Err(e) => {
            eprintln!("fabrial: no tray icon: {e:#}");
            Box::new(())
        }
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
