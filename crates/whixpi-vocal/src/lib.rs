pub mod overlap_add;
pub mod separator;

use std::path::PathBuf;

use whixpi_core::{AudioChunk, Result, VocalSeparator, WhixpiError};

pub use overlap_add::{
    DEFAULT_CHUNK_SAMPLES_16K, DEFAULT_OVERLAP_SAMPLES_16K, DEFAULT_SAMPLE_RATE_HZ,
    OverlapAddConfig, OverlapAddReport, StereoChannels, WindowFrame, build_hann_crossfade_window,
    compute_windows, hann_window, run_overlap_add_mono, run_overlap_add_stereo, sanitize_and_clamp,
    sanitize_non_finite,
};
pub use separator::{
    OnnxVocalSeparator, OnnxVocalSeparatorConfig, PENDING_SHA256, VocalChunkRunner,
    sha256_file_hex, validate_expected_sha256, validate_model_file,
};

/// Pass-through separator used for Video, Film, and Podcast modes (zero overhead, zero degradation).
#[derive(Debug, Default)]
pub struct PassthroughVocalSeparator;

impl VocalSeparator for PassthroughVocalSeparator {
    fn name(&self) -> &'static str {
        "passthrough"
    }

    fn separate_vocals(&mut self, chunk: &AudioChunk) -> Result<AudioChunk> {
        Ok(chunk.clone())
    }
}

/// MIT Demucs v4 ONNX vocal separator wrapper for `ContentMode::Music`.
pub struct DemucsVocalSeparator {
    model_path: PathBuf,
}

impl DemucsVocalSeparator {
    pub fn new(model_path: PathBuf) -> Result<Self> {
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "Demucs v4 MIT ONNX model file is not installed".to_string(),
            ));
        }
        Ok(Self { model_path })
    }

    #[must_use]
    pub fn model_path(&self) -> &std::path::Path {
        &self.model_path
    }
}

impl VocalSeparator for DemucsVocalSeparator {
    fn name(&self) -> &'static str {
        "demucs-v4-mit"
    }

    fn separate_vocals(&mut self, chunk: &AudioChunk) -> Result<AudioChunk> {
        if chunk.samples.is_empty() {
            return Ok(chunk.clone());
        }
        if !self.model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "Demucs v4 MIT ONNX model file missing at runtime".to_string(),
            ));
        }
        // Fail closed instead of silently returning unseparated audio while ONNX Demucs
        // runtime wiring is deferred to v1.1 (use OnnxVocalSeparator with a verified runner
        // or PassthroughVocalSeparator explicitly).
        Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT ONNX runtime separation is not wired in this build; use OnnxVocalSeparator with a verified VocalChunkRunner or PassthroughVocalSeparator"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::PI;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use whixpi_core::SAMPLE_RATE_HZ;

    use super::*;
    use crate::separator::sha256_bytes_hex;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> std::io::Result<PathBuf> {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "whixpi_vocal_test_{}_{}_{}",
            std::process::id(),
            label,
            id
        ));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    struct IdentityRunner {
        chunk_samples: usize,
        calls: usize,
    }

    impl VocalChunkRunner for IdentityRunner {
        fn name(&self) -> &'static str {
            "identity-test-runner"
        }

        fn chunk_samples(&self) -> usize {
            self.chunk_samples
        }

        fn separate_chunk_stereo(
            &mut self,
            left: &[f32],
            right: &[f32],
        ) -> Result<(Vec<f32>, Vec<f32>)> {
            self.calls = self.calls.saturating_add(1);
            Ok((left.to_vec(), right.to_vec()))
        }
    }

    struct ScaleAndNanRunner {
        chunk_samples: usize,
        gain: f32,
        inject_bad_at: Option<usize>,
    }

    impl VocalChunkRunner for ScaleAndNanRunner {
        fn name(&self) -> &'static str {
            "scale-and-nan-test-runner"
        }

        fn chunk_samples(&self) -> usize {
            self.chunk_samples
        }

        fn separate_chunk_stereo(
            &mut self,
            left: &[f32],
            right: &[f32],
        ) -> Result<(Vec<f32>, Vec<f32>)> {
            let mut out_l: Vec<f32> = left.iter().map(|s| s * self.gain).collect();
            let mut out_r: Vec<f32> = right.iter().map(|s| s * self.gain).collect();
            if let Some(idx) = self.inject_bad_at
                && idx < out_l.len()
            {
                out_l[idx] = f32::NAN;
                out_r[idx] = f32::INFINITY;
            }
            Ok((out_l, out_r))
        }
    }

    struct WrongSizeRunner {
        chunk_samples: usize,
    }

    impl VocalChunkRunner for WrongSizeRunner {
        fn name(&self) -> &'static str {
            "wrong-size-runner"
        }

        fn chunk_samples(&self) -> usize {
            self.chunk_samples
        }

        fn separate_chunk_stereo(
            &mut self,
            left: &[f32],
            _right: &[f32],
        ) -> Result<(Vec<f32>, Vec<f32>)> {
            Ok((vec![0.0; left.len().saturating_sub(1)], Vec::new()))
        }
    }

    fn make_sine(len: usize, freq_hz: f32, sample_rate: u32, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * ((2.0 * PI * freq_hz * (i as f32)) / (sample_rate as f32)).sin())
            .collect()
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b.iter())
            .map(|(&x, &y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    fn write_dummy_model(label: &str, bytes: &[u8]) -> std::io::Result<(PathBuf, PathBuf, String)> {
        let dir = temp_dir(label)?;
        let path = dir.join("htdemucs.onnx");
        fs::write(&path, bytes)?;
        let digest = sha256_bytes_hex(bytes);
        Ok((dir, path, digest))
    }

    #[test]
    fn passthrough_preserves_chunk_identically() -> TestResult {
        let mut sep = PassthroughVocalSeparator;
        let input = AudioChunk {
            start_sample: 16_000,
            sample_rate: SAMPLE_RATE_HZ,
            samples: vec![0.1, -0.2, 0.3],
        };
        let out = sep.separate_vocals(&input)?;
        assert_eq!(sep.name(), "passthrough");
        assert_eq!(out.start_sample, 16_000);
        assert_eq!(out.sample_rate, SAMPLE_RATE_HZ);
        assert_eq!(out.samples, input.samples);
        Ok(())
    }

    #[test]
    fn default_overlap_add_config_matches_4gb_budget() -> TestResult {
        let cfg = OverlapAddConfig::default();
        cfg.validate()?;
        assert_eq!(cfg.chunk_samples, 124_800);
        assert_eq!(cfg.overlap_samples, 31_200);
        assert_eq!(cfg.sample_rate, 16_000);
        assert_eq!(cfg.hop_samples(), 93_600);
        assert!((cfg.chunk_seconds() - 7.8).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn invalid_overlap_add_configs_are_rejected() {
        assert!(OverlapAddConfig::new(0, 0, 16_000).is_err());
        assert!(OverlapAddConfig::new(1024, 0, 0).is_err());
        assert!(OverlapAddConfig::new(1024, 1024, 16_000).is_err());
        assert!(OverlapAddConfig::new(1024, 1200, 16_000).is_err());
        assert!(OverlapAddConfig::new(1024, 513, 16_000).is_err());
        assert!(OverlapAddConfig::new(1024, 512, 16_000).is_ok());
    }

    #[test]
    fn hann_crossfade_cola_exact_reconstruction_25_and_50_percent() -> TestResult {
        for overlap in [256usize, 512usize] {
            let cfg = OverlapAddConfig::new(1024, overlap, SAMPLE_RATE_HZ)?;
            let signal = make_sine(4_096, 440.0, SAMPLE_RATE_HZ, 0.85);
            let (out, report) =
                run_overlap_add_mono(&signal, &cfg, |l, r| Ok((l.to_vec(), r.to_vec())))?;
            assert_eq!(out.len(), signal.len());
            assert!(report.chunks_processed > 1);
            let err = max_abs_diff(&signal, &out);
            assert!(
                err < 1e-4,
                "overlap={overlap} exceeded COLA tolerance: max_err={err}"
            );
        }
        Ok(())
    }

    #[test]
    fn hann_window_properties_and_edge_lengths() {
        assert!(hann_window(0).is_empty());
        assert_eq!(hann_window(1), vec![1.0]);
        let w = hann_window(1024);
        assert_eq!(w.len(), 1024);
        assert!(w[0].abs() < 1e-6);
        assert!((w[512] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn overlap_add_handles_zero_one_short_exact_and_remainder_lengths() -> TestResult {
        let cfg = OverlapAddConfig::new(256, 64, SAMPLE_RATE_HZ)?;
        let lengths = [0usize, 1, 2, 63, 64, 127, 255, 256, 257, 448, 449, 1_000];
        for len in lengths {
            let signal = make_sine(len, 330.0, SAMPLE_RATE_HZ, 0.7);
            let (out, report) =
                run_overlap_add_mono(&signal, &cfg, |l, r| Ok((l.to_vec(), r.to_vec())))?;
            assert_eq!(out.len(), len);
            assert_eq!(report.input_samples, len);
            assert_eq!(report.chunks_processed, cfg.window_count(len)?);
            let err = max_abs_diff(&signal, &out);
            assert!(err < 1e-4, "len={len} failed reconstruction: err={err}");
        }
        Ok(())
    }

    #[test]
    fn overlap_add_stereo_preserves_independent_channels() -> TestResult {
        let cfg = OverlapAddConfig::new(512, 128, SAMPLE_RATE_HZ)?;
        let left = make_sine(1_900, 220.0, SAMPLE_RATE_HZ, 0.6);
        let right = make_sine(1_900, 660.0, SAMPLE_RATE_HZ, 0.4);
        let ((out_l, out_r), report) =
            run_overlap_add_stereo(&left, &right, &cfg, |l, r| Ok((l.to_vec(), r.to_vec())))?;
        assert!(report.chunks_processed >= 3);
        assert!(max_abs_diff(&left, &out_l) < 1e-4);
        assert!(max_abs_diff(&right, &out_r) < 1e-4);
        Ok(())
    }

    #[test]
    fn overlap_add_sanitizes_nan_inf_and_clamps_clipping() -> TestResult {
        let cfg = OverlapAddConfig::new(128, 32, SAMPLE_RATE_HZ)?;
        let mut signal = vec![0.6f32; 256];
        signal[5] = f32::NAN;
        signal[120] = f32::INFINITY;
        signal[200] = f32::NEG_INFINITY;

        let mut runner = ScaleAndNanRunner {
            chunk_samples: 128,
            gain: 3.0,
            inject_bad_at: Some(10),
        };
        let (out, report) =
            run_overlap_add_mono(&signal, &cfg, |l, r| runner.separate_chunk_stereo(l, r))?;

        assert_eq!(out.len(), signal.len());
        assert!(report.sanitized_input_samples > 0);
        assert!(report.sanitized_output_samples > 0);
        assert!(report.clipped_output_samples > 0);
        for &s in &out {
            assert!(s.is_finite(), "non-finite sample leaked into output");
            assert!((-1.0..=1.0).contains(&s), "clipped guard violated: {s}");
        }
        Ok(())
    }

    #[test]
    fn overlap_add_rejects_mismatched_runner_output_size() -> TestResult {
        let cfg = OverlapAddConfig::new(128, 32, SAMPLE_RATE_HZ)?;
        let signal = vec![0.1f32; 200];
        let mut runner = WrongSizeRunner { chunk_samples: 128 };
        let res = run_overlap_add_mono(&signal, &cfg, |l, r| runner.separate_chunk_stereo(l, r));
        assert!(res.is_err());
        Ok(())
    }

    #[test]
    fn sha256_matches_nist_standard_vectors() {
        assert_eq!(
            sha256_bytes_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn onnx_separator_fails_closed_for_missing_empty_pending_and_wrong_hash() -> TestResult {
        let dir = temp_dir("fail_closed")?;
        let missing = dir.join("missing.onnx");
        let empty = dir.join("empty.onnx");
        fs::write(&empty, b"")?;
        let valid = dir.join("valid.onnx");
        let payload = b"demucs-v4-mit-test-bytes";
        fs::write(&valid, payload)?;
        let real_hash = sha256_bytes_hex(payload);
        let wrong_hash = "1".repeat(64);

        assert!(OnnxVocalSeparator::new(missing, real_hash.clone()).is_err());
        assert!(OnnxVocalSeparator::new(empty, real_hash.clone()).is_err());
        assert!(OnnxVocalSeparator::new(valid.clone(), String::new()).is_err());
        assert!(OnnxVocalSeparator::new(valid.clone(), PENDING_SHA256.to_string()).is_err());
        assert!(OnnxVocalSeparator::new(valid.clone(), "not-a-hash".to_string()).is_err());
        assert!(matches!(
            OnnxVocalSeparator::new(valid.clone(), wrong_hash),
            Err(WhixpiError::ModelHashMismatch { .. })
        ));

        // Valid model without attached runner must still fail closed on inference.
        let mut sep = OnnxVocalSeparator::new(valid, real_hash)?;
        assert!(!sep.has_runner());
        let chunk = AudioChunk {
            start_sample: 0,
            sample_rate: SAMPLE_RATE_HZ,
            samples: vec![0.1, 0.2, 0.3],
        };
        assert!(sep.separate_vocals(&chunk).is_err());

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn onnx_separator_rejects_symlink_model_path() -> TestResult {
        let (dir, model_path, digest) = write_dummy_model("symlink_unix", b"payload")?;
        let link_path = dir.join("link.onnx");
        std::os::unix::fs::symlink(&model_path, &link_path)?;
        let res = OnnxVocalSeparator::new(link_path, digest);
        assert!(matches!(res, Err(WhixpiError::SecurityViolation(_))));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn onnx_separator_rejects_symlink_or_directory_model_path() -> TestResult {
        let (dir, model_path, digest) = write_dummy_model("symlink_win", b"payload")?;
        // Always reject directories even when Developer Mode / symlink privilege is unavailable.
        assert!(OnnxVocalSeparator::new(dir.clone(), digest.clone()).is_err());

        let link_path = dir.join("link.onnx");
        if std::os::windows::fs::symlink_file(&model_path, &link_path).is_ok() {
            let res = OnnxVocalSeparator::new(link_path, digest);
            assert!(matches!(res, Err(WhixpiError::SecurityViolation(_))));
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn onnx_separator_with_runner_processes_audio_and_tracks_stats() -> TestResult {
        let (dir, model_path, digest) = write_dummy_model("runner_ok", b"onnx-weights")?;
        let cfg = OnnxVocalSeparatorConfig {
            model_path: model_path.clone(),
            expected_sha256: digest.clone(),
            overlap_add: OverlapAddConfig::new(256, 64, SAMPLE_RATE_HZ)?,
        };
        // Mismatched runner chunk size must be rejected.
        assert!(
            OnnxVocalSeparator::with_runner(
                cfg.clone(),
                Box::new(IdentityRunner {
                    chunk_samples: 128,
                    calls: 0,
                }),
            )
            .is_err()
        );

        let mut sep = OnnxVocalSeparator::with_runner(
            cfg,
            Box::new(IdentityRunner {
                chunk_samples: 256,
                calls: 0,
            }),
        )?;
        assert_eq!(sep.name(), "demucs-v4-mit");
        assert!(sep.has_runner());

        let input = AudioChunk {
            start_sample: 8_000,
            sample_rate: SAMPLE_RATE_HZ,
            samples: make_sine(700, 440.0, SAMPLE_RATE_HZ, 0.75),
        };
        let out = sep.separate_vocals(&input)?;
        assert_eq!(out.start_sample, 8_000);
        assert_eq!(out.sample_rate, SAMPLE_RATE_HZ);
        assert_eq!(out.samples.len(), input.samples.len());
        assert!(max_abs_diff(&input.samples, &out.samples) < 1e-4);
        let report = sep.last_report().ok_or("missing overlap-add report")?;
        assert!(report.chunks_processed >= 3);

        // Wrong sample rate fails closed.
        let bad_sr = AudioChunk {
            start_sample: 0,
            sample_rate: 44_100,
            samples: vec![0.1; 10],
        };
        assert!(sep.separate_vocals(&bad_sr).is_err());

        // Removing the model file after construction fails closed at runtime.
        fs::remove_file(&model_path)?;
        assert!(sep.separate_vocals(&input).is_err());

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn legacy_demucs_wrapper_fails_closed_on_non_empty_audio() -> TestResult {
        let (dir, model_path, _digest) = write_dummy_model("legacy_demucs", b"ok")?;
        let missing = dir.join("nope.onnx");
        assert!(DemucsVocalSeparator::new(missing).is_err());
        let mut sep = DemucsVocalSeparator::new(model_path.clone())?;
        assert_eq!(sep.name(), "demucs-v4-mit");
        assert_eq!(sep.model_path(), model_path.as_path());
        let empty = AudioChunk {
            start_sample: 0,
            sample_rate: SAMPLE_RATE_HZ,
            samples: Vec::new(),
        };
        assert!(sep.separate_vocals(&empty)?.samples.is_empty());
        let input = AudioChunk {
            start_sample: 0,
            sample_rate: SAMPLE_RATE_HZ,
            samples: vec![0.2, -0.2],
        };
        assert!(matches!(
            sep.separate_vocals(&input),
            Err(WhixpiError::ModelNotFound(_))
        ));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
