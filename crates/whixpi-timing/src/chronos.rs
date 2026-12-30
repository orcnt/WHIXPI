use std::f32::consts::PI;

use whixpi_core::{SAMPLE_RATE_HZ, TimingStatus, WordRecord};

use crate::{ms_to_seconds, seconds_to_ms, tr_lower_char};

const FFT_SIZE: usize = 128; // 8 ms @ 16 kHz -> 125 Hz/bin
const HALF_BINS: usize = FFT_SIZE / 2;
const HOP_SAMPLES: usize = 40; // 2.5 ms step @ 16 kHz

// Frequency bin boundaries (125 Hz/bin at 16 kHz / 128):
// - Speech band (300..3400 Hz) -> bins 3..=27 (375..3375 Hz)
// - Low rumble (<300 Hz, excluding DC bin 0) -> bins 1..=2
// - High noise / fricative (>3400 Hz) -> bins 28..=63
// - Fricative sensitivity band (>=2500 Hz) -> bins 20..=63
const SPEECH_BIN_START: usize = 3;
const SPEECH_BIN_END: usize = 27;
const HIGH_BIN_START: usize = 28;
const FRIC_BIN_START: usize = 20;

const DEFAULT_SNAP_MS: i64 = 35;
const PLOSIVE_LEFT_SNAP_MS: i64 = 45;
const PLOSIVE_RIGHT_SNAP_MS: i64 = 20;
const SOFT_G_SNAP_MS: i64 = 10;
const MIN_SPEECH_SCORE: f32 = 0.002;
const ONSET_RATIO: f32 = 0.25;
const OFFSET_RATIO: f32 = 0.20;
const FLUX_CONTRAST_RATIO: f32 = 2.0;

/// Chronos 2 boundary snapper using 2-band RMS (300–3400 Hz speech vs out-of-band noise)
/// and Spectral Flux onset/offset refinement.
///
/// Guarantees:
/// - Never fabricates missing timestamps (`None` / `InvalidTiming` records stay unchanged).
/// - Preserves `start <= end` and non-negative finite seconds.
/// - Preserves neighbor monotonicity (`word[i].end <= word[i + 1].start`) across timed words.
#[must_use]
pub fn refine_chronos_2(words: &[WordRecord], samples_16k: &[f32]) -> Vec<WordRecord> {
    let mut out = words.to_vec();
    if out.is_empty() || samples_16k.len() < FFT_SIZE {
        return out;
    }

    let sample_rate_ms = i64::from(SAMPLE_RATE_HZ / 1000);
    let audio_len_ms = (samples_16k.len() as i64) / sample_rate_ms;

    // Collect integer-ms working spans only for valid `Timed` words.
    let mut timed_ms: Vec<Option<(i64, i64)>> = out
        .iter()
        .map(|w| {
            if w.timing_status != TimingStatus::Timed {
                return None;
            }
            let s = seconds_to_ms(w.start?)?;
            let e = seconds_to_ms(w.end?)?;
            if e < s {
                return None;
            }
            Some((s, e))
        })
        .collect();

    // Precompute neighbor bounds from the original sequence so refinements cannot cross.
    let orig_timed = timed_ms.clone();
    let hann = build_hann_window();

    for i in 0..out.len() {
        let Some((orig_start, orig_end)) = orig_timed.get(i).copied().flatten() else {
            continue;
        };
        if orig_start >= audio_len_ms {
            continue;
        }

        let first_ch = first_alpha_lower(&out[i].word);
        let last_ch = last_alpha_lower(&out[i].word);
        let start_fricative = is_turkish_fricative(first_ch);
        let end_fricative = is_turkish_fricative(last_ch);

        let (start_left, start_right) = if is_turkish_plosive(first_ch) {
            (PLOSIVE_LEFT_SNAP_MS, PLOSIVE_RIGHT_SNAP_MS)
        } else if first_ch == Some('ğ') {
            (SOFT_G_SNAP_MS, SOFT_G_SNAP_MS)
        } else {
            (DEFAULT_SNAP_MS, DEFAULT_SNAP_MS)
        };

        let (end_left, end_right) = if last_ch == Some('ğ') {
            (SOFT_G_SNAP_MS, SOFT_G_SNAP_MS)
        } else {
            (DEFAULT_SNAP_MS, DEFAULT_SNAP_MS)
        };

        // Never push left/right past the nearest previous/next timed word,
        // even when one or more untimed (`None`) words sit in between.
        let prev_limit = timed_ms[..i]
            .iter()
            .rev()
            .find_map(|slot| *slot)
            .map(|(_, pe)| pe)
            .unwrap_or(0);
        let next_limit = orig_timed[i + 1..]
            .iter()
            .find_map(|slot| *slot)
            .map(|(ns, _)| ns)
            .unwrap_or(audio_len_ms);

        let safe_left_bound = if prev_limit <= orig_start {
            prev_limit
        } else {
            0
        };
        let safe_right_bound = if next_limit >= orig_end {
            next_limit.min(audio_len_ms)
        } else {
            audio_len_ms
        };

        // Snap start boundary.
        let s_win_lo = (orig_start - start_left).max(safe_left_bound).max(0);
        let s_win_hi = (orig_start + start_right)
            .min(orig_end)
            .min(safe_right_bound);
        let mut new_start = if s_win_hi > s_win_lo {
            snap_onset(samples_16k, &hann, s_win_lo, s_win_hi, start_fricative)
                .unwrap_or(orig_start)
        } else {
            orig_start
        };

        // Snap end boundary.
        let e_win_lo = (orig_end - end_left).max(new_start).max(safe_left_bound);
        let e_win_hi = (orig_end + end_right)
            .min(safe_right_bound)
            .min(audio_len_ms);
        let mut new_end = if e_win_hi > e_win_lo {
            snap_offset(samples_16k, &hann, e_win_lo, e_win_hi, end_fricative).unwrap_or(orig_end)
        } else {
            orig_end
        };

        // Keep strictly inside [safe_left_bound, safe_right_bound] and non-inverted.
        new_start = new_start.clamp(safe_left_bound, audio_len_ms);
        new_end = new_end.clamp(new_start, safe_right_bound);

        if let Some(slot) = timed_ms.get_mut(i) {
            *slot = Some((new_start, new_end));
        }
    }

    // Final monotonicity pass across all valid `Timed` words, even across intervening `None` entries.
    let mut prev_idx: Option<usize> = None;
    for i in 0..timed_ms.len() {
        let Some((cs, ce)) = timed_ms[i] else {
            continue;
        };
        if let Some(p) = prev_idx
            && let Some((ps, pe)) = timed_ms[p]
            && pe > cs
        {
            if ps <= ce && ps <= cs {
                let mid = ((pe + cs) / 2).clamp(ps, ce);
                timed_ms[p] = Some((ps, mid));
                timed_ms[i] = Some((mid, ce.max(mid)));
            } else {
                let clamped_cs = pe;
                timed_ms[i] = Some((clamped_cs, ce.max(clamped_cs)));
            }
        }
        prev_idx = Some(i);
    }

    for (word, span) in out.iter_mut().zip(timed_ms) {
        if let Some((s_ms, e_ms)) = span {
            let final_e = e_ms.max(s_ms);
            word.start = Some(ms_to_seconds(s_ms));
            word.end = Some(ms_to_seconds(final_e));
            word.timing_status = TimingStatus::Timed;
        }
    }

    out
}

/// Bridges small gaps between consecutive `Timed` words without crossing into the
/// next word or fabricating missing timestamps.
///
/// Mirrors the v1.0 gap-closing rule in `logic.py`: when `0 < next.start - cur.end <= bridge_ms`,
/// `cur.end` is extended to `next.start`. Any overlap between monotonic timed neighbors is
/// clamped to `next.start` without inverting `cur`.
#[must_use]
pub fn apply_word_bridge(words: &[WordRecord], bridge_ms: u64) -> Vec<WordRecord> {
    let mut out = words.to_vec();
    let max_gap_ms = i64::try_from(bridge_ms).unwrap_or(i64::MAX);

    for i in 0..out.len().saturating_sub(1) {
        if out[i].timing_status != TimingStatus::Timed
            || out[i + 1].timing_status != TimingStatus::Timed
        {
            continue;
        }
        let (Some(cur_s), Some(cur_e), Some(next_s), Some(_next_e)) = (
            out[i].start.and_then(seconds_to_ms),
            out[i].end.and_then(seconds_to_ms),
            out[i + 1].start.and_then(seconds_to_ms),
            out[i + 1].end.and_then(seconds_to_ms),
        ) else {
            continue;
        };

        if cur_e < cur_s {
            continue;
        }

        let gap_ms = next_s - cur_e;
        if (gap_ms > 0 && gap_ms <= max_gap_ms) || (gap_ms < 0 && next_s >= cur_s) {
            out[i].end = out[i + 1].start;
        }
    }

    out
}

struct FrameFeature {
    center_ms: i64,
    score: f32,
    flux: f32,
}

fn snap_onset(
    samples_16k: &[f32],
    hann: &[f32; FFT_SIZE],
    win_lo_ms: i64,
    win_hi_ms: i64,
    include_fricative: bool,
) -> Option<i64> {
    let frames =
        extract_window_features(samples_16k, hann, win_lo_ms, win_hi_ms, include_fricative);
    if frames.is_empty() {
        return None;
    }

    let peak_score = frames.iter().map(|f| f.score).fold(0.0f32, f32::max);
    if peak_score < MIN_SPEECH_SCORE {
        return None;
    }

    let threshold = (peak_score * ONSET_RATIO).max(MIN_SPEECH_SCORE);
    // Look for a silence -> speech transition inside the search window.
    let saw_quiet = frames.iter().any(|f| f.score < threshold);
    if saw_quiet
        && let Some(first_active_idx) = frames.iter().position(|f| f.score >= threshold)
        && first_active_idx > 0
    {
        // Pick the strongest spectral flux right around the threshold crossing.
        let hi = (first_active_idx + 2).min(frames.len());
        let best = frames[first_active_idx.saturating_sub(1)..hi]
            .iter()
            .max_by(|a, b| a.flux.total_cmp(&b.flux))?;
        return Some(best.center_ms.clamp(win_lo_ms, win_hi_ms));
    }

    // Continuous speech: only adjust if a sharp Spectral Flux peak stands well above baseline.
    let avg_flux = frames.iter().map(|f| f.flux).sum::<f32>() / (frames.len() as f32);
    let peak = frames.iter().max_by(|a, b| a.flux.total_cmp(&b.flux))?;
    if avg_flux > 1e-5 && peak.flux >= avg_flux * FLUX_CONTRAST_RATIO {
        return Some(peak.center_ms.clamp(win_lo_ms, win_hi_ms));
    }

    None
}

fn snap_offset(
    samples_16k: &[f32],
    hann: &[f32; FFT_SIZE],
    win_lo_ms: i64,
    win_hi_ms: i64,
    include_fricative: bool,
) -> Option<i64> {
    let frames =
        extract_window_features(samples_16k, hann, win_lo_ms, win_hi_ms, include_fricative);
    if frames.is_empty() {
        return None;
    }

    let peak_score = frames.iter().map(|f| f.score).fold(0.0f32, f32::max);
    if peak_score < MIN_SPEECH_SCORE {
        return None;
    }

    let threshold = (peak_score * OFFSET_RATIO).max(MIN_SPEECH_SCORE);
    let saw_quiet_tail = frames.last().is_some_and(|f| f.score < threshold);
    if saw_quiet_tail && let Some(last_active) = frames.iter().rev().find(|f| f.score >= threshold)
    {
        return Some(last_active.center_ms.clamp(win_lo_ms, win_hi_ms));
    }

    None
}

fn extract_window_features(
    samples_16k: &[f32],
    hann: &[f32; FFT_SIZE],
    win_lo_ms: i64,
    win_hi_ms: i64,
    include_fricative: bool,
) -> Vec<FrameFeature> {
    let sample_rate_ms = (SAMPLE_RATE_HZ / 1000) as usize;
    let lo_sample = (win_lo_ms.max(0) as usize).saturating_mul(sample_rate_ms);
    let hi_sample = (win_hi_ms.max(0) as usize)
        .saturating_mul(sample_rate_ms)
        .min(samples_16k.len());

    if hi_sample <= lo_sample {
        return Vec::new();
    }

    let half_fft = FFT_SIZE / 2;
    let mut features = Vec::new();
    let mut prev_mag = [0.0f32; HALF_BINS];
    let mut has_prev = false;
    let mut real = [0.0f32; FFT_SIZE];
    let mut imag = [0.0f32; FFT_SIZE];
    let mut mag = [0.0f32; HALF_BINS];

    let mut center_sample = lo_sample;
    while center_sample <= hi_sample {
        let frame_start = center_sample as isize - half_fft as isize;
        for (k, &w) in hann.iter().enumerate() {
            let idx = frame_start + k as isize;
            let s = if idx >= 0 && (idx as usize) < samples_16k.len() {
                samples_16k[idx as usize]
            } else {
                0.0
            };
            real[k] = if s.is_finite() { s * w } else { 0.0 };
            imag[k] = 0.0;
        }

        fft_radix2_128(&mut real, &mut imag);

        let inv_n = 1.0 / (FFT_SIZE as f32);
        for k in 0..HALF_BINS {
            mag[k] = (real[k] * real[k] + imag[k] * imag[k]).sqrt() * inv_n;
        }

        // Band 1: speech core (375..3375 Hz).
        let speech_sq: f32 = mag[SPEECH_BIN_START..=SPEECH_BIN_END]
            .iter()
            .map(|v| v * v)
            .sum();
        let speech_count = (SPEECH_BIN_END - SPEECH_BIN_START + 1) as f32;
        let speech_rms = (speech_sq / speech_count).sqrt();

        // Band 2: out-of-band noise (<300 Hz rumble + >3400 Hz hiss).
        let low_sq: f32 = mag[1..SPEECH_BIN_START].iter().map(|v| v * v).sum();
        let high_sq: f32 = mag[HIGH_BIN_START..HALF_BINS].iter().map(|v| v * v).sum();
        let noise_count = ((SPEECH_BIN_START - 1) + (HALF_BINS - HIGH_BIN_START)) as f32;
        let noise_rms = ((low_sq + high_sq) / noise_count).sqrt();

        let snr = speech_rms / (noise_rms + 1e-4);
        let mut score = speech_rms * (snr / (1.0 + snr));

        if include_fricative {
            let fric_sq: f32 = mag[FRIC_BIN_START..HALF_BINS].iter().map(|v| v * v).sum();
            let fric_count = (HALF_BINS - FRIC_BIN_START) as f32;
            let fric_rms = (fric_sq / fric_count).sqrt();
            score += 0.6 * fric_rms;
        }

        let flux = if has_prev {
            let pos_diff: f32 = (SPEECH_BIN_START..HALF_BINS)
                .map(|k| (mag[k] - prev_mag[k]).max(0.0))
                .sum();
            pos_diff / ((HALF_BINS - SPEECH_BIN_START) as f32)
        } else {
            0.0
        };

        prev_mag = mag;
        has_prev = true;

        features.push(FrameFeature {
            center_ms: (center_sample as i64) / (sample_rate_ms as i64),
            score,
            flux,
        });

        center_sample = center_sample.saturating_add(HOP_SAMPLES);
    }

    features
}

fn build_hann_window() -> [f32; FFT_SIZE] {
    let mut win = [0.0f32; FFT_SIZE];
    let denom = (FFT_SIZE - 1) as f32;
    for (i, slot) in win.iter_mut().enumerate() {
        *slot = 0.5 * (1.0 - (2.0 * PI * (i as f32) / denom).cos());
    }
    win
}

/// Iterative in-place radix-2 Cooley-Tukey FFT for fixed size `128`.
fn fft_radix2_128(real: &mut [f32; FFT_SIZE], imag: &mut [f32; FFT_SIZE]) {
    // Bit-reversal permutation (7 bits for N = 128).
    for i in 0..FFT_SIZE {
        let j = (i as u8).reverse_bits() as usize >> 1;
        if i < j {
            real.swap(i, j);
            imag.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len / 2;
        let angle_step = -2.0 * PI / (len as f32);
        let mut start = 0usize;
        while start < FFT_SIZE {
            for k in 0..half {
                let angle = angle_step * (k as f32);
                let wr = angle.cos();
                let wi = angle.sin();
                let even_idx = start + k;
                let odd_idx = even_idx + half;
                let tr = wr * real[odd_idx] - wi * imag[odd_idx];
                let ti = wr * imag[odd_idx] + wi * real[odd_idx];
                real[odd_idx] = real[even_idx] - tr;
                imag[odd_idx] = imag[even_idx] - ti;
                real[even_idx] += tr;
                imag[even_idx] += ti;
            }
            start += len;
        }
        len *= 2;
    }
}

fn first_alpha_lower(word: &str) -> Option<char> {
    word.chars().find(|c| c.is_alphabetic()).map(tr_lower_char)
}

fn last_alpha_lower(word: &str) -> Option<char> {
    word.chars()
        .rev()
        .find(|c| c.is_alphabetic())
        .map(tr_lower_char)
}

const fn is_turkish_plosive(ch: Option<char>) -> bool {
    matches!(ch, Some('p' | 't' | 'k' | 'ç'))
}

const fn is_turkish_fricative(ch: Option<char>) -> bool {
    matches!(ch, Some('s' | 'ş' | 'f' | 'h'))
}
