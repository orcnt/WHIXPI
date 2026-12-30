//! Pure-Rust 128-bin NeMo Slaney Log-Mel spectrogram extractor for Parakeet TDT.
//!
//! Parameters match `nvidia/parakeet-tdt-0.6b-v3` / `qitv-asr-tr-parakeet`:
//! - sample rate: 16 kHz mono `f32`
//! - pre-emphasis: `0.97`
//! - center reflect pad: `256` (`n_fft / 2`)
//! - `n_fft = 512`, `win_len = 400` (Hann window centered in 512), `hop_len = 160` (10 ms)
//! - 128 Slaney-scaled triangular mel filters (`0..8000 Hz`, `enorm = 2.0 / (f_r - f_l)`)
//! - log compression: `ln(mel + 2^-24)`
//! - per-feature normalization per mel band: `(x - mean) / (std + 1e-5)`

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Number of NeMo mel feature channels.
pub const N_MELS: usize = 128;
/// FFT window size.
pub const N_FFT: usize = 512;
/// Number of unique non-negative FFT frequency bins (`N_FFT / 2 + 1`).
const N_FREQ_BINS: usize = N_FFT / 2 + 1;
/// Hann analysis window length (25 ms @ 16 kHz).
pub const WIN_LEN: usize = 400;
/// Frame stride in samples (10 ms @ 16 kHz).
pub const HOP_LEN: usize = 160;
/// Center reflect padding on each side (`N_FFT / 2`).
pub const PAD_LEN: usize = N_FFT / 2;
/// First-order high-frequency pre-emphasis coefficient.
pub const PREEMPH: f64 = 0.97;
/// Expected input sample rate in Hz.
pub const MEL_SAMPLE_RATE_HZ: f64 = 16_000.0;
/// NeMo log guard constant (`2^-24`).
const LOG_ZERO_GUARD: f64 = 5.960_464_477_539_063e-8;
/// Numerical stability term added to per-band standard deviation.
const NORM_EPS: f64 = 1e-5;

// Slaney mel-scale constants (matches `librosa.filters.mel(..., htk=False, norm='slaney')`).
const F_SP: f64 = 200.0 / 3.0;
const MIN_LOG_HZ: f64 = 1000.0;
const MIN_LOG_MEL: f64 = MIN_LOG_HZ / F_SP;
const LOG_STEP_BASE: f64 = 6.4;

struct MelFilterRow {
    start_bin: usize,
    weights: Vec<f64>,
}

struct MelTables {
    window: [f64; N_FFT],
    twiddle_cos: [f64; N_FFT / 2],
    twiddle_sin: [f64; N_FFT / 2],
    bit_rev: [usize; N_FFT],
    filters: Vec<MelFilterRow>,
}

static MEL_TABLES: OnceLock<MelTables> = OnceLock::new();

fn slaney_hz_to_mel(hz: f64) -> f64 {
    if hz >= MIN_LOG_HZ {
        let logstep = LOG_STEP_BASE.ln() / 27.0;
        MIN_LOG_MEL + (hz / MIN_LOG_HZ).ln() / logstep
    } else {
        hz / F_SP
    }
}

fn slaney_mel_to_hz(mel: f64) -> f64 {
    if mel >= MIN_LOG_MEL {
        let logstep = LOG_STEP_BASE.ln() / 27.0;
        MIN_LOG_HZ * (logstep * (mel - MIN_LOG_MEL)).exp()
    } else {
        F_SP * mel
    }
}

fn build_tables() -> MelTables {
    let mut window = [0.0_f64; N_FFT];
    let left_pad = (N_FFT - WIN_LEN) / 2;
    let denom = (WIN_LEN.saturating_sub(1)) as f64;
    for n in 0..WIN_LEN {
        let w = 0.5 - 0.5 * (2.0 * PI * (n as f64) / denom).cos();
        if let Some(slot) = window.get_mut(left_pad + n) {
            *slot = w;
        }
    }

    let mut twiddle_cos = [0.0_f64; N_FFT / 2];
    let mut twiddle_sin = [0.0_f64; N_FFT / 2];
    for k in 0..(N_FFT / 2) {
        let angle = -2.0 * PI * (k as f64) / (N_FFT as f64);
        twiddle_cos[k] = angle.cos();
        twiddle_sin[k] = angle.sin();
    }

    let mut bit_rev = [0_usize; N_FFT];
    let bits = N_FFT.trailing_zeros();
    for (i, slot) in bit_rev.iter_mut().enumerate() {
        let mut x = i;
        let mut r = 0_usize;
        for _ in 0..bits {
            r = (r << 1) | (x & 1);
            x >>= 1;
        }
        *slot = r;
    }

    let fmin = 0.0_f64;
    let fmax = MEL_SAMPLE_RATE_HZ / 2.0;
    let mel_min = slaney_hz_to_mel(fmin);
    let mel_max = slaney_hz_to_mel(fmax);
    let mut mel_hz_points = Vec::with_capacity(N_MELS + 2);
    for i in 0..(N_MELS + 2) {
        let t = (i as f64) / ((N_MELS + 1) as f64);
        mel_hz_points.push(slaney_mel_to_hz(mel_min + (mel_max - mel_min) * t));
    }

    let bin_hz = MEL_SAMPLE_RATE_HZ / (N_FFT as f64);
    let mut filters = Vec::with_capacity(N_MELS);
    for m in 0..N_MELS {
        let f_l = mel_hz_points[m];
        let f_c = mel_hz_points[m + 1];
        let f_r = mel_hz_points[m + 2];
        let left_width = (f_c - f_l).max(f64::EPSILON);
        let right_width = (f_r - f_c).max(f64::EPSILON);
        let enorm = 2.0 / (f_r - f_l).max(f64::EPSILON);

        let mut start_bin: Option<usize> = None;
        let mut end_bin = 0_usize;
        let mut dense = [0.0_f64; N_FREQ_BINS];
        for (k, slot) in dense.iter_mut().enumerate() {
            let freq = (k as f64) * bin_hz;
            let lower = (freq - f_l) / left_width;
            let upper = (f_r - freq) / right_width;
            let w = lower.min(upper).max(0.0) * enorm;
            if w > 0.0 {
                if start_bin.is_none() {
                    start_bin = Some(k);
                }
                end_bin = k + 1;
                *slot = w;
            }
        }
        let s = start_bin.unwrap_or(0);
        let weights = if end_bin > s {
            dense[s..end_bin].to_vec()
        } else {
            Vec::new()
        };
        filters.push(MelFilterRow {
            start_bin: s,
            weights,
        });
    }

    MelTables {
        window,
        twiddle_cos,
        twiddle_sin,
        bit_rev,
        filters,
    }
}

fn reflect_index(idx: isize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = (2 * (len - 1)) as isize;
    let m = idx.rem_euclid(period) as usize;
    if m < len { m } else { (period as usize) - m }
}

fn fft_radix2_512(re: &mut [f64; N_FFT], im: &mut [f64; N_FFT], tables: &MelTables) {
    for (i, &j) in tables.bit_rev.iter().enumerate() {
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2_usize;
    while len <= N_FFT {
        let half = len / 2;
        let step = N_FFT / len;
        let mut start = 0_usize;
        while start < N_FFT {
            for k in 0..half {
                let tw_idx = k * step;
                let wr = tables.twiddle_cos[tw_idx];
                let wi = tables.twiddle_sin[tw_idx];
                let even = start + k;
                let odd = even + half;
                let tr = wr * re[odd] - wi * im[odd];
                let ti = wr * im[odd] + wi * re[odd];
                let ur = re[even];
                let ui = im[even];
                re[even] = ur + tr;
                im[even] = ui + ti;
                re[odd] = ur - tr;
                im[odd] = ui - ti;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Computes a row-major `[128, T]` NeMo Slaney log-mel spectrogram from 16 kHz mono PCM samples.
///
/// Returns `(features, num_frames)` where `features.len() == 128 * num_frames`.
/// Empty input returns `(Vec::new(), 0)`. Non-finite input samples are treated as `0.0`.
#[must_use]
pub fn nemo_log_mel_128(samples: &[f32]) -> (Vec<f32>, usize) {
    if samples.is_empty() {
        return (Vec::new(), 0);
    }

    let tables = MEL_TABLES.get_or_init(build_tables);
    let n = samples.len();

    // 1. Pre-emphasis (0.97)
    let mut pre = Vec::with_capacity(n);
    let mut prev = if samples[0].is_finite() {
        f64::from(samples[0])
    } else {
        0.0
    };
    pre.push(prev);
    for &raw in &samples[1..] {
        let cur = if raw.is_finite() { f64::from(raw) } else { 0.0 };
        pre.push(cur - PREEMPH * prev);
        prev = cur;
    }

    // 2. Center reflect-padded STFT frames (T = 1 + n / HOP_LEN)
    let num_frames = 1 + n / HOP_LEN;
    let mut log_mel = vec![0.0_f64; N_MELS * num_frames];
    let mut re = [0.0_f64; N_FFT];
    let mut im = [0.0_f64; N_FFT];
    let mut power = [0.0_f64; N_FREQ_BINS];

    for t in 0..num_frames {
        let frame_origin = (t * HOP_LEN) as isize - (PAD_LEN as isize);
        for k in 0..N_FFT {
            let s_idx = reflect_index(frame_origin + (k as isize), n);
            re[k] = pre[s_idx] * tables.window[k];
            im[k] = 0.0;
        }

        fft_radix2_512(&mut re, &mut im, tables);

        for (k, p_slot) in power.iter_mut().enumerate() {
            *p_slot = re[k] * re[k] + im[k] * im[k];
        }

        for (m, filter) in tables.filters.iter().enumerate() {
            let mut acc = 0.0_f64;
            for (offset, &w) in filter.weights.iter().enumerate() {
                acc += power[filter.start_bin + offset] * w;
            }
            log_mel[m * num_frames + t] = (acc + LOG_ZERO_GUARD).ln();
        }
    }

    // 3. Per-feature normalization: (x - mean) / (std + 1e-5) per mel band.
    let mut out = vec![0.0_f32; N_MELS * num_frames];
    for m in 0..N_MELS {
        let row_start = m * num_frames;
        let row = &log_mel[row_start..row_start + num_frames];
        let sum: f64 = row.iter().copied().sum();
        let mean = sum / (num_frames as f64);

        let std = if num_frames > 1 {
            let var_sum: f64 = row
                .iter()
                .map(|&x| {
                    let d = x - mean;
                    d * d
                })
                .sum();
            (var_sum / ((num_frames - 1) as f64)).sqrt()
        } else {
            0.0
        };
        let inv_denom = 1.0 / (std + NORM_EPS);

        for (t, &x) in row.iter().enumerate() {
            let v = ((x - mean) * inv_denom) as f32;
            out[row_start + t] = if v.is_finite() { v } else { 0.0 };
        }
    }

    (out, num_frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_440hz_1s_has_101_finite_frames() {
        let sample_count = 16_000_usize;
        let samples: Vec<f32> = (0..sample_count)
            .map(|i| (2.0 * PI * 440.0 * (i as f64) / MEL_SAMPLE_RATE_HZ).sin() as f32 * 0.5)
            .collect();
        let (mel, num_frames) = nemo_log_mel_128(&samples);
        assert_eq!(num_frames, 101);
        assert_eq!(mel.len(), N_MELS * 101);
        assert!(mel.iter().all(|v| v.is_finite()));
        let has_nonzero = mel.iter().any(|&v| v.abs() > 1e-3);
        assert!(has_nonzero);
    }

    #[test]
    fn zero_signal_is_finite_and_panic_free() {
        let zeros = vec![0.0_f32; 16_000];
        let (mel, num_frames) = nemo_log_mel_128(&zeros);
        assert_eq!(num_frames, 101);
        assert_eq!(mel.len(), N_MELS * 101);
        assert!(mel.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn empty_and_single_sample_inputs_are_safe() {
        let (empty, t_empty) = nemo_log_mel_128(&[]);
        assert!(empty.is_empty());
        assert_eq!(t_empty, 0);

        let (one, t_one) = nemo_log_mel_128(&[0.25_f32]);
        assert_eq!(t_one, 1);
        assert_eq!(one.len(), N_MELS);
        assert!(one.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn non_finite_samples_are_sanitized() {
        let samples = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.1, -0.1];
        let (mel, num_frames) = nemo_log_mel_128(&samples);
        assert_eq!(num_frames, 1);
        assert_eq!(mel.len(), N_MELS);
        assert!(mel.iter().all(|v| v.is_finite()));
    }
}
