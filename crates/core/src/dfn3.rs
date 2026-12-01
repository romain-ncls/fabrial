//! DeepFilterNet3, through DeepFilterNet's own Rust code (libDF and tract),
//! as the LADSPA plugin EasyEffects runs: version 0.5.6 with the model its
//! build embeds by default, the low-latency DeepFilterNet3 (no lookahead,
//! 10 ms of model delay). The standard model looks 2 frames ahead and
//! treats speech differently, so a copy of EasyEffects needs this one.

use std::collections::VecDeque;

use anyhow::{Result, ensure};
use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;
use serde::Deserialize;

use crate::Stage;

/// The LADSPA plugin's controls, under the same names and scales.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Dfn3Params {
    /// The most the noise is lowered, in dB. 100 means no limit.
    #[serde(default = "default_attenuation_limit")]
    pub attenuation_limit: f32,
    /// Strength of the post-filter, which lowers what is left in noisy
    /// frames further. 0 turns it off; the plugin allows up to 0.05.
    #[serde(default)]
    pub post_filter_beta: f32,
    /// Below this local SNR (dB), a frame counts as noise only and is muted.
    #[serde(default = "default_min_threshold")]
    pub min_processing_threshold: f32,
    /// Above this local SNR (dB), the ERB gains are skipped: the frame is
    /// clean enough.
    #[serde(default = "default_max_erb_threshold")]
    pub max_erb_processing_threshold: f32,
    /// Above this local SNR (dB), the deep filter is skipped.
    #[serde(default = "default_max_df_threshold")]
    pub max_df_processing_threshold: f32,
}

fn default_attenuation_limit() -> f32 {
    100.
}
fn default_min_threshold() -> f32 {
    -10.
}
fn default_max_erb_threshold() -> f32 {
    30.
}
fn default_max_df_threshold() -> f32 {
    20.
}

/// After light mode, frames the model runs unheard: its state is from before
/// it stopped, and catches up on the sound first.
const WARM_FRAMES: usize = 20;
/// Then frames its output takes to fade back in. Going light, it fades out
/// in one frame: the chain is late already.
const FADE_IN_FRAMES: usize = 5;

/// DeepFilterNet3 as a stage. The model works on frames of one hop (10 ms
/// at 48 kHz), so the stage queues samples: one hop of buffering, as the
/// LADSPA plugin does, on top of the model's own delay.
///
/// It is the chain's heavy stage: in light mode, it stops running the model
/// and sends the input, delayed as the model would.
pub struct Dfn3 {
    df: DfTract,
    hop: usize,
    model_delay: usize,
    pending: Vec<f32>,
    out: VecDeque<f32>,
    in_frame: Array2<f32>,
    out_frame: Array2<f32>,
    /// The input, `model_delay` behind: what light mode sends.
    dry: VecDeque<f32>,
    light: bool,
    /// The model's share of the output at the end of the last frame, 0 to 1.
    mix: f32,
    /// Frames the model still runs unheard, coming back from light mode.
    warm: usize,
}

impl Dfn3 {
    pub const RATE: u32 = 48_000;

    pub fn new(p: &Dfn3Params, rate: u32) -> Result<Self> {
        ensure!(
            rate == Self::RATE,
            "DeepFilterNet3 runs at {} Hz, the chain at {rate} Hz",
            Self::RATE
        );
        let rp = RuntimeParams::default_with_ch(1).with_thresholds(
            p.min_processing_threshold,
            p.max_erb_processing_threshold,
            p.max_df_processing_threshold,
        );
        let mut df = DfTract::new(DfParams::default(), &rp)?;
        ensure!(df.sr == Self::RATE as usize, "the model is not 48 kHz");
        // Same calls as the plugin's worker when its controls change.
        df.set_atten_lim(p.attenuation_limit);
        df.set_pf_beta(p.post_filter_beta);
        let hop = df.hop_size;
        // The output frame is `lookahead` frames old, and the STFT overlap
        // adds one window minus one hop.
        let model_delay = df.fft_size - hop + df.lookahead * hop;
        Ok(Self {
            model_delay,
            pending: Vec::with_capacity(hop),
            out: VecDeque::from(vec![0.; hop]),
            in_frame: Array2::zeros((1, hop)),
            out_frame: Array2::zeros((1, hop)),
            dry: VecDeque::from(vec![0.; model_delay]),
            light: false,
            mix: 1.,
            warm: 0,
            hop,
            df,
        })
    }

    /// One frame, from `pending`, onto `out`.
    fn frame(&mut self) {
        self.dry.extend(&self.pending);
        self.in_frame
            .as_slice_mut()
            .unwrap()
            .copy_from_slice(&self.pending);
        self.pending.clear();
        // The model's share over this frame, from → to, and whether it runs.
        let (from, to, run) = match (self.light, self.warm) {
            (true, _) => (self.mix, 0., self.mix > 0.),
            (false, 0) => (
                self.mix,
                (self.mix + 1. / FADE_IN_FRAMES as f32).min(1.),
                true,
            ),
            (false, _) => {
                self.warm -= 1;
                (0., 0., true)
            }
        };
        if run {
            // libDF only fails on tensor shape mismatches, which the frame
            // sizes above rule out.
            self.df
                .process(self.in_frame.view(), self.out_frame.view_mut())
                .expect("DeepFilterNet3 failed on a frame");
        }
        self.mix = to;
        let dry = self.dry.drain(..self.hop);
        if from == 1. && to == 1. {
            self.out.extend(self.out_frame.iter());
        } else if from == 0. && to == 0. {
            self.out.extend(dry);
        } else {
            let step = (to - from) / self.hop as f32;
            for (j, (&wet, dry)) in self.out_frame.iter().zip(dry).enumerate() {
                let w = from + step * (j + 1) as f32;
                self.out.push_back(w * wet + (1. - w) * dry);
            }
        }
    }
}

impl Stage for Dfn3 {
    fn process(&mut self, buf: &mut [f32]) {
        for s in buf.iter_mut() {
            self.pending.push(*s);
            if self.pending.len() == self.hop {
                self.frame();
            }
            *s = self.out.pop_front().expect("the queue holds one hop ahead");
        }
    }

    fn latency(&self) -> usize {
        self.hop + self.model_delay
    }

    fn heavy(&self) -> bool {
        true
    }

    fn set_light(&mut self, light: bool) {
        if !light && self.light && self.mix == 0. {
            self.warm = WARM_FRAMES;
        }
        if light {
            self.warm = 0;
        }
        self.light = light;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Light mode sends the input, delayed by the stage's latency to the
    /// sample, from the frame after the fade, and on through the frames the
    /// model runs unheard coming back. Then the model is heard again.
    #[test]
    fn light_mode_sends_the_input_delayed() {
        let mut st = Dfn3::new(&toml::from_str("").unwrap(), 48_000).unwrap();
        let (hop, lat) = (st.hop, st.latency());
        // A tone in noise (a fixed pseudo-random sequence).
        let mut seed = 1u32;
        let input: Vec<f32> = (0..96_000)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.1 * (i as f32 * 0.05).sin() + 0.05 * (seed as f32 / u32::MAX as f32 - 0.5)
            })
            .collect();
        let (light_at, full_at) = (24_000, 48_000);
        let mut out = input.clone();
        for (k, block) in out.chunks_mut(hop).enumerate() {
            match k * hop {
                t if t == light_at => st.set_light(true),
                t if t == full_at => st.set_light(false),
                _ => {}
            }
            st.process(block);
        }
        // The fade-out frame lands one hop after the switch, so the input
        // alone comes out from two hops after it.
        let dry = light_at + 2 * hop..full_at + (1 + WARM_FRAMES) * hop;
        for i in dry.clone() {
            assert_eq!(out[i], input[i - lat], "sample {i}");
        }
        // Once faded back in, the model lowers the noise again.
        let back = dry.end + FADE_IN_FRAMES * hop..out.len();
        let diff: f32 = back.map(|i| (out[i] - input[i - lat]).abs()).sum();
        assert!(diff > 1., "the model is not heard again: {diff}");
    }

    /// With a 0.5 dB attenuation limit the output is mostly the input
    /// through the model's STFT, so the delay can be measured.
    #[test]
    fn latency_matches_the_measured_delay() {
        let p = Dfn3Params {
            attenuation_limit: 0.5,
            ..toml::from_str("").unwrap()
        };
        let mut st = Dfn3::new(&p, 48_000).unwrap();
        // A 200 Hz → 4 kHz chirp over one second, in uneven blocks.
        let n = 48_000;
        let input: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / 48_000.;
                0.1 * (2. * std::f32::consts::PI * (200. * t + 1900. * t * t)).sin()
            })
            .collect();
        let mut out = input.clone();
        for block in out.chunks_mut(256) {
            st.process(block);
        }
        let corr = |lag: usize| -> f32 { (lag..n).map(|i| out[i] * input[i - lag]).sum() };
        let best = (0..4_800)
            .max_by(|&a, &b| corr(a).total_cmp(&corr(b)))
            .unwrap();
        assert_eq!(best, st.latency(), "measured delay vs declared latency");
    }
}
