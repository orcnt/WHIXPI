//! High-quality mono resampling to canonical 16 kHz via `rubato 5.2.0`.
//!
//! When input audio is already at 16 kHz, the buffer passes through with zero copy.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use whixpi_core::{Result, SAMPLE_RATE_HZ, WhixpiError};

const RESAMPLE_CHUNK_SIZE: usize = 1024;

/// Upper bound on accepted source audio sample rate (768 kHz covers DXD/hi-res PCM).
pub const MAX_SOURCE_SAMPLE_RATE_HZ: u32 = 768_000;

/// Upper bound on mono input samples passed to `rubato` (~1 GiB of `f32`).
pub const MAX_RESAMPLE_INPUT_SAMPLES: usize = 256 * 1024 * 1024;

/// Upper bound on allocated 16 kHz mono output samples (~4.66 hours / ~1 GiB of `f32`).
pub const MAX_RESAMPLE_OUTPUT_SAMPLES: usize = 256 * 1024 * 1024;

fn validate_resample_params(input_len: usize, source_rate: u32) -> Result<()> {
    if source_rate == 0 {
        return Err(WhixpiError::AudioDecode(
            "cannot resample audio with sample rate 0 Hz".to_string(),
        ));
    }
    if source_rate > MAX_SOURCE_SAMPLE_RATE_HZ {
        return Err(WhixpiError::AudioDecode(format!(
            "cannot resample audio with unsupported sample rate {source_rate} Hz (max {MAX_SOURCE_SAMPLE_RATE_HZ} Hz)"
        )));
    }
    if input_len > MAX_RESAMPLE_INPUT_SAMPLES {
        return Err(WhixpiError::AudioDecode(format!(
            "input audio length ({input_len} samples) exceeds safety limit ({MAX_RESAMPLE_INPUT_SAMPLES} samples)"
        )));
    }
    if input_len > 0 && source_rate != SAMPLE_RATE_HZ {
        let estimated_out = (input_len as u128)
            .saturating_mul(u128::from(SAMPLE_RATE_HZ))
            .div_ceil(u128::from(source_rate));
        if estimated_out > MAX_RESAMPLE_OUTPUT_SAMPLES as u128 {
            return Err(WhixpiError::AudioDecode(format!(
                "estimated resampled output length ({estimated_out} samples) exceeds safety limit ({MAX_RESAMPLE_OUTPUT_SAMPLES} samples)"
            )));
        }
    }
    Ok(())
}

/// Resamples mono `f32` audio from `source_rate` Hz to [`SAMPLE_RATE_HZ`] (16 kHz).
pub fn resample_to_16k_mono(samples: Vec<f32>, source_rate: u32) -> Result<Vec<f32>> {
    validate_resample_params(samples.len(), source_rate)?;
    if samples.is_empty() || source_rate == SAMPLE_RATE_HZ {
        return Ok(samples);
    }

    let input_len = samples.len();
    let mut resampler = Fft::<f32>::new(
        source_rate as usize,
        SAMPLE_RATE_HZ as usize,
        RESAMPLE_CHUNK_SIZE,
        1,
        FixedSync::Both,
    )
    .map_err(|err| {
        WhixpiError::AudioDecode(format!(
            "failed to initialize rubato FFT resampler ({source_rate} Hz -> {SAMPLE_RATE_HZ} Hz): {err}"
        ))
    })?;

    let input_adapter = InterleavedSlice::new(&samples, 1, input_len).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to wrap input audio buffer: {err}"))
    })?;

    let needed_out = resampler.process_all_needed_output_len(input_len);
    if needed_out > MAX_RESAMPLE_OUTPUT_SAMPLES {
        return Err(WhixpiError::AudioDecode(format!(
            "resampled output buffer ({needed_out} samples) exceeds safety limit ({MAX_RESAMPLE_OUTPUT_SAMPLES} samples)"
        )));
    }
    let mut out = vec![0.0_f32; needed_out];
    let mut output_adapter = InterleavedSlice::new_mut(&mut out, 1, needed_out).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to wrap output audio buffer: {err}"))
    })?;

    let (_read, written) = resampler
        .process_all_into_buffer(&input_adapter, &mut output_adapter, input_len, None)
        .map_err(|err| WhixpiError::AudioDecode(format!("rubato resampling failed: {err}")))?;

    out.truncate(written);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k_with_accurate_duration()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // 1 second of 440 Hz tone at 48 kHz
        let input_rate = 48_000u32;
        let samples: Vec<f32> = (0..input_rate)
            .map(|i| {
                let t = (i as f32) / (input_rate as f32);
                (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5
            })
            .collect();

        let out = resample_to_16k_mono(samples, input_rate)?;
        let expected = 16_000usize;
        let diff = out.len().abs_diff(expected);
        assert!(
            diff <= 64,
            "expected ~{expected} samples at 16 kHz, got {} (diff {diff})",
            out.len()
        );
        Ok(())
    }

    #[test]
    fn passthrough_16k_preserves_exact_samples()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let input = vec![0.1_f32, -0.2, 0.3, 0.0];
        let expected = input.clone();
        let out = resample_to_16k_mono(input, SAMPLE_RATE_HZ)?;
        assert_eq!(out, expected);
        Ok(())
    }

    #[test]
    fn rejects_zero_and_excessive_sample_rates_and_buffer_sizes() {
        for bad_rate in [0_u32, MAX_SOURCE_SAMPLE_RATE_HZ + 1, u32::MAX] {
            assert!(matches!(
                resample_to_16k_mono(Vec::new(), bad_rate),
                Err(WhixpiError::AudioDecode(_))
            ));
            assert!(matches!(
                resample_to_16k_mono(vec![0.1, -0.1], bad_rate),
                Err(WhixpiError::AudioDecode(_))
            ));
        }

        assert!(
            validate_resample_params(MAX_RESAMPLE_INPUT_SAMPLES, MAX_SOURCE_SAMPLE_RATE_HZ).is_ok()
        );
        assert!(matches!(
            validate_resample_params(MAX_RESAMPLE_INPUT_SAMPLES + 1, 48_000),
            Err(WhixpiError::AudioDecode(_))
        ));
        // 1 Hz -> 16 kHz upsample of 20_000 samples estimates 320M output samples (> 256M cap).
        assert!(matches!(
            validate_resample_params(20_000, 1),
            Err(WhixpiError::AudioDecode(_))
        ));
    }

    #[test]
    fn resamples_192k_to_16k_with_accurate_duration()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let input_rate = 192_000_u32;
        let frames = 48_000_usize; // 0.25 s
        let samples: Vec<f32> = (0..frames)
            .map(|i| {
                let t = (i as f32) / (input_rate as f32);
                (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.4
            })
            .collect();
        let out = resample_to_16k_mono(samples, input_rate)?;
        assert!(out.len().abs_diff(4_000) <= 64, "got {} samples", out.len());
        assert!(out.iter().all(|s| s.is_finite()));
        Ok(())
    }
}
