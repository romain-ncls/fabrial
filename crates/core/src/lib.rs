//! fabrial's processing chain: the stages and the chain file, with no audio
//! I/O. The live mic and the offline render run the same code, block by
//! block, so a render of a recorded take is what the live chain would have
//! sent. `live` hands audio between a system's audio thread and the chain.

pub mod chain;
pub mod dfn3;
pub mod dynamics;
pub mod eq;
pub mod flac;
pub mod levels;
mod light;
pub mod limiter;
pub mod live;
pub mod meter;
pub mod recorder;
pub mod resample;
pub mod spectrum;
pub mod stage;
pub mod wire;

pub use chain::{Chain, ChainFile};
pub use stage::Stage;

/// dB to linear gain.
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.)
}

/// Linear gain to dB.
pub fn gain_to_db(gain: f32) -> f32 {
    20. * gain.log10()
}

/// An XDG base folder: `$var` when it's an absolute path (the spec ignores
/// a relative one), else `$HOME/<fallback>`; None without either.
pub fn xdg_home(var: &str, fallback: &str) -> Option<std::path::PathBuf> {
    match std::env::var_os(var).map(std::path::PathBuf::from) {
        Some(d) if d.is_absolute() => Some(d),
        _ => Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(fallback)),
    }
}
