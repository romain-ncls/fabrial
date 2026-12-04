//! What the service and the popup tell each other over the service's
//! socket, one JSON message per line. The service sends a `Hello` when the
//! popup connects, then an `Update` about 30 times a second; the popup
//! sends a `Command` when a switch is flipped. Levels are in dBFS
//! (spectrum bands in dB, `spectrum`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    Hello(Hello),
    Update(Update),
}

/// What doesn't change while fabrial runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
// A field one side lacks (one is newer than the other) takes its default.
#[serde(default)]
pub struct Hello {
    /// The fabrial's name ("fabrial").
    pub name: String,
    pub version: String,
    /// The chain's name ("awpro-v4"), and its stages in order.
    pub chain: String,
    pub stages: Vec<StageInfo>,
    /// The spectrum's bands: their centres, in Hz.
    pub bands: Vec<f32>,
    /// Where calls are recorded (`Update::recording` says whether they are).
    pub record_dir: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageInfo {
    /// As in the chain file ("expander").
    pub kind: String,
    /// For a person: "Gate", "Lowers what stays under −45 dB, at 2:1."
    pub name: String,
    pub settings: String,
    /// The stage that steps aside when the laptop is too slow.
    pub heavy: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Update {
    /// The mic sends sound (fabrial got samples lately).
    pub mic_alive: bool,
    /// The mic's level, then each stage's output's.
    pub mic: f32,
    pub stages: Vec<f32>,
    pub talking: bool,
    /// The room's level while you're quiet.
    pub room: Option<f32>,
    /// The noise removal stepped aside; seconds until it tries again.
    pub light: bool,
    pub retry_in: Option<f32>,
    /// The apps reading fabrial's mic.
    pub apps: Vec<String>,
    /// Recording calls is on.
    pub recording: bool,
    /// Apps that record from the headset are moved onto fabrial's mic.
    pub move_apps: bool,
    /// Where the popup's tabs go.
    pub tabs: TabsAt,
    /// The chain's share of a core, lately (0 to 1).
    pub cpu: f32,
    /// Times the output ran dry since fabrial started.
    pub gaps: u64,
    /// How late fabrial's mic is on the headset's, in ms.
    pub delay_ms: f32,
    /// Per band, the mic's level and what's sent; None when nothing came
    /// in since the last update.
    pub spectrum: Option<Spectrum>,
}

impl Update {
    /// What fabrial sends: the last stage's level.
    pub fn sent(&self) -> f32 {
        self.stages.last().copied().unwrap_or(self.mic)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Spectrum {
    pub mic: Vec<f32>,
    pub sent: Vec<f32>,
}

/// A fabrial's name, unless told otherwise (`fabrial run --name`).
pub const DEFAULT_NAME: &str = "fabrial";

/// The socket of the fabrial named `name`: `$XDG_RUNTIME_DIR/fabrial/<name>.sock`.
/// None without a runtime directory.
pub fn socket_path(name: &str) -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from)?;
    dir.is_absolute()
        .then(|| dir.join("fabrial").join(format!("{name}.sock")))
}

/// What the popup asks of the service.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Command {
    /// Record calls, or stop.
    SetRecording { on: bool },
    /// Move apps onto fabrial's mic, or put them back.
    SetMoveApps { on: bool },
    /// Put the popup's tabs there.
    SetTabs { at: TabsAt },
}

/// Where the popup's tabs go: at its top, its bottom, or on the side
/// nearest the tray icon (where the pointer is when it opens).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabsAt {
    #[default]
    Auto,
    Top,
    Bottom,
}
