//! The chain file: a TOML description of the stages and their settings, so
//! each version can be compared, kept and reverted.
//!
//! ```toml
//! name = "example"
//! rate = 48000          # the rate every stage runs at
//!
//! [[stage]]
//! type = "deepfilternet3"
//! post-filter-beta = 0.02
//!
//! [[stage]]
//! type = "gain"
//! db = 6
//! ```

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::Stage;
use crate::dfn3::{Dfn3, Dfn3Params};
use crate::dynamics::{Dynamics, DynamicsParams};
use crate::eq::{Eq, EqParams};
use crate::limiter::{Limiter, LimiterParams};
use crate::stage::Gain;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainFile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The rate every stage runs at. The input is resampled to it.
    pub rate: u32,
    #[serde(rename = "stage", default)]
    pub stages: Vec<StageSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum StageSpec {
    Deepfilternet3(Dfn3Params),
    Expander(DynamicsParams),
    Compressor(DynamicsParams),
    Equalizer(EqParams),
    Gain(GainParams),
    Limiter(LimiterParams),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GainParams {
    pub db: f32,
}

impl StageSpec {
    /// A short name, for taps and reports.
    pub fn kind(&self) -> &'static str {
        match self {
            StageSpec::Deepfilternet3(_) => "deepfilternet3",
            StageSpec::Expander(_) => "expander",
            StageSpec::Compressor(_) => "compressor",
            StageSpec::Equalizer(_) => "equalizer",
            StageSpec::Gain(_) => "gain",
            StageSpec::Limiter(_) => "limiter",
        }
    }

    /// The stage that steps aside when the laptop is too slow
    /// (`Stage::heavy`).
    pub fn heavy(&self) -> bool {
        matches!(self, StageSpec::Deepfilternet3(_))
    }

    /// What a person reads about the stage: a name, and its settings in
    /// words ("Gate", "Lowers what stays under −45 dB, at 2:1").
    pub fn summary(&self) -> (String, String) {
        use crate::eq::BandType;
        let db = |v: f32| {
            let v = (v * 10.).round() / 10.;
            match v {
                v if v > 0. => format!("+{v} dB"),
                v if v < 0. => format!("−{} dB", -v),
                _ => "0 dB".into(),
            }
        };
        let hz = |f: f32| match f {
            f if f >= 1000. => format!("{} kHz", (f / 100.).round() / 10.),
            f => format!("{} Hz", f.round()),
        };
        match self {
            StageSpec::Equalizer(p) => match p.bands.as_slice() {
                [b] if b.kind == BandType::HiPass => {
                    ("Hi-pass".into(), format!("Cuts below {}.", hz(b.frequency)))
                }
                bands => {
                    let each: Vec<String> = bands
                        .iter()
                        .map(|b| match b.kind {
                            BandType::HiPass => format!("cuts below {}", hz(b.frequency)),
                            _ => format!("{} at {}", db(b.gain), hz(b.frequency)),
                        })
                        .collect();
                    ("Tone".into(), format!("{}.", each.join(", ")))
                }
            },
            StageSpec::Deepfilternet3(p) => (
                "Noise removal".into(),
                format!(
                    "DeepFilterNet3, up to {} on noise.",
                    db(-p.attenuation_limit)
                ),
            ),
            StageSpec::Expander(p) => (
                "Gate".into(),
                format!(
                    "Lowers what stays under {}, at {}:1.",
                    db(p.threshold),
                    p.ratio
                ),
            ),
            StageSpec::Compressor(p) => (
                "Compressor".into(),
                format!(
                    "Above {} at {}:1, then {}.",
                    db(p.threshold),
                    p.ratio,
                    db(p.makeup)
                ),
            ),
            StageSpec::Gain(p) => ("Gain".into(), format!("{}.", db(p.db))),
            StageSpec::Limiter(p) => ("Limiter".into(), format!("Never above {}.", db(p.ceiling))),
        }
    }

    fn build(&self, rate: u32) -> Result<Box<dyn Stage>> {
        Ok(match self {
            StageSpec::Deepfilternet3(p) => Box::new(Dfn3::new(p, rate)?),
            StageSpec::Expander(p) => Box::new(Dynamics::expander(p, rate)),
            StageSpec::Compressor(p) => Box::new(Dynamics::compressor(p, rate)),
            StageSpec::Equalizer(p) => Box::new(Eq::new(p, rate)?),
            StageSpec::Gain(p) => Box::new(Gain::new(p.db)),
            StageSpec::Limiter(p) => Box::new(Limiter::new(p, rate)),
        })
    }
}

impl ChainFile {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}

/// A chain ready to process audio.
pub struct Chain {
    pub file: ChainFile,
    stages: Vec<Box<dyn Stage>>,
}

impl Chain {
    pub fn new(file: ChainFile) -> Result<Self> {
        let stages = file
            .stages
            .iter()
            .enumerate()
            .map(|(i, s)| {
                s.build(file.rate)
                    .with_context(|| format!("stage {} ({})", i + 1, s.kind()))
            })
            .collect::<Result<_>>()?;
        Ok(Self { file, stages })
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::new(ChainFile::load(path)?)
    }

    pub fn rate(&self) -> u32 {
        self.file.rate
    }

    /// Names of the stages' outputs, as `<n>-<type>` (1-based).
    pub fn tap_names(&self) -> Vec<String> {
        self.file
            .stages
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}-{}", i + 1, s.kind()))
            .collect()
    }

    /// The delay each stage adds, in samples.
    pub fn latencies(&self) -> Vec<usize> {
        self.stages.iter().map(|s| s.latency()).collect()
    }

    /// The whole chain's delay, in samples.
    pub fn latency(&self) -> usize {
        self.latencies().iter().sum()
    }

    /// Whether a stage can step aside when the computer is too slow for it
    /// (`set_light`).
    pub fn can_lighten(&self) -> bool {
        self.stages.iter().any(|s| s.heavy())
    }

    /// Light mode: the heavy stages pass the sound through, with the same
    /// delay, until `set_light(false)` (`Stage::set_light`). Only live: a
    /// render never changes mode.
    pub fn set_light(&mut self, light: bool) {
        for s in &mut self.stages {
            s.set_light(light);
        }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        for s in &mut self.stages {
            s.process(buf);
        }
    }

    /// Like `process`, and adds the energy (sum of squares) of each stage's
    /// output to `energy`, one value per stage.
    pub fn process_metered(&mut self, buf: &mut [f32], energy: &mut [f32]) {
        for (s, e) in self.stages.iter_mut().zip(energy) {
            s.process(buf);
            *e += buf.iter().map(|x| x * x).sum::<f32>();
        }
    }

    /// The number of stages.
    pub fn len(&self) -> usize {
        self.stages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stages.is_empty()
    }

    /// Like `process`, and appends each stage's output to its tap.
    pub fn process_tapped(&mut self, buf: &mut [f32], taps: &mut [Vec<f32>]) {
        for (s, tap) in self.stages.iter_mut().zip(taps) {
            s.process(buf);
            tap.extend_from_slice(buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_read_in_words() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../chains/awpro-v4.toml");
        let file = ChainFile::load(&path).unwrap();
        let s: Vec<(String, String)> = file.stages.iter().map(|s| s.summary()).collect();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(s[0], pair("Hi-pass", "Cuts below 80 Hz."));
        assert_eq!(
            s[1],
            pair("Noise removal", "DeepFilterNet3, up to −80 dB on noise.")
        );
        assert_eq!(
            s[2],
            pair("Gate", "Lowers what stays under −45 dB, at 2:1.")
        );
        assert_eq!(
            s[3],
            pair("Tone", "+3 dB at 90 Hz, −2 dB at 425 Hz, +3 dB at 3.5 kHz.")
        );
        assert_eq!(
            s[4],
            pair("Compressor", "Above −30 dB at 3:1, then +16 dB.")
        );
        assert_eq!(s[5], pair("Limiter", "Never above −1 dB."));
    }
}
