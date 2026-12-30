//! OOM-safe bounded mono PCM16 WAV preview extraction for arbitrarily large media files.
//!
//! Full 4K YouTube/film recordings can exceed 2–4 GiB, which makes loading raw container bytes
//! into desktop IPC impractical. Mono 16-bit PCM WAV at 16 kHz consumes only 32,000 bytes/sec
//! (~18.31 MiB for 10 full minutes), and at 8 kHz consumes 16,000 bytes/sec (~18.31 MiB for
//! 20 minutes).
//!
//! Security and memory invariants:
//! - Purely syntactic path validation runs BEFORE any OS filesystem probe (blocks empty paths,
//!   NUL bytes, `..` traversal, UNC paths, Win32 device paths, and reserved device names).
//! - Rejects symlink / Windows reparse-point target files before opening.
//! - Uses shell-free `ffmpeg` input-seeking (`-ss` before `-i`) piped directly from `stdout`
//!   with `-protocol_whitelist file,pipe`, `LC_NUMERIC=C`, `ChildJobObject`, timeout, and a hard
//!   [`MAX_PREVIEW_WAV_BYTES`] (22 MiB) memory ceiling.
//! - Falls back to [`decode_to_16k_mono`] + bounded slicing + `rubato` resampling when `ffmpeg`
//!   is unavailable.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use whixpi_core::{ContentMode, Result, SAMPLE_RATE_HZ, WhixpiError};
use whixpi_platform::ChildJobObject;

use crate::decode::decode_to_16k_mono;
use crate::ffmpeg::{
    detect_ffmpeg_source, detect_ffprobe_path, probe_with_ffprobe_timeout, safe_backend_label,
};
use crate::resample::MAX_SOURCE_SAMPLE_RATE_HZ;

/// Standard RIFF/WAVE canonical PCM header size in bytes.
pub const WAV_HEADER_BYTES: usize = 44;

/// Hard upper bound on emitted preview WAV size (22 MiB) to prevent OOM in CLI/WebView IPC.
pub const MAX_PREVIEW_WAV_BYTES: usize = 22 * 1024 * 1024;

/// Default preview window length (10 minutes).
pub const DEFAULT_PREVIEW_MAX_DURATION_SECS: f64 = 600.0;

/// Default preview sample rate (16 kHz mono PCM16 ≈ 18.31 MiB for 10 minutes).
pub const DEFAULT_PREVIEW_SAMPLE_RATE: u32 = SAMPLE_RATE_HZ;

/// Minimum allowed target sample rate for preview WAV extraction.
pub const MIN_PREVIEW_SAMPLE_RATE: u32 = 8_000;

/// Maximum allowed target sample rate for preview WAV extraction.
pub const MAX_PREVIEW_SAMPLE_RATE: u32 = 48_000;

/// Upper bound on requested preview window duration (further capped by [`MAX_PREVIEW_WAV_BYTES`]).
pub const MAX_PREVIEW_DURATION_SECS: f64 = 3_600.0;

/// Wall-clock timeout for probing container duration via `ffprobe`.
const PREVIEW_FFPROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Wall-clock timeout for streaming a bounded preview slice via `ffmpeg`.
const PREVIEW_FFMPEG_TIMEOUT: Duration = Duration::from_secs(120);

/// Extra extraction margin passed to `ffmpeg -t` so continuation past the window is detected.
const TRUNCATION_PROBE_MARGIN_SECS: f64 = 0.5;

/// Tolerance when comparing extracted duration against container-reported total duration.
const DURATION_TRUNCATION_EPSILON_SECS: f64 = 0.25;

const MAX_STDERR_BYTES: usize = 64 * 1024;
const PIPE_READ_CHUNK_BYTES: usize = 64 * 1024;
const SUBPROCESS_POLL_INTERVAL: Duration = Duration::from_millis(15);
const RESAMPLE_CHUNK_SIZE: usize = 1024;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Options controlling bounded mono PCM16 WAV preview extraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewWavOptions {
    /// Maximum extracted duration in seconds (default: `600.0`, further bounded by 22 MiB cap).
    pub max_duration_secs: f64,
    /// Target mono output sample rate in Hz (default: `16_000`, allowed: `8_000..=48_000`).
    pub target_sample_rate: u32,
    /// Start offset in seconds from the beginning of the media file (default: `0.0`).
    pub start_secs: f64,
}

impl Default for PreviewWavOptions {
    fn default() -> Self {
        Self {
            max_duration_secs: DEFAULT_PREVIEW_MAX_DURATION_SECS,
            target_sample_rate: DEFAULT_PREVIEW_SAMPLE_RATE,
            start_secs: 0.0,
        }
    }
}

/// Output payload returned by [`extract_preview_wav`].
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewWavOutput {
    /// Complete RIFF/WAVE mono 16-bit PCM bytes (always `<= MAX_PREVIEW_WAV_BYTES`).
    pub wav_bytes: Vec<u8>,
    /// Sample rate of `wav_bytes` in Hz.
    pub sample_rate: u32,
    /// Actual duration represented by `wav_bytes` in seconds.
    pub duration_secs: f64,
    /// `true` when source audio continues past the extracted slice or hit the byte/duration cap.
    pub truncated: bool,
    /// Best-known total duration of the source media file in seconds (`0.0` if unavailable).
    pub total_source_duration_secs: f64,
}

#[derive(Debug, Clone, Copy)]
struct NormalizedPreviewOptions {
    start_secs: f64,
    target_sample_rate: u32,
    max_samples: usize,
    max_duration_effective_secs: f64,
}

/// Encodes mono `f32` samples into a canonical 44-byte RIFF/WAVE 16-bit signed PCM buffer.
///
/// - Zero `unsafe` code.
/// - Non-finite samples (`NaN`, `+inf`, `-inf`) are replaced with `0.0`.
/// - Samples outside `[-1.0, 1.0]` are clamped before PCM16 quantization.
/// - Rejects `sample_rate == 0`, unsupported rates, and buffers exceeding [`MAX_PREVIEW_WAV_BYTES`].
pub fn encode_mono_i16_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>> {
    let data_bytes_usize = samples.len().checked_mul(2).ok_or_else(|| {
        WhixpiError::InvalidInput("preview WAV sample count overflow".to_string())
    })?;
    let total_bytes = WAV_HEADER_BYTES
        .checked_add(data_bytes_usize)
        .ok_or_else(|| WhixpiError::InvalidInput("preview WAV byte size overflow".to_string()))?;
    if total_bytes > MAX_PREVIEW_WAV_BYTES {
        return Err(WhixpiError::InvalidInput(format!(
            "preview WAV size ({total_bytes} bytes) exceeds maximum limit ({MAX_PREVIEW_WAV_BYTES} bytes)"
        )));
    }
    let data_bytes_u32 = u32::try_from(data_bytes_usize)
        .map_err(|_| WhixpiError::InvalidInput("preview WAV data chunk exceeds u32".to_string()))?;
    let header = build_mono_pcm16_wav_header(data_bytes_u32, sample_rate)?;

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&header);
    for &raw in samples {
        let clamped = if raw.is_finite() {
            raw.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let quantized = (clamped * 32_767.0_f32).round() as i16;
        out.extend_from_slice(&quantized.to_le_bytes());
    }
    Ok(out)
}

/// Extracts a bounded mono PCM16 WAV slice from any supported audio or video file.
///
/// For large MP4/MKV files (2–4 GiB+), when `ffmpeg` is available, this seeks directly to
/// `opts.start_secs` and streams only the requested slice up to [`MAX_PREVIEW_WAV_BYTES`] (22 MiB)
/// without loading the source file into RAM. When `ffmpeg` is unavailable, falls back to
/// [`decode_to_16k_mono`] followed by slicing, optional resampling, and [`encode_mono_i16_wav`].
pub fn extract_preview_wav(path: &Path, opts: &PreviewWavOptions) -> Result<PreviewWavOutput> {
    extract_preview_wav_inner(path, opts, true)
}

fn extract_preview_wav_inner(
    path: &Path,
    opts: &PreviewWavOptions,
    allow_ffmpeg: bool,
) -> Result<PreviewWavOutput> {
    let norm = validate_preview_options(opts)?;
    let canonical = validate_preview_path(path)?;

    if allow_ffmpeg {
        let (source_tag, maybe_ffmpeg) = detect_ffmpeg_source();
        if let Some(ffmpeg_exe) = maybe_ffmpeg {
            let backend_label = safe_backend_label(source_tag);
            let total_source_duration_secs = detect_ffprobe_path(Some(&ffmpeg_exe))
                .and_then(|ffprobe| {
                    probe_with_ffprobe_timeout(
                        &canonical,
                        &ffprobe,
                        backend_label,
                        PREVIEW_FFPROBE_TIMEOUT,
                    )
                    .ok()
                })
                .and_then(|probe| probe.duration_seconds)
                .filter(|d| d.is_finite() && *d >= 0.0)
                .unwrap_or(0.0);

            match extract_with_ffmpeg_stream(
                &canonical,
                &ffmpeg_exe,
                norm,
                total_source_duration_secs,
            ) {
                Ok(output) => return Ok(output),
                // Fall back to native Symphonia only when FFmpeg itself cannot be launched.
                Err(WhixpiError::ExternalProcess { ref reason, .. })
                    if reason.contains("failed to launch") => {}
                Err(err) => return Err(err),
            }
        }
    }

    extract_with_decode_fallback(&canonical, norm)
}

fn build_mono_pcm16_wav_header(
    data_bytes: u32,
    sample_rate: u32,
) -> Result<[u8; WAV_HEADER_BYTES]> {
    if sample_rate == 0 || sample_rate > MAX_SOURCE_SAMPLE_RATE_HZ {
        return Err(WhixpiError::InvalidInput(format!(
            "invalid preview WAV sample rate: {sample_rate} Hz"
        )));
    }
    let byte_rate = sample_rate
        .checked_mul(2)
        .ok_or_else(|| WhixpiError::InvalidInput("preview WAV byte rate overflow".to_string()))?;
    let riff_size = 36_u32
        .checked_add(data_bytes)
        .ok_or_else(|| WhixpiError::InvalidInput("preview WAV RIFF size overflow".to_string()))?;

    let mut header = [0_u8; WAV_HEADER_BYTES];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16_u32.to_le_bytes()); // PCM fmt chunk length
    header[20..22].copy_from_slice(&1_u16.to_le_bytes()); // AudioFormat = PCM (1)
    header[22..24].copy_from_slice(&1_u16.to_le_bytes()); // NumChannels = mono (1)
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&2_u16.to_le_bytes()); // BlockAlign = 2 bytes/frame
    header[34..36].copy_from_slice(&16_u16.to_le_bytes()); // BitsPerSample = 16
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    Ok(header)
}

fn wrap_s16le_as_wav(pcm_bytes: &[u8], sample_rate: u32) -> Result<Vec<u8>> {
    if !pcm_bytes.len().is_multiple_of(2) {
        return Err(WhixpiError::AudioDecode(
            "preview PCM16 buffer has odd byte length".to_string(),
        ));
    }
    let total_bytes = WAV_HEADER_BYTES
        .checked_add(pcm_bytes.len())
        .ok_or_else(|| WhixpiError::InvalidInput("preview WAV byte size overflow".to_string()))?;
    if total_bytes > MAX_PREVIEW_WAV_BYTES {
        return Err(WhixpiError::InvalidInput(format!(
            "preview WAV size ({total_bytes} bytes) exceeds maximum limit ({MAX_PREVIEW_WAV_BYTES} bytes)"
        )));
    }
    let data_bytes = u32::try_from(pcm_bytes.len())
        .map_err(|_| WhixpiError::InvalidInput("preview WAV data chunk exceeds u32".to_string()))?;
    let header = build_mono_pcm16_wav_header(data_bytes, sample_rate)?;

    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&header);
    out.extend_from_slice(pcm_bytes);
    Ok(out)
}

fn validate_preview_options(opts: &PreviewWavOptions) -> Result<NormalizedPreviewOptions> {
    if !opts.max_duration_secs.is_finite() || opts.max_duration_secs <= 0.0 {
        return Err(WhixpiError::InvalidInput(
            "preview max_duration_secs must be a finite positive number".to_string(),
        ));
    }
    if !opts.start_secs.is_finite() || opts.start_secs < 0.0 {
        return Err(WhixpiError::InvalidInput(
            "preview start_secs must be a finite non-negative number".to_string(),
        ));
    }
    if !(MIN_PREVIEW_SAMPLE_RATE..=MAX_PREVIEW_SAMPLE_RATE).contains(&opts.target_sample_rate) {
        return Err(WhixpiError::InvalidInput(format!(
            "preview target_sample_rate ({} Hz) must be between {MIN_PREVIEW_SAMPLE_RATE} and {MAX_PREVIEW_SAMPLE_RATE} Hz",
            opts.target_sample_rate
        )));
    }

    let capped_dur = opts.max_duration_secs.min(MAX_PREVIEW_DURATION_SECS);
    let max_data_bytes = MAX_PREVIEW_WAV_BYTES.saturating_sub(WAV_HEADER_BYTES);
    let max_samples_by_budget = max_data_bytes / 2;

    let raw_requested = (capped_dur * f64::from(opts.target_sample_rate))
        .round()
        .max(1.0);
    let requested_samples = if raw_requested >= max_samples_by_budget as f64 {
        max_samples_by_budget
    } else {
        raw_requested as usize
    };
    let max_samples = requested_samples.min(max_samples_by_budget);
    let max_duration_effective_secs = (max_samples as f64) / f64::from(opts.target_sample_rate);

    Ok(NormalizedPreviewOptions {
        start_secs: opts.start_secs,
        target_sample_rate: opts.target_sample_rate,
        max_samples,
        max_duration_effective_secs,
    })
}

fn is_extended_drive_path(slashed: &str) -> bool {
    let bytes = slashed.as_bytes();
    bytes.len() >= 7
        && bytes[..4] == *br"\\?\"
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
        && bytes[6] == b'\\'
}

fn is_windows_reserved_device_name(segment: &str) -> bool {
    let before_ads = segment.split(':').next().unwrap_or(segment);
    let stem = before_ads
        .split('.')
        .next()
        .unwrap_or(before_ads)
        .trim_end_matches(' ');
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Purely syntactic pre-flight validator run before any OS filesystem call.
fn reject_unsafe_preview_path_syntax(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Err(WhixpiError::InvalidInput(
            "preview media path must not be empty".to_string(),
        ));
    }
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(WhixpiError::InvalidInput(
            "preview media path must not be empty".to_string(),
        ));
    }
    if raw.contains('\0') {
        return Err(WhixpiError::SecurityViolation(
            "NUL byte in preview media path is not allowed".to_string(),
        ));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(WhixpiError::SecurityViolation(
            "parent directory traversal ('..') in preview media path is not allowed".to_string(),
        ));
    }

    let slashed = raw.replace('/', "\\");
    if slashed.starts_with(r"\\") {
        if slashed.starts_with(r"\\.\") || slashed == r"\\." {
            return Err(WhixpiError::SecurityViolation(
                "Win32 device path is not allowed for preview".to_string(),
            ));
        }
        if slashed.starts_with(r"\\?\") {
            let is_unc = slashed.eq_ignore_ascii_case(r"\\?\UNC")
                || (slashed.len() >= 8
                    && slashed.is_char_boundary(8)
                    && slashed[..8].eq_ignore_ascii_case(r"\\?\UNC\"));
            if is_unc {
                return Err(WhixpiError::SecurityViolation(
                    "UNC path is not allowed for preview".to_string(),
                ));
            }
            if !is_extended_drive_path(&slashed) {
                return Err(WhixpiError::SecurityViolation(
                    "Win32 device namespace path is not allowed for preview".to_string(),
                ));
            }
        } else {
            return Err(WhixpiError::SecurityViolation(
                "UNC path is not allowed for preview".to_string(),
            ));
        }
    }

    for seg in slashed.split('\\') {
        if seg == ".." {
            return Err(WhixpiError::SecurityViolation(
                "parent directory traversal ('..') in preview media path is not allowed"
                    .to_string(),
            ));
        }
        if is_windows_reserved_device_name(seg) {
            return Err(WhixpiError::SecurityViolation(
                "Windows reserved device name is not allowed for preview".to_string(),
            ));
        }
    }

    Ok(())
}

fn check_metadata_not_symlink(meta: &std::fs::Metadata) -> Result<()> {
    if meta.file_type().is_symlink() {
        return Err(WhixpiError::SecurityViolation(
            "symlink media input is not allowed for preview".to_string(),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(WhixpiError::SecurityViolation(
                "reparse point media input is not allowed for preview".to_string(),
            ));
        }
    }
    if !meta.is_file() {
        return Err(WhixpiError::InvalidInput(
            "preview media input is not a regular file".to_string(),
        ));
    }
    Ok(())
}

fn validate_preview_path(path: &Path) -> Result<PathBuf> {
    reject_unsafe_preview_path_syntax(path)?;

    let meta = std::fs::symlink_metadata(path).map_err(|_| {
        WhixpiError::InvalidInput("preview media input file does not exist".to_string())
    })?;
    check_metadata_not_symlink(&meta)?;

    let canonical = dunce::canonicalize(path).map_err(|err| {
        WhixpiError::AudioDecode(format!(
            "failed to canonicalize preview path: {}",
            err.kind()
        ))
    })?;
    reject_unsafe_preview_path_syntax(&canonical)?;
    Ok(canonical)
}

fn build_ffmpeg_preview_args(
    canonical_input: &Path,
    norm: NormalizedPreviewOptions,
) -> Vec<OsString> {
    let probe_duration_secs = norm.max_duration_effective_secs + TRUNCATION_PROBE_MARGIN_SECS;
    let mut args: Vec<OsString> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-protocol_whitelist".into(),
        "file,pipe".into(),
    ];

    if norm.start_secs > 0.0 {
        args.push("-ss".into());
        args.push(format!("{:.6}", norm.start_secs).into());
    }

    args.extend([
        "-i".into(),
        canonical_input.as_os_str().to_os_string(),
        "-t".into(),
        format!("{probe_duration_secs:.6}").into(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        norm.target_sample_rate.to_string().into(),
        "-f".into(),
        "s16le".into(),
        "pipe:1".into(),
    ]);

    args
}

fn read_pcm_pipe_with_cap<R: Read>(
    mut reader: R,
    max_pcm_bytes: usize,
    hit_limit: Arc<AtomicBool>,
) -> std::io::Result<Vec<u8>> {
    // Allow reading up to 2 extra bytes (1 extra PCM16 sample) strictly to detect continuation.
    let sentinel_cap = max_pcm_bytes.saturating_add(2);
    let mut buf = Vec::new();
    let mut chunk = [0_u8; PIPE_READ_CHUNK_BYTES];
    loop {
        let remaining = sentinel_cap.saturating_sub(buf.len());
        if remaining == 0 {
            hit_limit.store(true, Ordering::Release);
            break;
        }
        let to_read = remaining.min(chunk.len());
        match reader.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > max_pcm_bytes {
                    hit_limit.store(true, Ordering::Release);
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(buf)
}

fn drain_stderr_bounded<R: Read>(mut reader: R, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if remaining > 0 {
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(buf)
}

fn finalize_s16le_preview_bytes(
    mut raw_pcm: Vec<u8>,
    max_samples: usize,
    sample_rate: u32,
    start_secs: f64,
    total_source_duration_secs: f64,
    hit_limit: bool,
) -> Result<PreviewWavOutput> {
    let max_pcm_bytes = max_samples
        .checked_mul(2)
        .ok_or_else(|| WhixpiError::InvalidInput("preview PCM byte cap overflow".to_string()))?;
    let exceeded_cap = hit_limit || raw_pcm.len() > max_pcm_bytes;
    if raw_pcm.len() > max_pcm_bytes {
        raw_pcm.truncate(max_pcm_bytes);
    }
    // Keep only complete 16-bit LE samples if stream ended on an odd byte.
    let aligned_len = raw_pcm.len() & !1;
    raw_pcm.truncate(aligned_len);

    let sample_count = raw_pcm.len() / 2;
    let duration_secs = (sample_count as f64) / f64::from(sample_rate);
    let truncated_by_source_len = total_source_duration_secs > 0.0
        && start_secs + duration_secs + DURATION_TRUNCATION_EPSILON_SECS
            < total_source_duration_secs;
    let truncated = exceeded_cap || truncated_by_source_len;

    let wav_bytes = wrap_s16le_as_wav(&raw_pcm, sample_rate)?;
    let total_dur = if total_source_duration_secs > 0.0 {
        total_source_duration_secs
    } else {
        start_secs + duration_secs
    };

    Ok(PreviewWavOutput {
        wav_bytes,
        sample_rate,
        duration_secs,
        truncated,
        total_source_duration_secs: total_dur,
    })
}

fn scrub_error_paths(stderr: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr);
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no stderr output");

    let mut out = String::new();
    let mut i = 0usize;
    while i < first_line.len() {
        let rest = &first_line[i..];
        if (rest.starts_with('\'') || rest.starts_with('"'))
            && let Some(quote) = rest.chars().next()
        {
            let inner_all = &rest[quote.len_utf8()..];
            let (inner, closed, consumed) = match inner_all.find(quote) {
                Some(pos) => (
                    &inner_all[..pos],
                    true,
                    quote.len_utf8() + pos + quote.len_utf8(),
                ),
                None => (inner_all, false, rest.len()),
            };
            if looks_like_path_fragment(inner) {
                out.push(quote);
                out.push_str("<path>");
                if closed {
                    out.push(quote);
                }
            } else {
                out.push_str(&rest[..consumed]);
            }
            i += consumed;
            continue;
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        if ch.is_whitespace() {
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        let tok_end = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(rest.len(), |(pos, _)| pos);
        let tok = &rest[..tok_end];
        if looks_like_path_fragment(tok) {
            out.push_str("<path>");
        } else {
            out.push_str(tok);
        }
        i += tok_end;
    }

    out.chars().take(200).collect()
}

fn looks_like_path_fragment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains('\\')
        || text.contains(":/")
        || lower.starts_with("/users/")
        || lower.starts_with("/home/")
        || lower.starts_with("/tmp/")
        || lower.starts_with("/var/")
        || lower.starts_with("/opt/")
}

fn extract_with_ffmpeg_stream(
    canonical: &Path,
    ffmpeg_exe: &Path,
    norm: NormalizedPreviewOptions,
    total_source_duration_secs: f64,
) -> Result<PreviewWavOutput> {
    let max_pcm_bytes = norm
        .max_samples
        .checked_mul(2)
        .ok_or_else(|| WhixpiError::InvalidInput("preview PCM byte cap overflow".to_string()))?;
    let args = build_ffmpeg_preview_args(canonical, norm);
    let mut cmd = Command::new(ffmpeg_exe);
    cmd.args(args)
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);

    let job = ChildJobObject::new()?;
    let mut child = cmd.spawn().map_err(|err| WhixpiError::ExternalProcess {
        program: "ffmpeg".to_string(),
        reason: format!("failed to launch ffmpeg: {}", err.kind()),
    })?;

    if let Err(err) = job.assign_process(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: format!("failed to attach ffmpeg to job object: {err}"),
        });
    }

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg stdout pipe unavailable".to_string(),
        })?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg stderr pipe unavailable".to_string(),
        })?;

    let hit_limit = Arc::new(AtomicBool::new(false));
    let hit_limit_reader = Arc::clone(&hit_limit);
    let stdout_handle =
        thread::spawn(move || read_pcm_pipe_with_cap(stdout_pipe, max_pcm_bytes, hit_limit_reader));
    let stderr_handle = thread::spawn(move || drain_stderr_bounded(stderr_pipe, MAX_STDERR_BYTES));

    let started = Instant::now();
    let mut exit_status: Option<ExitStatus> = None;
    let mut timed_out = false;
    let mut stopped_at_cap = false;

    loop {
        if hit_limit.load(Ordering::Acquire) {
            stopped_at_cap = true;
            let _ = child.kill();
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_status = Some(status);
                break;
            }
            Ok(None) => {
                if started.elapsed() >= PREVIEW_FFMPEG_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    break;
                }
                thread::sleep(SUBPROCESS_POLL_INTERVAL);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(job);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(WhixpiError::ExternalProcess {
                    program: "ffmpeg".to_string(),
                    reason: format!("failed waiting for ffmpeg: {}", err.kind()),
                });
            }
        }
    }

    if exit_status.is_none() {
        let _ = child.wait();
    }
    drop(job);

    let stdout_res = stdout_handle
        .join()
        .map_err(|_| WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg stdout reader thread aborted".to_string(),
        })?;
    let stderr_res = stderr_handle
        .join()
        .map_err(|_| WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg stderr reader thread aborted".to_string(),
        })?;

    if timed_out {
        return Err(WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: format!(
                "ffmpeg preview timed out after {:.2}s",
                PREVIEW_FFMPEG_TIMEOUT.as_secs_f64()
            ),
        });
    }

    let raw_pcm = stdout_res.map_err(|err| WhixpiError::ExternalProcess {
        program: "ffmpeg".to_string(),
        reason: format!("failed reading ffmpeg preview stdout: {}", err.kind()),
    })?;
    let stderr = stderr_res.map_err(|err| WhixpiError::ExternalProcess {
        program: "ffmpeg".to_string(),
        reason: format!("failed reading ffmpeg preview stderr: {}", err.kind()),
    })?;

    let reached_cap = stopped_at_cap || hit_limit.load(Ordering::Acquire);
    if !reached_cap {
        let status = exit_status.ok_or_else(|| WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg exited without status".to_string(),
        })?;
        if !status.success() {
            return Err(WhixpiError::ExternalProcess {
                program: "ffmpeg".to_string(),
                reason: format!(
                    "ffmpeg preview exited with status {:?}: {}",
                    status.code(),
                    scrub_error_paths(&stderr)
                ),
            });
        }
    }

    finalize_s16le_preview_bytes(
        raw_pcm,
        norm.max_samples,
        norm.target_sample_rate,
        norm.start_secs,
        total_source_duration_secs,
        reached_cap,
    )
}

fn resample_preview_slice(
    samples: Vec<f32>,
    source_rate: u32,
    target_rate: u32,
) -> Result<Vec<f32>> {
    if samples.is_empty() || source_rate == target_rate {
        return Ok(samples);
    }
    let input_len = samples.len();
    let mut resampler = Fft::<f32>::new(
        source_rate as usize,
        target_rate as usize,
        RESAMPLE_CHUNK_SIZE,
        1,
        FixedSync::Both,
    )
    .map_err(|err| {
        WhixpiError::AudioDecode(format!(
            "failed to initialize preview resampler ({source_rate} Hz -> {target_rate} Hz): {err}"
        ))
    })?;
    let input_adapter = InterleavedSlice::new(&samples, 1, input_len).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to wrap preview input buffer: {err}"))
    })?;
    let needed_out = resampler.process_all_needed_output_len(input_len);
    let max_out = MAX_PREVIEW_WAV_BYTES.saturating_sub(WAV_HEADER_BYTES) / 2;
    let alloc_out = needed_out.min(max_out.saturating_add(RESAMPLE_CHUNK_SIZE * 2));
    if alloc_out < needed_out {
        return Err(WhixpiError::InvalidInput(format!(
            "resampled preview slice ({needed_out} samples) exceeds memory cap"
        )));
    }
    let mut out = vec![0.0_f32; needed_out];
    let mut output_adapter = InterleavedSlice::new_mut(&mut out, 1, needed_out).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to wrap preview output buffer: {err}"))
    })?;
    let (_read, written) = resampler
        .process_all_into_buffer(&input_adapter, &mut output_adapter, input_len, None)
        .map_err(|err| WhixpiError::AudioDecode(format!("preview resampling failed: {err}")))?;
    out.truncate(written);
    Ok(out)
}

fn extract_with_decode_fallback(
    canonical: &Path,
    norm: NormalizedPreviewOptions,
) -> Result<PreviewWavOutput> {
    let (chunk, probe) = decode_to_16k_mono(canonical, ContentMode::Video)?;
    let total_16k_samples = chunk.samples.len();
    let chunk_duration_secs = (total_16k_samples as f64) / f64::from(SAMPLE_RATE_HZ);
    let total_source_duration_secs = probe
        .duration_seconds
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(chunk_duration_secs);

    let start_idx_raw = (norm.start_secs * f64::from(SAMPLE_RATE_HZ)).round();
    let start_idx = if start_idx_raw >= total_16k_samples as f64 {
        total_16k_samples
    } else {
        start_idx_raw.max(0.0) as usize
    };
    let remaining = &chunk.samples[start_idx..];

    let max_16k_for_target = if norm.target_sample_rate == SAMPLE_RATE_HZ {
        norm.max_samples
    } else {
        let scaled = (u128::from(norm.max_samples as u64) * u128::from(SAMPLE_RATE_HZ))
            .div_ceil(u128::from(norm.target_sample_rate));
        usize::try_from(scaled).unwrap_or(usize::MAX).max(1)
    };

    let take_16k = remaining.len().min(max_16k_for_target);
    let slice_truncated = remaining.len() > take_16k;
    let slice_16k = remaining[..take_16k].to_vec();

    let mut target_samples =
        resample_preview_slice(slice_16k, SAMPLE_RATE_HZ, norm.target_sample_rate)?;
    let resampled_truncated = target_samples.len() > norm.max_samples;
    if resampled_truncated {
        target_samples.truncate(norm.max_samples);
    }

    let duration_secs = (target_samples.len() as f64) / f64::from(norm.target_sample_rate);
    let wav_bytes = encode_mono_i16_wav(&target_samples, norm.target_sample_rate)?;

    Ok(PreviewWavOutput {
        wav_bytes,
        sample_rate: norm.target_sample_rate,
        duration_secs,
        truncated: slice_truncated || resampled_truncated,
        total_source_duration_secs,
    })
}

#[cfg(windows)]
fn hide_console_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console_window(_cmd: &mut Command) {}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::{Builder, NamedTempFile, TempDir};

    use super::*;
    use crate::decode::probe_media;

    fn write_test_wav(
        sample_rate: u32,
        channels: u16,
        frames: usize,
        freq_hz: f32,
    ) -> std::result::Result<NamedTempFile, Box<dyn std::error::Error>> {
        let mut tmp = Builder::new().suffix(".wav").tempfile()?;
        let data_bytes = u32::try_from(frames * usize::from(channels) * 2)?;
        let header = build_stereo_or_mono_header(data_bytes, sample_rate, channels)?;
        tmp.write_all(&header)?;
        for f in 0..frames {
            let t = (f as f32) / (sample_rate as f32);
            let s = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * 0.45;
            let sample_i16 = (s * 32_767.0_f32).round() as i16;
            for _ in 0..channels {
                tmp.write_all(&sample_i16.to_le_bytes())?;
            }
        }
        tmp.flush()?;
        Ok(tmp)
    }

    fn build_stereo_or_mono_header(
        data_bytes: u32,
        sample_rate: u32,
        channels: u16,
    ) -> std::result::Result<[u8; WAV_HEADER_BYTES], Box<dyn std::error::Error>> {
        let block_align = channels * 2;
        let byte_rate = sample_rate * u32::from(block_align);
        let riff_size = 36 + data_bytes;
        let mut hdr = [0_u8; WAV_HEADER_BYTES];
        hdr[0..4].copy_from_slice(b"RIFF");
        hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
        hdr[8..12].copy_from_slice(b"WAVE");
        hdr[12..16].copy_from_slice(b"fmt ");
        hdr[16..20].copy_from_slice(&16_u32.to_le_bytes());
        hdr[20..22].copy_from_slice(&1_u16.to_le_bytes());
        hdr[22..24].copy_from_slice(&channels.to_le_bytes());
        hdr[24..28].copy_from_slice(&sample_rate.to_le_bytes());
        hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
        hdr[32..34].copy_from_slice(&block_align.to_le_bytes());
        hdr[34..36].copy_from_slice(&16_u16.to_le_bytes());
        hdr[36..40].copy_from_slice(b"data");
        hdr[40..44].copy_from_slice(&data_bytes.to_le_bytes());
        Ok(hdr)
    }

    fn read_le_u16(
        bytes: &[u8],
        off: usize,
    ) -> std::result::Result<u16, Box<dyn std::error::Error>> {
        let slice: [u8; 2] = bytes[off..off + 2].try_into()?;
        Ok(u16::from_le_bytes(slice))
    }

    fn read_le_u32(
        bytes: &[u8],
        off: usize,
    ) -> std::result::Result<u32, Box<dyn std::error::Error>> {
        let slice: [u8; 4] = bytes[off..off + 4].try_into()?;
        Ok(u32::from_le_bytes(slice))
    }

    fn read_le_i16(
        bytes: &[u8],
        off: usize,
    ) -> std::result::Result<i16, Box<dyn std::error::Error>> {
        let slice: [u8; 2] = bytes[off..off + 2].try_into()?;
        Ok(i16::from_le_bytes(slice))
    }

    #[test]
    fn wav_header_is_exact_44_bytes_pcm16_mono()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let samples = vec![0.0_f32, 0.5, -0.5, 0.25];
        let wav = encode_mono_i16_wav(&samples, 16_000)?;
        assert_eq!(wav.len(), WAV_HEADER_BYTES + 8);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(read_le_u32(&wav, 4)?, 36 + 8);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(read_le_u32(&wav, 16)?, 16);
        assert_eq!(read_le_u16(&wav, 20)?, 1);
        assert_eq!(read_le_u16(&wav, 22)?, 1);
        assert_eq!(read_le_u32(&wav, 24)?, 16_000);
        assert_eq!(read_le_u32(&wav, 28)?, 32_000);
        assert_eq!(read_le_u16(&wav, 32)?, 2);
        assert_eq!(read_le_u16(&wav, 34)?, 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(read_le_u32(&wav, 40)?, 8);
        Ok(())
    }

    #[test]
    fn encode_sanitizes_nan_inf_and_clamps_out_of_range()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let samples = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
            2.5,
            -2.5,
            1.0,
            -1.0,
            0.5,
        ];
        let wav = encode_mono_i16_wav(&samples, 11_025)?;
        let expected: [i16; 9] = [0, 0, 0, 0, 32_767, -32_767, 32_767, -32_767, 16_384];
        for (idx, exp) in expected.iter().enumerate() {
            let got = read_le_i16(&wav, WAV_HEADER_BYTES + idx * 2)?;
            assert_eq!(got, *exp, "sample mismatch at index {idx}");
        }
        Ok(())
    }

    #[test]
    fn encode_handles_zero_and_one_sample() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let empty = encode_mono_i16_wav(&[], 8_000)?;
        assert_eq!(empty.len(), WAV_HEADER_BYTES);
        assert_eq!(read_le_u32(&empty, 4)?, 36);
        assert_eq!(read_le_u32(&empty, 40)?, 0);

        let single = encode_mono_i16_wav(&[0.25], 16_000)?;
        assert_eq!(single.len(), WAV_HEADER_BYTES + 2);
        assert_eq!(read_le_u32(&single, 4)?, 38);
        assert_eq!(read_le_u32(&single, 40)?, 2);
        assert!((i32::from(read_le_i16(&single, WAV_HEADER_BYTES)?) - 8_192).abs() <= 1);
        Ok(())
    }

    #[test]
    fn encode_rejects_zero_sample_rate_and_oversized_buffer() {
        assert!(matches!(
            encode_mono_i16_wav(&[0.0], 0),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            encode_mono_i16_wav(&[0.0], MAX_SOURCE_SAMPLE_RATE_HZ + 1),
            Err(WhixpiError::InvalidInput(_))
        ));
        let too_many_samples = (MAX_PREVIEW_WAV_BYTES - WAV_HEADER_BYTES) / 2 + 1;
        let big = vec![0.0_f32; too_many_samples];
        assert!(matches!(
            encode_mono_i16_wav(&big, 16_000),
            Err(WhixpiError::InvalidInput(_))
        ));
    }

    #[test]
    fn options_validation_and_22mib_budget_cap()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let bad_cases = [
            PreviewWavOptions {
                max_duration_secs: 0.0,
                ..Default::default()
            },
            PreviewWavOptions {
                max_duration_secs: -5.0,
                ..Default::default()
            },
            PreviewWavOptions {
                max_duration_secs: f64::NAN,
                ..Default::default()
            },
            PreviewWavOptions {
                start_secs: -0.1,
                ..Default::default()
            },
            PreviewWavOptions {
                start_secs: f64::INFINITY,
                ..Default::default()
            },
            PreviewWavOptions {
                target_sample_rate: 0,
                ..Default::default()
            },
            PreviewWavOptions {
                target_sample_rate: 4_000,
                ..Default::default()
            },
            PreviewWavOptions {
                target_sample_rate: 96_000,
                ..Default::default()
            },
        ];
        for opts in bad_cases {
            assert!(
                matches!(
                    validate_preview_options(&opts),
                    Err(WhixpiError::InvalidInput(_))
                ),
                "expected InvalidInput for {opts:?}"
            );
        }

        // Default 10 min @ 16 kHz fits comfortably inside 22 MiB.
        let def = validate_preview_options(&PreviewWavOptions::default())?;
        assert!(WAV_HEADER_BYTES + def.max_samples * 2 <= MAX_PREVIEW_WAV_BYTES);
        assert_eq!(def.max_samples, 600 * 16_000);

        // Requesting 2 hours @ 16 kHz is hard-capped to <= 22 MiB (no OOM).
        let huge = validate_preview_options(&PreviewWavOptions {
            max_duration_secs: 7_200.0,
            target_sample_rate: 16_000,
            start_secs: 0.0,
        })?;
        assert!(WAV_HEADER_BYTES + huge.max_samples * 2 <= MAX_PREVIEW_WAV_BYTES);
        assert!(huge.max_duration_effective_secs < 721.0);

        // 20 min @ 8 kHz fits fully inside 22 MiB.
        let twenty_min_8k = validate_preview_options(&PreviewWavOptions {
            max_duration_secs: 1_200.0,
            target_sample_rate: 8_000,
            start_secs: 0.0,
        })?;
        assert_eq!(twenty_min_8k.max_samples, 1_200 * 8_000);
        assert!(WAV_HEADER_BYTES + twenty_min_8k.max_samples * 2 <= MAX_PREVIEW_WAV_BYTES);
        Ok(())
    }

    #[test]
    fn rejects_empty_unc_device_traversal_nul_and_reserved_paths() {
        let invalid_empty = ["", "   "];
        for raw in invalid_empty {
            assert!(
                matches!(
                    extract_preview_wav(Path::new(raw), &PreviewWavOptions::default()),
                    Err(WhixpiError::InvalidInput(_))
                ),
                "expected InvalidInput for empty path `{raw}`"
            );
        }

        let security_cases = [
            r"\\server\share\video.mp4",
            r"\\?\UNC\server\share\video.mp4",
            "//server/share/video.mp4",
            r"\\.\PhysicalDrive0",
            r"\\?\Pipe\evil",
            r"C:\media\..\secret.mp4",
            "media/../secret.mp4",
            "bad\0path.wav",
            "CON",
            "NUL.wav",
            r"C:\tmp\COM1:ads.wav",
            r"C:\tmp\LPT9.mp4",
        ];
        for raw in security_cases {
            assert!(
                matches!(
                    extract_preview_wav(Path::new(raw), &PreviewWavOptions::default()),
                    Err(WhixpiError::SecurityViolation(_))
                ),
                "expected SecurityViolation for `{raw}`"
            );
        }
    }

    #[test]
    fn allows_double_dot_in_filename_and_rejects_directory_or_missing()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let missing = dir.path().join("clip..v2.wav");
        assert!(matches!(
            extract_preview_wav(&missing, &PreviewWavOptions::default()),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            extract_preview_wav(dir.path(), &PreviewWavOptions::default()),
            Err(WhixpiError::InvalidInput(_))
        ));
        Ok(())
    }

    #[test]
    fn rejects_symlink_media_input_when_os_permits()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let target = dir.path().join("real.wav");
        let wav = write_test_wav(16_000, 1, 1_600, 440.0)?;
        std::fs::copy(wav.path(), &target)?;
        let link = dir.path().join("link.wav");

        #[cfg(windows)]
        let created = std::os::windows::fs::symlink_file(&target, &link);
        #[cfg(not(windows))]
        let created = std::os::unix::fs::symlink(&target, &link);

        match created {
            Ok(()) => {
                assert!(matches!(
                    extract_preview_wav(&link, &PreviewWavOptions::default()),
                    Err(WhixpiError::SecurityViolation(_))
                ));
            }
            #[cfg(windows)]
            Err(err) if err.raw_os_error() == Some(1314) => {
                // Unprivileged Windows host without Developer Mode cannot create file symlinks.
            }
            Err(err) => return Err(err.into()),
        }
        Ok(())
    }

    #[test]
    fn slice_and_truncate_flags_via_decode_fallback()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let wav = write_test_wav(16_000, 1, 48_000, 440.0)?; // exactly 3.0 seconds

        // 1. Mid-file slice [1.0, 2.0] -> truncated = true
        let mid = extract_preview_wav_inner(
            wav.path(),
            &PreviewWavOptions {
                start_secs: 1.0,
                max_duration_secs: 1.0,
                target_sample_rate: 16_000,
            },
            false,
        )?;
        assert!(mid.truncated);
        assert_eq!(mid.sample_rate, 16_000);
        assert!((mid.duration_secs - 1.0).abs() < 1e-3);
        assert!((mid.total_source_duration_secs - 3.0).abs() < 1e-2);
        assert_eq!(mid.wav_bytes.len(), WAV_HEADER_BYTES + 16_000 * 2);

        // 2. Exact fit [0.0, 3.0] -> truncated = false
        let exact = extract_preview_wav_inner(
            wav.path(),
            &PreviewWavOptions {
                start_secs: 0.0,
                max_duration_secs: 3.0,
                target_sample_rate: 16_000,
            },
            false,
        )?;
        assert!(!exact.truncated);
        assert!((exact.duration_secs - 3.0).abs() < 1e-3);

        // 3. Slice reaching EOF [2.0, 4.0] -> ~1.0s, truncated = false
        let tail = extract_preview_wav_inner(
            wav.path(),
            &PreviewWavOptions {
                start_secs: 2.0,
                max_duration_secs: 2.0,
                target_sample_rate: 16_000,
            },
            false,
        )?;
        assert!(!tail.truncated);
        assert!((tail.duration_secs - 1.0).abs() < 1e-3);

        // 4. Start past EOF -> valid 44-byte empty WAV, truncated = false
        let past_eof = extract_preview_wav_inner(
            wav.path(),
            &PreviewWavOptions {
                start_secs: 10.0,
                max_duration_secs: 2.0,
                target_sample_rate: 16_000,
            },
            false,
        )?;
        assert!(!past_eof.truncated);
        assert_eq!(past_eof.wav_bytes.len(), WAV_HEADER_BYTES);
        assert_eq!(past_eof.duration_secs, 0.0);
        Ok(())
    }

    #[test]
    fn round_trip_48k_stereo_via_decode_fallback_resamples_cleanly()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let wav = write_test_wav(48_000, 2, 48_000 * 2, 330.0)?; // 2.0 s stereo 48 kHz

        for target_rate in [8_000_u32, 11_025, 16_000] {
            let out = extract_preview_wav_inner(
                wav.path(),
                &PreviewWavOptions {
                    start_secs: 0.25,
                    max_duration_secs: 1.0,
                    target_sample_rate: target_rate,
                },
                false,
            )?;
            assert!(out.truncated);
            assert_eq!(out.sample_rate, target_rate);
            assert!((out.duration_secs - 1.0).abs() < 0.02);
            assert!(out.wav_bytes.len() <= MAX_PREVIEW_WAV_BYTES);

            // Round-trip emitted WAV back through whixpi-audio probe_media.
            let mut rt = Builder::new().suffix(".wav").tempfile()?;
            rt.write_all(&out.wav_bytes)?;
            rt.flush()?;
            let probe = probe_media(rt.path())?;
            assert_eq!(probe.sample_rate, target_rate);
            assert_eq!(probe.channels, 1);

            // Verify signal is non-silent.
            let pcm_len = (out.wav_bytes.len() - WAV_HEADER_BYTES) / 2;
            let mut sum_sq = 0.0_f64;
            for idx in 0..pcm_len {
                let v =
                    f64::from(read_le_i16(&out.wav_bytes, WAV_HEADER_BYTES + idx * 2)?) / 32_767.0;
                sum_sq += v * v;
            }
            let rms = (sum_sq / (pcm_len as f64)).sqrt();
            assert!(
                rms > 0.1,
                "expected audible RMS at {target_rate} Hz, got {rms}"
            );
        }
        Ok(())
    }

    #[test]
    fn round_trip_public_extract_preview_wav_on_temp_file()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let wav = write_test_wav(16_000, 1, 16_000 * 3, 440.0)?; // 3.0 s
        let out = extract_preview_wav(
            wav.path(),
            &PreviewWavOptions {
                start_secs: 0.5,
                max_duration_secs: 1.25,
                target_sample_rate: 16_000,
            },
        )?;
        assert!(out.truncated);
        assert_eq!(out.sample_rate, 16_000);
        assert!((out.duration_secs - 1.25).abs() < 0.03);
        assert!((out.total_source_duration_secs - 3.0).abs() < 0.05);
        assert!(out.wav_bytes.len() <= MAX_PREVIEW_WAV_BYTES);
        assert_eq!(&out.wav_bytes[0..4], b"RIFF");
        assert_eq!(&out.wav_bytes[8..12], b"WAVE");

        let mut rt = Builder::new().suffix(".wav").tempfile()?;
        rt.write_all(&out.wav_bytes)?;
        rt.flush()?;
        let (decoded, probe) = decode_to_16k_mono(rt.path(), ContentMode::Video)?;
        assert_eq!(probe.sample_rate, 16_000);
        assert_eq!(probe.channels, 1);
        assert!((decoded.duration_seconds() - 1.25).abs() < 0.05);
        Ok(())
    }

    #[test]
    fn build_ffmpeg_preview_args_enforces_security_and_input_seek()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let norm = validate_preview_options(&PreviewWavOptions {
            start_secs: 12.5,
            max_duration_secs: 30.0,
            target_sample_rate: 11_025,
        })?;
        let args = build_ffmpeg_preview_args(Path::new(r"E:\media\movie.mkv"), norm);
        let strs: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        let ss_pos = strs
            .iter()
            .position(|a| a == "-ss")
            .ok_or("missing -ss flag")?;
        let i_pos = strs
            .iter()
            .position(|a| a == "-i")
            .ok_or("missing -i flag")?;
        assert!(
            ss_pos < i_pos,
            "-ss must precede -i for fast seek on 4 GiB media"
        );
        assert_eq!(strs[ss_pos + 1], "12.500000");
        assert!(strs.contains(&"-nostdin".to_string()));
        assert!(strs.contains(&"-hide_banner".to_string()));
        assert!(strs.contains(&"file,pipe".to_string()));
        assert!(strs.contains(&"-vn".to_string()));
        assert!(strs.contains(&"11025".to_string()));
        assert!(strs.contains(&"s16le".to_string()));
        assert!(strs.contains(&"pipe:1".to_string()));
        Ok(())
    }

    #[test]
    fn finalize_s16le_handles_odd_byte_cap_and_path_scrubbing()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // 10 samples max = 20 bytes; supply 23 bytes (exceeded + odd trailing byte).
        let raw = vec![0x10_u8; 23];
        let out = finalize_s16le_preview_bytes(raw, 10, 16_000, 0.0, 0.0, false)?;
        assert!(out.truncated);
        assert_eq!(out.wav_bytes.len(), WAV_HEADER_BYTES + 20);

        // Odd trailing byte without exceeding cap is safely aligned down.
        let odd = vec![0x00_u8; 7];
        let aligned = finalize_s16le_preview_bytes(odd, 10, 16_000, 0.0, 5.0, false)?;
        assert!(aligned.truncated); // 0.0001875 s << 5.0 s source
        assert_eq!(aligned.wav_bytes.len(), WAV_HEADER_BYTES + 6);

        let cleaned = scrub_error_paths(br"Error opening C:\Users\Secret\clip.mp4: Invalid data");
        assert!(!cleaned.contains("Secret"));
        assert!(cleaned.contains("<path>"));
        assert!(cleaned.contains("Invalid data"));

        let spaced =
            scrub_error_paths(br#"Input "E:\My Folder\gizli kayit.mp4": Invalid data found"#);
        assert!(!spaced.contains("My Folder"));
        assert!(!spaced.contains("gizli"));
        assert!(!spaced.contains("kayit"));
        assert!(spaced.contains("\"<path>\""));
        assert!(spaced.contains("Invalid data found"));

        let truncated_quote = scrub_error_paths(br"Error 'C:\Users\Ali\unclosed secret");
        assert!(!truncated_quote.contains("Ali"));
        assert!(!truncated_quote.contains("secret"));
        assert!(truncated_quote.contains("'<path>"));
        Ok(())
    }

    #[test]
    fn rejects_empty_zero_byte_wav_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let empty = Builder::new().suffix(".wav").tempfile()?;
        assert!(extract_preview_wav(empty.path(), &PreviewWavOptions::default()).is_err());
        assert!(
            extract_preview_wav_inner(empty.path(), &PreviewWavOptions::default(), false).is_err()
        );
        Ok(())
    }
}
