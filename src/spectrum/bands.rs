//! FFT band mapping: Hann-windowed radix-2 FFT magnitudes into the
//! log-spaced [`super::BANDS`] bands.

use super::{BandLevels, BANDS, FFT_SIZE, FMAX, FMIN};

/// Hann-windowed radix-2 FFT magnitudes (~43 ms windows) mapped to
/// [`BANDS`] log-spaced bands between [`FMIN`] and [`FMAX`] Hz.
/// Output is 0.0 (silence) .. 1.0 (full scale).
pub fn spectrum_bands(mono: &[f32], sample_rate: u32) -> BandLevels {
    debug_assert_eq!(mono.len(), FFT_SIZE);
    // Hann window.
    let mut re = [0.0f64; FFT_SIZE];
    let mut im = [0.0f64; FFT_SIZE];
    for (i, s) in mono.iter().enumerate().take(FFT_SIZE) {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FFT_SIZE as f64).cos();
        re[i] = *s as f64 * w;
    }
    fft_in_place(&mut re, &mut im);
    // Power per band (log-spaced), distributing each FFT bin between the two
    // neighbouring bands instead of snapping to one. Snapping made narrow
    // bars jump by whole bands between adjacent pixels; this keeps the
    // spectrum continuous, which is what makes it read as an equalizer.
    let mut power = [0.0f64; BANDS];
    let mut weight = [0.0f64; BANDS];
    let sr = sample_rate.max(8000) as f64;
    let log_lo = FMIN.log2();
    let log_span = FMAX.log2() - log_lo;
    let last = (BANDS - 1) as f64;
    for k in 1..FFT_SIZE / 2 {
        let freq = k as f64 * sr / FFT_SIZE as f64;
        if freq < FMIN || freq > FMAX {
            continue;
        }
        let pos = (((freq.log2() - log_lo) / log_span) * last).clamp(0.0, last);
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(BANDS - 1);
        let frac = pos - lo as f64;
        let p = re[k] * re[k] + im[k] * im[k];
        power[lo] += p * (1.0 - frac);
        weight[lo] += 1.0 - frac;
        if hi != lo {
            power[hi] += p * frac;
            weight[hi] += frac;
        }
    }
    // Normalize by Hann-windowed full-scale sine power (N/4)^2 so 0 dBFS
    // lands at 0 dB instead of clipping every band to 1.0.
    let full_scale_power = (FFT_SIZE as f64 * 0.25).powi(2);
    let mut out = [0.0f32; BANDS];
    for b in 0..BANDS {
        let avg = if weight[b] > 0.0 {
            power[b] / (weight[b] * full_scale_power)
        } else {
            0.0
        };
        let db = 10.0 * (avg + 1e-12).log10();
        out[b] = ((db + 62.0) / 58.0).clamp(0.0, 1.0) as f32;
    }
    out
}

/// In-place iterative radix-2 FFT (forward).
fn fft_in_place(re: &mut [f64; FFT_SIZE], im: &mut [f64; FFT_SIZE]) {
    let n = FFT_SIZE;
    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        let (w_sin, w_cos) = ang.sin_cos();
        let half = len / 2;
        let mut i = 0;
        while i < n {
            let (mut wr, mut wi) = (1.0, 0.0);
            for k in 0..half {
                let ur = re[i + k];
                let ui = im[i + k];
                let vr = re[i + k + half] * wr - im[i + k + half] * wi;
                let vi = re[i + k + half] * wi + im[i + k + half] * wr;
                re[i + k] = ur + vr;
                im[i + k] = ui + vi;
                re[i + k + half] = ur - vr;
                im[i + k + half] = ui - vi;
                let tmp = wr;
                wr = wr * w_cos - wi * w_sin;
                wi = tmp * w_sin + wi * w_cos;
            }
            i += len;
        }
        len <<= 1;
    }
}
