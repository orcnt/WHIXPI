//! Multi-channel to mono downmixing with smart 5.1 center-channel (`FC`) selection.
//!
//! For 6-channel (5.1) layouts `[FL, FR, FC, LFE, SL, SR]` in `ContentMode::Film`:
//! when the center channel carries meaningful speech energy
//! (`fc_rms >= 0.35 * mix_rms && fc_rms > 1e-4`), the downmix prioritizes `FC`
//! (`0.75 * FC + 0.25 * L/R_avg`). Otherwise, standard weighted mono downmix is used.

use whixpi_core::ContentMode;

const FC_RATIO_THRESHOLD: f64 = 0.35;
const FC_MIN_RMS: f64 = 1e-4;
const FC_WEIGHT: f32 = 0.75;
const LR_WEIGHT: f32 = 0.25;

/// Computes RMS over `f32` samples using an `f64` accumulator to prevent drift on long media.
#[must_use]
pub fn rms_f32(samples: &[f32]) -> f64 {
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

/// Computes per-channel RMS for interleaved PCM audio.
#[must_use]
pub fn channel_rms(interleaved: &[f32], channels: usize) -> Vec<f64> {
    if channels == 0 || interleaved.is_empty() {
        return Vec::new();
    }
    let frames = interleaved.len() / channels;
    if frames == 0 {
        return vec![0.0; channels];
    }

    let mut sum_sq = vec![0.0_f64; channels];
    for frame in interleaved.chunks_exact(channels) {
        for (ch, &sample) in frame.iter().enumerate() {
            let v = if sample.is_finite() {
                f64::from(sample)
            } else {
                0.0
            };
            sum_sq[ch] += v * v;
        }
    }

    let frames_f64 = frames as f64;
    sum_sq
        .into_iter()
        .map(|acc| (acc / frames_f64).sqrt())
        .collect()
}

/// Downmixes interleaved multi-channel PCM into mono `f32`.
///
/// Returns `(mono_samples, used_center_channel)`.
#[must_use]
pub fn downmix_to_mono(
    interleaved: &[f32],
    channels: usize,
    mode: ContentMode,
) -> (Vec<f32>, bool) {
    if channels == 0 || interleaved.is_empty() {
        return (Vec::new(), false);
    }

    if channels == 1 {
        let mono = interleaved.iter().map(|&s| sanitize_sample(s)).collect();
        return (mono, false);
    }

    let frames = interleaved.len() / channels;
    let mut mono = Vec::with_capacity(frames);

    if channels == 6 {
        let rms_per_ch = channel_rms(interleaved, 6);
        let fc_rms = rms_per_ch[2];
        let mix_rms = rms_per_ch.iter().sum::<f64>() / 6.0;
        let prefer_fc = mode.preset().prefer_center_channel_5_1
            && fc_rms >= FC_RATIO_THRESHOLD * mix_rms
            && fc_rms > FC_MIN_RMS;

        if prefer_fc {
            for frame in interleaved.as_chunks::<6>().0 {
                let fl = sanitize_sample(frame[0]);
                let fr = sanitize_sample(frame[1]);
                let fc = sanitize_sample(frame[2]);
                let lr_avg = 0.5 * (fl + fr);
                mono.push((FC_WEIGHT * fc + LR_WEIGHT * lr_avg).clamp(-1.0, 1.0));
            }
            return (mono, true);
        }

        // Standard ITU-R BS.775-3 inspired weighted mono downmix excluding LFE rumble.
        const W_FL: f32 = 0.707_106_77;
        const W_FR: f32 = 0.707_106_77;
        const W_FC: f32 = 1.0;
        const W_SL: f32 = 0.5;
        const W_SR: f32 = 0.5;
        const NORM: f32 = W_FL + W_FR + W_FC + W_SL + W_SR;

        for frame in interleaved.as_chunks::<6>().0 {
            let mixed = W_FL * sanitize_sample(frame[0])
                + W_FR * sanitize_sample(frame[1])
                + W_FC * sanitize_sample(frame[2])
                + W_SL * sanitize_sample(frame[4])
                + W_SR * sanitize_sample(frame[5]);
            mono.push((mixed / NORM).clamp(-1.0, 1.0));
        }
        return (mono, false);
    }

    if channels == 2 {
        for frame in interleaved.as_chunks::<2>().0 {
            let l = sanitize_sample(frame[0]);
            let r = sanitize_sample(frame[1]);
            mono.push(0.5 * (l + r));
        }
        return (mono, false);
    }

    let inv_ch = 1.0 / (channels as f32);
    for frame in interleaved.chunks_exact(channels) {
        let sum: f32 = frame.iter().map(|&s| sanitize_sample(s)).sum();
        mono.push((sum * inv_ch).clamp(-1.0, 1.0));
    }
    (mono, false)
}

#[inline]
fn sanitize_sample(s: f32) -> f32 {
    if s.is_finite() { s } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn film_mode_5_1_prioritizes_active_center_channel() {
        let frames = 1600usize;
        let mut interleaved = Vec::with_capacity(frames * 6);
        for i in 0..frames {
            let phase = (i as f32) * 0.1;
            let lr_bg = 0.2 * phase.sin();
            let fc_voice = 0.8 * (phase * 2.0).sin();
            // [FL, FR, FC, LFE, SL, SR]
            interleaved.extend_from_slice(&[lr_bg, lr_bg, fc_voice, 0.0, 0.05, 0.05]);
        }

        let (mono, used_fc) = downmix_to_mono(&interleaved, 6, ContentMode::Film);
        assert!(used_fc);
        assert_eq!(mono.len(), frames);

        let expected0 = FC_WEIGHT * interleaved[2] + LR_WEIGHT * interleaved[0];
        let sample10 = 10 * 6;
        let expected10 = FC_WEIGHT * interleaved[sample10 + 2]
            + LR_WEIGHT * 0.5 * (interleaved[sample10] + interleaved[sample10 + 1]);
        assert!((mono[0] - expected0).abs() < 1e-6);
        assert!((mono[10] - expected10).abs() < 1e-6);
    }

    #[test]
    fn film_mode_5_1_falls_back_when_center_channel_is_silent() {
        let frames = 1600usize;
        let mut interleaved = Vec::with_capacity(frames * 6);
        for i in 0..frames {
            let sig = 0.6 * ((i as f32) * 0.08).sin();
            // Silent FC (index 2 = 0.0), active FL/FR
            interleaved.extend_from_slice(&[sig, sig, 0.0, 0.1, 0.2 * sig, 0.2 * sig]);
        }

        let (mono, used_fc) = downmix_to_mono(&interleaved, 6, ContentMode::Film);
        assert!(!used_fc);
        assert_eq!(mono.len(), frames);

        // Energy should remain clearly audible from FL/FR weighted mix (not collapsed to silence)
        let out_rms = rms_f32(&mono);
        assert!(out_rms > 0.15);
    }

    #[test]
    fn video_mode_does_not_enable_5_1_center_boost() {
        let frames = 256usize;
        let mut interleaved = Vec::with_capacity(frames * 6);
        for _ in 0..frames {
            interleaved.extend_from_slice(&[0.0, 0.0, 0.8, 0.0, 0.0, 0.0]);
        }
        let (_mono, used_fc) = downmix_to_mono(&interleaved, 6, ContentMode::Video);
        assert!(!used_fc);
    }
}
