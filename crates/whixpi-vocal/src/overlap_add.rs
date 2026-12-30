use std::f64::consts::PI;

use whixpi_core::{Result, SAMPLE_RATE_HZ, WhixpiError};

/// Default canonical sample rate used by the WHIXPI audio pipeline (16 kHz).
pub const DEFAULT_SAMPLE_RATE_HZ: u32 = SAMPLE_RATE_HZ;

/// Default chunk length for Demucs v4 vocal separation at 16 kHz (`7.8 s`),
/// sized to stay inside a 4 GB VRAM budget when paired with FP32/FP16 ONNX execution.
pub const DEFAULT_CHUNK_SAMPLES_16K: usize = 124_800;

/// Default 25% overlap length at 16 kHz (`1.95 s`).
pub const DEFAULT_OVERLAP_SAMPLES_16K: usize = 31_200;

/// Minimum accumulated window weight before dividing in weighted overlap-add (WOLA).
const MIN_WEIGHT_EPSILON: f32 = 1e-6;

/// Configuration for fixed-window Hann overlap-add (WOLA) audio processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlapAddConfig {
    /// Fixed number of samples passed to the underlying separator per window.
    pub chunk_samples: usize,
    /// Number of overlapping samples shared between adjacent windows.
    pub overlap_samples: usize,
    /// Audio sample rate in Hz.
    pub sample_rate: u32,
}

impl Default for OverlapAddConfig {
    fn default() -> Self {
        Self::demucs_v4_16k()
    }
}

impl OverlapAddConfig {
    /// Standard 4 GB VRAM-safe configuration for 16 kHz WHIXPI pipeline audio:
    /// `7.8 s` windows (`124_800` samples) with `25%` overlap (`31_200` samples).
    #[must_use]
    pub const fn demucs_v4_16k() -> Self {
        Self {
            chunk_samples: DEFAULT_CHUNK_SAMPLES_16K,
            overlap_samples: DEFAULT_OVERLAP_SAMPLES_16K,
            sample_rate: DEFAULT_SAMPLE_RATE_HZ,
        }
    }

    /// Creates a custom overlap-add configuration and validates invariants.
    pub fn new(chunk_samples: usize, overlap_samples: usize, sample_rate: u32) -> Result<Self> {
        let cfg = Self {
            chunk_samples,
            overlap_samples,
            sample_rate,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Validates window geometry and sample rate invariants.
    pub fn validate(&self) -> Result<()> {
        if self.sample_rate == 0 {
            return Err(WhixpiError::InvalidInput(
                "overlap-add sample_rate must be greater than zero".to_string(),
            ));
        }
        if self.chunk_samples == 0 {
            return Err(WhixpiError::InvalidInput(
                "overlap-add chunk_samples must be greater than zero".to_string(),
            ));
        }
        if self.overlap_samples >= self.chunk_samples {
            return Err(WhixpiError::InvalidInput(
                "overlap-add overlap_samples must be smaller than chunk_samples".to_string(),
            ));
        }
        if self.overlap_samples > self.chunk_samples / 2 {
            return Err(WhixpiError::InvalidInput(
                "overlap-add overlap_samples must be at most half of chunk_samples".to_string(),
            ));
        }
        Ok(())
    }

    /// Step size between consecutive window starts (`chunk_samples - overlap_samples`).
    #[must_use]
    pub const fn hop_samples(&self) -> usize {
        self.chunk_samples.saturating_sub(self.overlap_samples)
    }

    /// Window duration in seconds (returns `0.0` if `sample_rate == 0`).
    #[must_use]
    pub fn chunk_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        (self.chunk_samples as f64) / f64::from(self.sample_rate)
    }

    /// Computes the exact number of windows required to cover `total_samples`.
    pub fn window_count(&self, total_samples: usize) -> Result<usize> {
        self.validate()?;
        if total_samples == 0 {
            return Ok(0);
        }
        if total_samples <= self.chunk_samples {
            return Ok(1);
        }
        let hop = self.hop_samples();
        let remaining = total_samples.saturating_sub(self.chunk_samples);
        Ok(1usize.saturating_add(remaining.div_ceil(hop)))
    }
}

/// Geometry descriptor for a single analysis/synthesis frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowFrame {
    /// Start sample index in the full input signal.
    pub start: usize,
    /// Number of valid input samples copied from `[start, start + valid_len)`.
    /// When `valid_len < chunk_samples`, the frame tail is zero-padded before inference.
    pub valid_len: usize,
    /// Whether this frame overlaps the preceding frame on its left edge.
    pub has_left_overlap: bool,
    /// Whether this frame overlaps the following frame on its right edge.
    pub has_right_overlap: bool,
}

/// Diagnostics collected during an overlap-add pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OverlapAddReport {
    /// Number of windows executed by the chunk callback/runner.
    pub chunks_processed: usize,
    /// Number of input samples per channel.
    pub input_samples: usize,
    /// Count of non-finite (`NaN`/`Inf`) samples replaced with `0.0` before processing.
    pub sanitized_input_samples: usize,
    /// Count of non-finite (`NaN`/`Inf`) samples replaced with `0.0` after inference.
    pub sanitized_output_samples: usize,
    /// Count of finite output samples clamped to `[-1.0, 1.0]`.
    pub clipped_output_samples: usize,
}

/// Generates a periodic Hann window of length `len`.
///
/// Satisfies the constant overlap-add (COLA) condition at 50% overlap and produces
/// strictly symmetric raised-cosine shaping for arbitrary overlap ratios when paired
/// with weight normalization.
#[must_use]
pub fn hann_window(len: usize) -> Vec<f32> {
    if len == 0 {
        return Vec::new();
    }
    if len == 1 {
        return vec![1.0];
    }
    let denom = len as f64;
    (0..len)
        .map(|n| {
            let phase = (2.0 * PI * (n as f64)) / denom;
            (0.5 * (1.0 - phase.cos())) as f32
        })
        .collect()
}

/// Builds a COLA-exact Hann crossfade synthesis window for a frame.
///
/// Using midpoint-sampled half-Hann ramps (`0.5 * (1 ± cos(pi * (i + 0.5) / overlap))`)
/// guarantees:
/// 1. `fade_in[i] + fade_out[i] == 1.0` exactly across every overlap zone,
/// 2. strictly positive weights at signal boundaries (`i == 0` and `i == total_len - 1`),
/// 3. unity gain reconstruction for any `overlap_samples <= chunk_samples / 2`
///    (including 0%, 25%, and 50%).
#[must_use]
pub fn build_hann_crossfade_window(
    chunk_len: usize,
    overlap: usize,
    has_left_overlap: bool,
    has_right_overlap: bool,
) -> Vec<f32> {
    let mut win = vec![1.0f32; chunk_len];
    if overlap == 0 || chunk_len == 0 {
        return win;
    }
    let eff_overlap = overlap.min(chunk_len / 2);
    if eff_overlap == 0 {
        return win;
    }
    let denom = eff_overlap as f64;

    if has_left_overlap {
        for (i, w) in win.iter_mut().take(eff_overlap).enumerate() {
            let phase = (PI * ((i as f64) + 0.5)) / denom;
            *w = (0.5 * (1.0 - phase.cos())) as f32;
        }
    }

    if has_right_overlap {
        let right_start = chunk_len.saturating_sub(eff_overlap);
        for (i, w) in win
            .iter_mut()
            .skip(right_start)
            .take(eff_overlap)
            .enumerate()
        {
            let phase = (PI * ((i as f64) + 0.5)) / denom;
            *w = (0.5 * (1.0 + phase.cos())) as f32;
        }
    }

    win
}

/// Computes the deterministic list of fixed-size frames covering `total_samples`.
pub fn compute_windows(
    total_samples: usize,
    config: &OverlapAddConfig,
) -> Result<Vec<WindowFrame>> {
    config.validate()?;
    if total_samples == 0 {
        return Ok(Vec::new());
    }
    if total_samples <= config.chunk_samples {
        return Ok(vec![WindowFrame {
            start: 0,
            valid_len: total_samples,
            has_left_overlap: false,
            has_right_overlap: false,
        }]);
    }

    let hop = config.hop_samples();
    let mut frames = Vec::with_capacity(config.window_count(total_samples)?);
    let mut start = 0usize;

    loop {
        let remaining = total_samples.saturating_sub(start);
        let is_last = remaining <= config.chunk_samples;
        let valid_len = remaining.min(config.chunk_samples);
        frames.push(WindowFrame {
            start,
            valid_len,
            has_left_overlap: start > 0,
            has_right_overlap: !is_last,
        });
        if is_last {
            break;
        }
        start = start.saturating_add(hop);
    }

    Ok(frames)
}

/// Replaces non-finite (`NaN`/`Inf`) samples with `0.0`, returning how many were sanitized.
pub fn sanitize_non_finite(samples: &mut [f32]) -> usize {
    let mut sanitized = 0usize;
    for s in samples {
        if !s.is_finite() {
            *s = 0.0;
            sanitized = sanitized.saturating_add(1);
        }
    }
    sanitized
}

/// Sanitizes non-finite samples to `0.0` and clamps finite samples into `[-1.0, 1.0]`.
///
/// Returns `(sanitized_count, clipped_count)`.
pub fn sanitize_and_clamp(samples: &mut [f32]) -> (usize, usize) {
    let mut sanitized = 0usize;
    let mut clipped = 0usize;
    for s in samples {
        if !s.is_finite() {
            *s = 0.0;
            sanitized = sanitized.saturating_add(1);
        } else if *s > 1.0 {
            *s = 1.0;
            clipped = clipped.saturating_add(1);
        } else if *s < -1.0 {
            *s = -1.0;
            clipped = clipped.saturating_add(1);
        }
    }
    (sanitized, clipped)
}

/// Paired `(left, right)` PCM sample vectors for stereo audio processing.
pub type StereoChannels = (Vec<f32>, Vec<f32>);

/// Runs a fixed-chunk stereo separator over arbitrary-length stereo buffers using
/// Hann crossfade weighted overlap-add (WOLA) with non-finite sanitization and clipping guard.
pub fn run_overlap_add_stereo<F>(
    left: &[f32],
    right: &[f32],
    config: &OverlapAddConfig,
    mut process_chunk: F,
) -> Result<(StereoChannels, OverlapAddReport)>
where
    F: FnMut(&[f32], &[f32]) -> Result<StereoChannels>,
{
    config.validate()?;
    if left.len() != right.len() {
        return Err(WhixpiError::InvalidInput(format!(
            "stereo channel length mismatch: left={}, right={}",
            left.len(),
            right.len()
        )));
    }

    let total_len = left.len();
    if total_len == 0 {
        return Ok(((Vec::new(), Vec::new()), OverlapAddReport::default()));
    }

    let frames = compute_windows(total_len, config)?;
    let chunk_len = config.chunk_samples;
    let mut out_left = vec![0.0f32; total_len];
    let mut out_right = vec![0.0f32; total_len];
    let mut weights = vec![0.0f32; total_len];
    let mut in_left = vec![0.0f32; chunk_len];
    let mut in_right = vec![0.0f32; chunk_len];

    let mut report = OverlapAddReport {
        input_samples: total_len,
        ..OverlapAddReport::default()
    };

    for frame in frames {
        in_left.fill(0.0);
        in_right.fill(0.0);

        let src_end = frame.start.saturating_add(frame.valid_len);
        if let (Some(src_l), Some(dst_l)) = (
            left.get(frame.start..src_end),
            in_left.get_mut(..frame.valid_len),
        ) {
            dst_l.copy_from_slice(src_l);
            report.sanitized_input_samples = report
                .sanitized_input_samples
                .saturating_add(sanitize_non_finite(dst_l));
        }
        if let (Some(src_r), Some(dst_r)) = (
            right.get(frame.start..src_end),
            in_right.get_mut(..frame.valid_len),
        ) {
            dst_r.copy_from_slice(src_r);
            report.sanitized_input_samples = report
                .sanitized_input_samples
                .saturating_add(sanitize_non_finite(dst_r));
        }

        let (mut proc_l, mut proc_r) = process_chunk(&in_left, &in_right)?;
        if proc_l.len() != chunk_len || proc_r.len() != chunk_len {
            return Err(WhixpiError::AudioDecode(format!(
                "vocal separator returned invalid chunk lengths: expected {chunk_len}, got left={}, right={}",
                proc_l.len(),
                proc_r.len()
            )));
        }

        let (san_l, clip_l) = sanitize_and_clamp(&mut proc_l);
        let (san_r, clip_r) = sanitize_and_clamp(&mut proc_r);
        report.sanitized_output_samples = report
            .sanitized_output_samples
            .saturating_add(san_l)
            .saturating_add(san_r);
        report.clipped_output_samples = report
            .clipped_output_samples
            .saturating_add(clip_l)
            .saturating_add(clip_r);

        let win = build_hann_crossfade_window(
            chunk_len,
            config.overlap_samples,
            frame.has_left_overlap,
            frame.has_right_overlap,
        );

        let dst_end = frame.start.saturating_add(frame.valid_len);
        if let (Some(acc_l), Some(acc_r), Some(acc_w), Some(src_l), Some(src_r), Some(w_slice)) = (
            out_left.get_mut(frame.start..dst_end),
            out_right.get_mut(frame.start..dst_end),
            weights.get_mut(frame.start..dst_end),
            proc_l.get(..frame.valid_len),
            proc_r.get(..frame.valid_len),
            win.get(..frame.valid_len),
        ) {
            for i in 0..frame.valid_len {
                let w = w_slice[i];
                acc_l[i] += src_l[i] * w;
                acc_r[i] += src_r[i] * w;
                acc_w[i] += w;
            }
        }

        report.chunks_processed = report.chunks_processed.saturating_add(1);
    }

    for i in 0..total_len {
        let w = weights[i];
        if w > MIN_WEIGHT_EPSILON {
            out_left[i] /= w;
            out_right[i] /= w;
        } else {
            out_left[i] = 0.0;
            out_right[i] = 0.0;
        }
    }

    // Final safety pass against rounding drift beyond [-1.0, 1.0].
    let (post_san_l, post_clip_l) = sanitize_and_clamp(&mut out_left);
    let (post_san_r, post_clip_r) = sanitize_and_clamp(&mut out_right);
    report.sanitized_output_samples = report
        .sanitized_output_samples
        .saturating_add(post_san_l)
        .saturating_add(post_san_r);
    report.clipped_output_samples = report
        .clipped_output_samples
        .saturating_add(post_clip_l)
        .saturating_add(post_clip_r);

    Ok(((out_left, out_right), report))
}

/// Runs overlap-add over a mono buffer by duplicating to dual-mono for stereo Demucs runners
/// and downmixing back to mono via `(L + R) * 0.5`.
pub fn run_overlap_add_mono<F>(
    mono: &[f32],
    config: &OverlapAddConfig,
    process_chunk: F,
) -> Result<(Vec<f32>, OverlapAddReport)>
where
    F: FnMut(&[f32], &[f32]) -> Result<(Vec<f32>, Vec<f32>)>,
{
    let ((left, right), report) = run_overlap_add_stereo(mono, mono, config, process_chunk)?;
    let mut out = Vec::with_capacity(left.len());
    for (&l, &r) in left.iter().zip(right.iter()) {
        let mixed = 0.5 * (l + r);
        out.push(if mixed.is_finite() {
            mixed.clamp(-1.0, 1.0)
        } else {
            0.0
        });
    }
    Ok((out, report))
}
