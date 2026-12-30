//! Zero-dependency energy + Zero-Crossing Rate (ZCR) fallback VAD engine.

use whixpi_core::{ModePreset, Result, SAMPLE_RATE_HZ, SpeechSegment, VadEngine};

use crate::segments::segments_from_frame_probs;

/// 30 ms analysis window at 16 kHz (`480` samples).
pub const ENERGY_FRAME_SAMPLES: usize = (SAMPLE_RATE_HZ as usize) * 30 / 1000;

const SILENCE_RMS_FLOOR: f64 = 1e-4;
const BASE_NOISE_GATE: f64 = 0.008;
const MAX_ADAPTIVE_NOISE_FLOOR: f64 = 0.015;
const ENERGY_DYNAMIC_SPAN: f64 = 0.045;

/// Lightweight 30 ms windowed RMS + ZCR voice activity detector.
///
/// Used as the default deterministic fallback when `silero_vad.onnx` is not installed.
#[derive(Debug, Default, Clone, Copy)]
pub struct EnergyVad;

impl EnergyVad {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl VadEngine for EnergyVad {
    fn name(&self) -> &'static str {
        "energy_vad"
    }

    fn detect_speech(
        &mut self,
        samples_16k: &[f32],
        preset: &ModePreset,
    ) -> Result<Vec<SpeechSegment>> {
        if samples_16k.is_empty() {
            return Ok(Vec::new());
        }

        let frame_count = samples_16k.len().div_ceil(ENERGY_FRAME_SAMPLES);
        let mut frame_rms = Vec::with_capacity(frame_count);
        let mut frame_zcr = Vec::with_capacity(frame_count);

        for chunk in samples_16k.chunks(ENERGY_FRAME_SAMPLES) {
            frame_rms.push(compute_rms(chunk));
            frame_zcr.push(compute_zcr(chunk));
        }

        // Estimate noise floor from the 20th percentile, capped so continuous speech never masks itself.
        let mut sorted_rms = frame_rms.clone();
        sorted_rms.sort_by(|a, b| a.total_cmp(b));
        let p20_idx = sorted_rms.len() / 5;
        let p20 = sorted_rms
            .get(p20_idx)
            .copied()
            .unwrap_or(0.0)
            .min(MAX_ADAPTIVE_NOISE_FLOOR);
        let noise_gate = (p20 * 2.5).max(BASE_NOISE_GATE);

        let mut probs = Vec::with_capacity(frame_count);
        for (&rms, &zcr) in frame_rms.iter().zip(frame_zcr.iter()) {
            if rms < SILENCE_RMS_FLOOR {
                probs.push(0.0);
                continue;
            }
            let energy_score = ((rms - noise_gate) / ENERGY_DYNAMIC_SPAN).clamp(0.0, 1.0);
            // Human speech typically has ZCR in [0.005, 0.55]. Penalize DC hum and broadband hiss.
            let zcr_weight = if (0.005..=0.55).contains(&zcr) {
                1.0
            } else {
                0.45
            };
            probs.push((energy_score * zcr_weight) as f32);
        }

        Ok(segments_from_frame_probs(
            &probs,
            ENERGY_FRAME_SAMPLES,
            samples_16k.len(),
            preset,
        ))
    }
}

fn compute_rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = if s.is_finite() { f64::from(s) } else { 0.0 };
            v * v
        })
        .sum();
    (sum_sq / (samples.len() as f64)).sqrt()
}

fn compute_zcr(samples: &[f32]) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let mut crossings = 0usize;
    let mut prev = if samples[0].is_finite() {
        samples[0]
    } else {
        0.0
    };
    for &sample in &samples[1..] {
        let cur = if sample.is_finite() { sample } else { 0.0 };
        if (prev >= 0.0 && cur < 0.0) || (prev < 0.0 && cur >= 0.0) {
            crossings += 1;
        }
        prev = cur;
    }
    (crossings as f64) / ((samples.len() - 1) as f64)
}

#[cfg(test)]
mod tests {
    use whixpi_core::ContentMode;

    use super::*;

    #[test]
    fn pure_silence_returns_zero_segments() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut vad = EnergyVad::new();
        let silence = vec![0.0_f32; (SAMPLE_RATE_HZ as usize) * 5];
        let segments = vad.detect_speech(&silence, &ContentMode::Video.preset())?;
        assert!(segments.is_empty());
        Ok(())
    }

    #[test]
    fn detects_speech_like_burst_and_merges_short_gap()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let sr = SAMPLE_RATE_HZ as usize;
        let mut audio = vec![0.0_f32; sr * 3];
        // Two 400 ms bursts at 300 Hz separated by a 100 ms gap (< 350 ms Video min_silence_ms)
        for (i, sample) in audio.iter_mut().enumerate().skip(sr / 2).take(sr * 4 / 10) {
            *sample = 0.25 * (2.0 * std::f32::consts::PI * 300.0 * (i as f32) / (sr as f32)).sin();
        }
        let burst2_start = sr / 2 + sr * 5 / 10;
        for (i, sample) in audio
            .iter_mut()
            .enumerate()
            .skip(burst2_start)
            .take(sr * 4 / 10)
        {
            *sample = 0.25 * (2.0 * std::f32::consts::PI * 320.0 * (i as f32) / (sr as f32)).sin();
        }

        let mut vad = EnergyVad::new();
        let segments = vad.detect_speech(&audio, &ContentMode::Video.preset())?;
        assert_eq!(segments.len(), 1);
        assert!(segments[0].start_seconds() <= 0.55);
        assert!(segments[0].end_seconds() >= 1.35);
        Ok(())
    }

    #[test]
    fn ignores_short_click_below_min_speech_ms()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let sr = SAMPLE_RATE_HZ as usize;
        let mut audio = vec![0.0_f32; sr];
        // 30 ms click (below 150 ms min_speech_ms even with 200 ms hangover? use 0 ms check by high freq/low dur)
        for (i, sample) in audio.iter_mut().enumerate().take(1120).skip(1000) {
            *sample = 0.2 * (2.0 * std::f32::consts::PI * 400.0 * (i as f32) / (sr as f32)).sin();
        }
        let mut vad = EnergyVad::new();
        let mut preset = ContentMode::Video.preset();
        preset.min_speech_ms = 500;
        let segments = vad.detect_speech(&audio, &preset)?;
        assert!(segments.is_empty());
        Ok(())
    }
}
