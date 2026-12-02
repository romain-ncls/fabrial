//! The spectrum the popup draws: the level in bands from 60 Hz to 8 kHz
//! (the headset's mic stops at 8 kHz), log-spaced, as EasyEffects shows it.
//!
//! Each look takes the last `SIZE` samples, windowed (Hann), through an
//! FFT; a band's level is the power of the bins it covers, summed, as a
//! band analyser shows it: a sine reads its level whatever the band's
//! width (a full-scale sine, 0 dB), and noise that falls 3 dB an octave,
//! like a room's or a voice's, reads level across bands.

/// Samples per look: 85 ms at 48 kHz, 12 Hz per bin.
pub const SIZE: usize = 4096;
const LOWEST_HZ: f32 = 60.;
const HIGHEST_HZ: f32 = 8000.;
/// The lowest level reported, in dB.
pub const FLOOR_DB: f32 = -120.;

pub struct Analyzer {
    window: Vec<f32>,
    /// Each band's centre, in Hz, and the bins it covers.
    centres: Vec<f32>,
    bins: Vec<(usize, usize)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Analyzer {
    pub fn new(rate: u32, bands: usize) -> Self {
        let hz_per_bin = rate as f32 / SIZE as f32;
        let edge = |i: usize| LOWEST_HZ * (HIGHEST_HZ / LOWEST_HZ).powf(i as f32 / bands as f32);
        let mut centres = Vec::with_capacity(bands);
        let mut bins = Vec::with_capacity(bands);
        for i in 0..bands {
            let (lo, hi) = (edge(i), edge(i + 1));
            centres.push((lo * hi).sqrt());
            let first = (lo / hz_per_bin).round() as usize;
            let last = ((hi / hz_per_bin).round() as usize).max(first + 1);
            bins.push((first.min(SIZE / 2 - 1), last.min(SIZE / 2)));
        }
        let window = (0..SIZE)
            .map(|i| 0.5 - 0.5 * (2. * std::f32::consts::PI * i as f32 / SIZE as f32).cos())
            .collect();
        Self {
            window,
            centres,
            bins,
            re: vec![0.; SIZE],
            im: vec![0.; SIZE],
        }
    }

    /// The bands' centres, in Hz.
    pub fn centres(&self) -> &[f32] {
        &self.centres
    }

    /// The level in each band, in dB, of `samples` (the last `SIZE`; fewer
    /// are padded with silence before them).
    pub fn levels(&mut self, samples: &[f32]) -> Vec<f32> {
        let start = samples.len().saturating_sub(SIZE);
        let samples = &samples[start..];
        let pad = SIZE - samples.len();
        self.re[..pad].fill(0.);
        for (i, &s) in samples.iter().enumerate() {
            self.re[pad + i] = s * self.window[pad + i];
        }
        self.im.fill(0.);
        fft(&mut self.re, &mut self.im);
        // A sine of amplitude 1 peaks at SIZE / 4 through a Hann window,
        // and spreads 1.5 times that peak's power over the bins around it.
        let scale = (4. / SIZE as f32).powi(2) / 1.5;
        self.bins
            .iter()
            .map(|&(first, last)| {
                let power: f32 = (first..last)
                    .map(|k| self.re[k] * self.re[k] + self.im[k] * self.im[k])
                    .sum::<f32>();
                let p = power * scale;
                if p > 0. {
                    (10. * p.log10()).max(FLOOR_DB)
                } else {
                    FLOOR_DB
                }
            })
            .collect()
    }
}

/// In-place radix-2 FFT; the length is a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2. * std::f64::consts::PI / len as f64;
        let (w_re, w_im) = (angle.cos() as f32, angle.sin() as f32);
        for start in (0..n).step_by(len) {
            let (mut c_re, mut c_im) = (1f32, 0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let t_re = re[b] * c_re - im[b] * c_im;
                let t_im = re[b] * c_im + im[b] * c_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let next = c_re * w_re - c_im * w_im;
                c_im = c_re * w_im + c_im * w_re;
                c_re = next;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_shows_in_its_band() {
        let mut a = Analyzer::new(48_000, 48);
        let f = 1000.;
        let x: Vec<f32> = (0..SIZE)
            .map(|i| 0.5 * (2. * std::f32::consts::PI * f * i as f32 / 48_000.).sin())
            .collect();
        let levels = a.levels(&x);
        let band = a.centres().iter().position(|&c| c > f / 1.06).unwrap();
        let (top, at) =
            levels.iter().enumerate().fold(
                (FLOOR_DB, 0),
                |(m, at), (i, &l)| if l > m { (l, i) } else { (m, at) },
            );
        assert!(
            (at as i32 - band as i32).abs() <= 1,
            "peak in band {at}, sine in {band}"
        );
        // Amplitude 0.5: -6 dB, or a little less if the sine sits on the
        // edge of two bands.
        assert!(top > -8. && top < -5.5, "{top}");
        // Far from it, next to nothing.
        assert!(levels[0] < -60. && levels[47] < -60., "{levels:?}");
    }

    #[test]
    fn silence_reads_the_floor() {
        let mut a = Analyzer::new(48_000, 48);
        assert!(a.levels(&[0.; 100]).iter().all(|&l| l == FLOOR_DB));
    }
}
