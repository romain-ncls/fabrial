//! The switches the popup flips, kept between runs, in
//! `$XDG_CONFIG_HOME/fabrial/<name>.toml` (`~/.config/fabrial/fabrial.toml`).
//! A value there wins over `fabrial run`'s flags (`--record`, `--no-move`),
//! which only give the defaults.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use fabrial_core::wire::TabsAt;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    pub record: Option<bool>,
    pub move_apps: Option<bool>,
    /// Where the popup's tabs go.
    pub tabs: Option<TabsAt>,
}

/// The settings file of the fabrial named `name`.
pub fn path(name: &str) -> Option<PathBuf> {
    let config = match std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
        // The spec ignores a relative path.
        Some(d) if d.is_absolute() => d,
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some(config.join("fabrial").join(format!("{name}.toml")))
}

/// The saved settings; none saved, or unreadable (said once), the
/// defaults.
pub fn load(name: &str) -> Settings {
    let Some(path) = path(name) else {
        return Settings::default();
    };
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
            eprintln!("fabrial: ignoring {}: {e}", path.display());
            Settings::default()
        }),
        Err(_) => Settings::default(),
    }
}

pub fn save(name: &str, settings: &Settings) -> Result<()> {
    let path = path(name).context("no HOME for the settings")?;
    let dir = path.parent().expect("a file in a folder");
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let text = format!(
        "# fabrial's switches, as the popup left them. They win over\n\
         # `fabrial run`'s flags.\n{}",
        toml::to_string(settings)?
    );
    // Written whole, then renamed over the old one: never half a file.
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_file_reads_back() {
        let s = Settings {
            record: Some(true),
            move_apps: Some(false),
            tabs: Some(TabsAt::Bottom),
        };
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        // A key left out keeps the flag's value.
        assert_eq!(
            toml::from_str::<Settings>("record = false").unwrap(),
            Settings {
                record: Some(false),
                move_apps: None,
                tabs: None,
            }
        );
    }
}
