//! Shared VAD hysteresis, hangover (200 ms), gap merging, and minimum-duration filtering.

use whixpi_core::{ModePreset, SAMPLE_RATE_HZ, SpeechSegment};

/// Post-speech hangover duration keeping trailing consonants intact.
pub const HANGOVER_MS: u32 = 200;

/// Converts per-frame speech probabilities into merged [`SpeechSegment`] ranges.
#[must_use]
pub fn segments_from_frame_probs(
    probs: &[f32],
    frame_samples: usize,
    total_samples: usize,
    preset: &ModePreset,
) -> Vec<SpeechSegment> {
    if probs.is_empty() || frame_samples == 0 || total_samples == 0 {
        return Vec::new();
    }

    let sr = u64::from(SAMPLE_RATE_HZ);
    let hangover_frames = ms_to_frames(HANGOVER_MS, frame_samples, sr);
    let min_silence_samples = u64::from(preset.min_silence_ms) * sr / 1000;
    let min_speech_samples = u64::from(preset.min_speech_ms) * sr / 1000;
    let threshold = preset.vad_threshold;
    let total_u64 = total_samples as u64;
    let frame_u64 = frame_samples as u64;

    let mut raw: Vec<(usize, usize)> = Vec::new();
    let mut in_speech = false;
    let mut start_frame = 0usize;
    let mut last_active_frame = 0usize;
    let mut hangover_left = 0usize;

    for (idx, &prob) in probs.iter().enumerate() {
        let active = prob.is_finite() && prob >= threshold;
        if active {
            if !in_speech {
                in_speech = true;
                start_frame = idx;
            }
            last_active_frame = idx;
            hangover_left = hangover_frames;
        } else if in_speech {
            if hangover_left > 0 {
                hangover_left -= 1;
                last_active_frame = idx;
            } else {
                raw.push((start_frame, last_active_frame + 1));
                in_speech = false;
            }
        }
    }

    if in_speech {
        raw.push((start_frame, last_active_frame + 1));
    }

    if raw.is_empty() {
        return Vec::new();
    }

    // Merge segments separated by silence shorter than min_silence_ms.
    let mut merged: Vec<(u64, u64, usize, usize)> = Vec::with_capacity(raw.len());
    for (sf, ef) in raw {
        let start_sample = (sf as u64).saturating_mul(frame_u64).min(total_u64);
        let end_sample = (ef as u64).saturating_mul(frame_u64).min(total_u64);
        if end_sample <= start_sample {
            continue;
        }

        if let Some(prev) = merged.last_mut() {
            let gap = start_sample.saturating_sub(prev.1);
            if gap < min_silence_samples {
                prev.1 = end_sample;
                prev.3 = ef;
                continue;
            }
        }
        merged.push((start_sample, end_sample, sf, ef));
    }

    // Filter out segments shorter than min_speech_ms and compute average speech probability.
    let mut out = Vec::with_capacity(merged.len());
    for (start_sample, end_sample, sf, ef) in merged {
        if end_sample.saturating_sub(start_sample) < min_speech_samples {
            continue;
        }
        let slice_end = ef.min(probs.len());
        let slice_start = sf.min(slice_end);
        let avg_speech_prob = if slice_end > slice_start {
            let sum: f32 = probs[slice_start..slice_end]
                .iter()
                .copied()
                .filter(|p| p.is_finite())
                .sum();
            (sum / ((slice_end - slice_start) as f32)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.push(SpeechSegment {
            start_sample,
            end_sample,
            avg_speech_prob,
        });
    }

    out
}

fn ms_to_frames(ms: u32, frame_samples: usize, sample_rate_hz: u64) -> usize {
    let samples = u64::from(ms) * sample_rate_hz / 1000;
    let frames = samples.div_ceil(frame_samples as u64);
    usize::try_from(frames).unwrap_or(usize::MAX)
}
