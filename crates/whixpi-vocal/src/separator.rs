use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use whixpi_core::{AudioChunk, Result, VocalSeparator, WhixpiError};

use crate::overlap_add::{
    OverlapAddConfig, OverlapAddReport, StereoChannels, run_overlap_add_mono,
    run_overlap_add_stereo,
};

/// Sentinel 64-character zero digest indicating an unpinned model catalog entry.
pub const PENDING_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const MODEL_ID: &str = "demucs-v4-mit";

/// Low-level fixed-chunk stereo vocal separation runner (real ONNX Runtime session or test fake).
pub trait VocalChunkRunner: Send {
    /// Human-readable runner name for diagnostics.
    fn name(&self) -> &'static str;

    /// Fixed chunk length (samples per channel) expected by this runner.
    fn chunk_samples(&self) -> usize;

    /// Separates vocals from a stereo chunk `[left, right]`.
    /// Both returned vectors must have length equal to `left.len()` / `right.len()`.
    fn separate_chunk_stereo(
        &mut self,
        left: &[f32],
        right: &[f32],
    ) -> Result<(Vec<f32>, Vec<f32>)>;
}

/// Configuration for the fail-closed [`OnnxVocalSeparator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnnxVocalSeparatorConfig {
    /// Path to the local single-file ONNX model (must be a regular, non-symlink, non-empty file).
    pub model_path: PathBuf,
    /// Pinned 64-char lowercase/uppercase hexadecimal SHA-256 digest (must not be empty or all zeros).
    pub expected_sha256: String,
    /// Fixed-window Hann overlap-add settings.
    pub overlap_add: OverlapAddConfig,
}

impl OnnxVocalSeparatorConfig {
    /// Builds a configuration using default 16 kHz / 4 GB VRAM-safe Demucs overlap-add parameters.
    #[must_use]
    pub fn new(model_path: PathBuf, expected_sha256: String) -> Self {
        Self {
            model_path,
            expected_sha256,
            overlap_add: OverlapAddConfig::demucs_v4_16k(),
        }
    }
}

/// Fail-closed ONNX vocal separator using Hann crossfade overlap-add (`OverlapAddConfig`).
///
/// Refuses construction when:
/// - `model_path` is empty, missing, a symlink, a directory, or zero bytes,
/// - `expected_sha256` is empty, malformed, equal to [`PENDING_SHA256`], or mismatches the file digest,
/// - `overlap_add` geometry is invalid,
/// - an attached [`VocalChunkRunner`] has a mismatched `chunk_samples`.
///
/// Refuses inference at runtime when no [`VocalChunkRunner`] is attached or when the model file
/// disappears or turns into a symlink after construction (never falls back to silent passthrough).
pub struct OnnxVocalSeparator {
    config: OnnxVocalSeparatorConfig,
    runner: Option<Box<dyn VocalChunkRunner>>,
    last_report: Option<OverlapAddReport>,
}

impl OnnxVocalSeparator {
    /// Validates the model file and pinned SHA-256 digest using default overlap-add settings.
    ///
    /// No chunk runner is attached yet, so `separate_vocals` remains fail-closed until
    /// a real ONNX Runtime runner is attached via [`Self::with_runner`].
    pub fn new(model_path: PathBuf, expected_sha256: String) -> Result<Self> {
        Self::with_config(OnnxVocalSeparatorConfig::new(model_path, expected_sha256))
    }

    /// Validates config, model file, and SHA-256 digest with custom overlap-add settings.
    pub fn with_config(config: OnnxVocalSeparatorConfig) -> Result<Self> {
        config.overlap_add.validate()?;
        validate_model_file(&config.model_path, &config.expected_sha256)?;
        Ok(Self {
            config,
            runner: None,
            last_report: None,
        })
    }

    /// Validates config, model file, SHA-256 digest, and runner chunk size before attaching `runner`.
    pub fn with_runner(
        config: OnnxVocalSeparatorConfig,
        runner: Box<dyn VocalChunkRunner>,
    ) -> Result<Self> {
        config.overlap_add.validate()?;
        validate_model_file(&config.model_path, &config.expected_sha256)?;
        if runner.chunk_samples() != config.overlap_add.chunk_samples {
            return Err(WhixpiError::InvalidInput(format!(
                "vocal runner '{}' chunk_samples ({}) does not match overlap-add chunk_samples ({})",
                runner.name(),
                runner.chunk_samples(),
                config.overlap_add.chunk_samples
            )));
        }
        Ok(Self {
            config,
            runner: Some(runner),
            last_report: None,
        })
    }

    /// Returns the validated configuration.
    #[must_use]
    pub fn config(&self) -> &OnnxVocalSeparatorConfig {
        &self.config
    }

    /// Returns the configured model path.
    #[must_use]
    pub fn model_path(&self) -> &Path {
        &self.config.model_path
    }

    /// Returns diagnostics from the most recent separation call, if any.
    #[must_use]
    pub fn last_report(&self) -> Option<OverlapAddReport> {
        self.last_report
    }

    /// Returns `true` when a chunk runner backend is attached.
    #[must_use]
    pub fn has_runner(&self) -> bool {
        self.runner.is_some()
    }

    /// Separates vocals from stereo buffers using Hann overlap-add.
    pub fn separate_stereo(
        &mut self,
        left: &[f32],
        right: &[f32],
        sample_rate: u32,
    ) -> Result<(StereoChannels, OverlapAddReport)> {
        if sample_rate != self.config.overlap_add.sample_rate {
            return Err(WhixpiError::InvalidInput(format!(
                "vocal separator expects {} Hz audio, got {} Hz",
                self.config.overlap_add.sample_rate, sample_rate
            )));
        }
        ensure_regular_non_empty_non_symlink(&self.config.model_path)?;
        let runner = self.runner.as_mut().ok_or_else(|| {
            WhixpiError::ModelNotFound(
                "Demucs v4 MIT ONNX runtime runner is not initialized (fail-closed)".to_string(),
            )
        })?;
        let (stereo, report) =
            run_overlap_add_stereo(left, right, &self.config.overlap_add, |l, r| {
                runner.separate_chunk_stereo(l, r)
            })?;
        self.last_report = Some(report);
        Ok((stereo, report))
    }
}

impl VocalSeparator for OnnxVocalSeparator {
    fn name(&self) -> &'static str {
        MODEL_ID
    }

    fn separate_vocals(&mut self, chunk: &AudioChunk) -> Result<AudioChunk> {
        if chunk.sample_rate != self.config.overlap_add.sample_rate {
            return Err(WhixpiError::InvalidInput(format!(
                "vocal separator expects {} Hz audio, got {} Hz",
                self.config.overlap_add.sample_rate, chunk.sample_rate
            )));
        }
        ensure_regular_non_empty_non_symlink(&self.config.model_path)?;
        let runner = self.runner.as_mut().ok_or_else(|| {
            WhixpiError::ModelNotFound(
                "Demucs v4 MIT ONNX runtime runner is not initialized (fail-closed)".to_string(),
            )
        })?;
        if chunk.samples.is_empty() {
            self.last_report = Some(OverlapAddReport::default());
            return Ok(chunk.clone());
        }
        let (samples, report) =
            run_overlap_add_mono(&chunk.samples, &self.config.overlap_add, |l, r| {
                runner.separate_chunk_stereo(l, r)
            })?;
        self.last_report = Some(report);
        Ok(AudioChunk {
            start_sample: chunk.start_sample,
            sample_rate: chunk.sample_rate,
            samples,
        })
    }
}

/// Validates that `model_path` is a regular, non-symlink, non-empty file whose
/// streaming SHA-256 digest matches the pinned, non-placeholder `expected_sha256`.
pub fn validate_model_file(model_path: &Path, expected_sha256: &str) -> Result<()> {
    validate_expected_sha256(expected_sha256)?;
    ensure_regular_non_empty_non_symlink(model_path)?;
    let actual = sha256_file_hex(model_path)?;
    if !constant_time_eq_ascii_ci(&actual, expected_sha256) {
        return Err(WhixpiError::ModelHashMismatch {
            model_id: MODEL_ID.to_string(),
            expected: expected_sha256.to_ascii_lowercase(),
            actual,
        });
    }
    Ok(())
}

/// Rejects empty, malformed, or placeholder all-zero SHA-256 pins.
pub fn validate_expected_sha256(expected_sha256: &str) -> Result<()> {
    if expected_sha256.is_empty() {
        return Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT expected SHA-256 pin is empty (fail-closed)".to_string(),
        ));
    }
    if expected_sha256.len() != 64 || !expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WhixpiError::InvalidInput(
            "Demucs v4 MIT expected SHA-256 must be exactly 64 hexadecimal characters".to_string(),
        ));
    }
    if expected_sha256.eq_ignore_ascii_case(PENDING_SHA256) {
        return Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT model SHA-256 is still PENDING_SHA256 (fail-closed)".to_string(),
        ));
    }
    Ok(())
}

fn ensure_regular_non_empty_non_symlink(model_path: &Path) -> Result<()> {
    if model_path.as_os_str().is_empty() {
        return Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT ONNX model path is empty".to_string(),
        ));
    }
    let meta = fs::symlink_metadata(model_path).map_err(|_| {
        WhixpiError::ModelNotFound("Demucs v4 MIT ONNX model file is not installed".to_string())
    })?;
    if meta.file_type().is_symlink() {
        return Err(WhixpiError::SecurityViolation(
            "Demucs v4 MIT ONNX model path must not be a symlink".to_string(),
        ));
    }
    if !meta.is_file() {
        return Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT ONNX model path is not a regular file".to_string(),
        ));
    }
    if meta.len() == 0 {
        return Err(WhixpiError::ModelNotFound(
            "Demucs v4 MIT ONNX model file is empty (0 bytes)".to_string(),
        ));
    }
    Ok(())
}

fn constant_time_eq_ascii_ci(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

/// Pure-Rust FIPS 180-4 SHA-256 streaming file digest (zero extra deps, zero `unsafe`).
pub fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    Ok(hasher.finalize_hex())
}

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    block_len: usize,
    total_len: u64,
}

impl Sha256 {
    const fn new() -> Self {
        Self {
            state: SHA256_INIT,
            block: [0u8; 64],
            block_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        let mut offset = 0usize;
        while offset < data.len() {
            let space = 64usize.saturating_sub(self.block_len);
            let take = space.min(data.len().saturating_sub(offset));
            if let (Some(dst), Some(src)) = (
                self.block
                    .get_mut(self.block_len..self.block_len.saturating_add(take)),
                data.get(offset..offset.saturating_add(take)),
            ) {
                dst.copy_from_slice(src);
            }
            self.block_len = self.block_len.saturating_add(take);
            offset = offset.saturating_add(take);
            if self.block_len == 64 {
                let block = self.block;
                self.compress(&block);
                self.block_len = 0;
            }
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.block[self.block_len] = 0x80;
        self.block_len = self.block_len.saturating_add(1);

        if self.block_len > 56 {
            if let Some(tail) = self.block.get_mut(self.block_len..64) {
                tail.fill(0);
            }
            let block = self.block;
            self.compress(&block);
            self.block_len = 0;
        }

        if let Some(tail) = self.block.get_mut(self.block_len..56) {
            tail.fill(0);
        }
        self.block[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.block;
        self.compress(&block);

        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for word in self.state {
            for byte in word.to_be_bytes() {
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 0x0f)]));
            }
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().enumerate().take(16) {
            let b = i * 4;
            *word = u32::from_be_bytes([block[b], block[b + 1], block[b + 2], block[b + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
pub(crate) fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize_hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    struct NoopRunner {
        chunk_samples: usize,
    }

    impl VocalChunkRunner for NoopRunner {
        fn name(&self) -> &'static str {
            "noop-runner"
        }

        fn chunk_samples(&self) -> usize {
            self.chunk_samples
        }

        fn separate_chunk_stereo(
            &mut self,
            left: &[f32],
            right: &[f32],
        ) -> Result<(Vec<f32>, Vec<f32>)> {
            Ok((left.to_vec(), right.to_vec()))
        }
    }

    #[test]
    fn separate_vocals_fails_closed_on_empty_chunk_without_runner() -> TestResult {
        let dir = std::env::temp_dir().join(format!(
            "whixpi_vocal_empty_runner_test_{}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)?;
        let model_path = dir.join("htdemucs.onnx");
        let payload = b"demucs-empty-chunk-check";
        fs::write(&model_path, payload)?;
        let digest = sha256_bytes_hex(payload);
        let cfg = OnnxVocalSeparatorConfig {
            model_path,
            expected_sha256: digest,
            overlap_add: OverlapAddConfig::new(256, 64, 16_000)?,
        };

        let mut sep_no_runner = OnnxVocalSeparator::with_config(cfg.clone())?;
        let empty = AudioChunk {
            start_sample: 0,
            sample_rate: 16_000,
            samples: Vec::new(),
        };
        assert!(matches!(
            sep_no_runner.separate_vocals(&empty),
            Err(WhixpiError::ModelNotFound(_))
        ));

        let mut sep_with_runner =
            OnnxVocalSeparator::with_runner(cfg, Box::new(NoopRunner { chunk_samples: 256 }))?;
        let out = sep_with_runner.separate_vocals(&empty)?;
        assert!(out.samples.is_empty());
        assert_eq!(
            sep_with_runner.last_report(),
            Some(OverlapAddReport::default())
        );

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
