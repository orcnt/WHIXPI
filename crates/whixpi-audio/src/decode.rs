//! Primary media probe and decoding pipeline (Symphonia 0.6.1 primary + safe FFmpeg fallback).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, Track, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Duration as SymphoniaDuration;
use whixpi_core::{AudioChunk, ContentMode, MediaProbe, Result, SAMPLE_RATE_HZ, WhixpiError};

use crate::downmix::downmix_to_mono;
use crate::ffmpeg::{
    DEFAULT_FFMPEG_TIMEOUT, FfmpegDecodeOptions, decode_with_ffmpeg_with_options,
    detect_ffmpeg_source, detect_ffprobe_path, is_fc_filter_fallback_candidate, probe_with_ffprobe,
    safe_backend_label, safe_file_name,
};
use crate::resample::{
    MAX_RESAMPLE_INPUT_SAMPLES, MAX_RESAMPLE_OUTPUT_SAMPLES, MAX_SOURCE_SAMPLE_RATE_HZ,
    resample_to_16k_mono,
};

// Matches `downmix.rs` 5.1 center-channel (`FC`) heuristic so streaming packet downmixing
// produces identical output without buffering the entire multi-channel interleaved stream.
const FC_RATIO_THRESHOLD: f64 = 0.35;
const FC_MIN_RMS: f64 = 1e-4;
const FC_WEIGHT: f32 = 0.75;
const LR_WEIGHT: f32 = 0.25;
const W_FL: f32 = 0.707_106_77;
const W_FR: f32 = 0.707_106_77;
const W_FC: f32 = 1.0;
const W_SL: f32 = 0.5;
const W_SR: f32 = 0.5;
const ITU_NORM: f32 = W_FL + W_FR + W_FC + W_SL + W_SR;

#[inline]
fn sanitize_sample(s: f32) -> f32 {
    if s.is_finite() { s } else { 0.0 }
}

/// Streams decoded multi-channel PCM packets directly into mono `f32` buffers while enforcing
/// format stability and sample-count safety ceilings on every packet.
struct StreamingMonoAccumulator {
    mode: ContentMode,
    prefer_fc_5_1: bool,
    stream_format: Option<(u32, usize)>,
    mono: Vec<f32>,
    // Populated only for 6-channel streams when `mode` enables smart 5.1 `FC` boost.
    mono_fc_alt: Vec<f32>,
    ch_sum_sq: [f64; 6],
    total_frames: usize,
    max_input_samples: usize,
    max_output_samples: usize,
}

impl StreamingMonoAccumulator {
    fn new(mode: ContentMode) -> Self {
        Self::with_limits(
            mode,
            MAX_RESAMPLE_INPUT_SAMPLES,
            MAX_RESAMPLE_OUTPUT_SAMPLES,
        )
    }

    fn with_limits(mode: ContentMode, max_input_samples: usize, max_output_samples: usize) -> Self {
        Self {
            mode,
            prefer_fc_5_1: mode.preset().prefer_center_channel_5_1,
            stream_format: None,
            mono: Vec::new(),
            mono_fc_alt: Vec::new(),
            ch_sum_sq: [0.0; 6],
            total_frames: 0,
            max_input_samples,
            max_output_samples,
        }
    }

    fn validate_packet_metadata(
        &mut self,
        sample_rate: u32,
        channels: usize,
        frames: usize,
    ) -> Result<()> {
        if frames == 0 {
            return Ok(());
        }
        if sample_rate == 0 || channels == 0 {
            return Err(WhixpiError::AudioDecode(
                "decoded audio packet reported invalid sample rate or channel count".to_string(),
            ));
        }
        if sample_rate > MAX_SOURCE_SAMPLE_RATE_HZ {
            return Err(WhixpiError::AudioDecode(format!(
                "unsupported source sample rate {sample_rate} Hz (max {MAX_SOURCE_SAMPLE_RATE_HZ} Hz)"
            )));
        }
        if let Some((expected_rate, expected_channels)) = self.stream_format {
            if sample_rate != expected_rate || channels != expected_channels {
                return Err(WhixpiError::AudioDecode(format!(
                    "mid-stream audio format change is not supported ({expected_rate} Hz/{expected_channels} ch -> {sample_rate} Hz/{channels} ch)"
                )));
            }
        } else {
            self.stream_format = Some((sample_rate, channels));
        }

        let pkt_interleaved = frames.checked_mul(channels).ok_or_else(|| {
            WhixpiError::AudioDecode("decoded audio packet size overflow".to_string())
        })?;
        if pkt_interleaved > self.max_input_samples {
            return Err(WhixpiError::AudioDecode(format!(
                "decoded audio packet ({pkt_interleaved} samples) exceeds safety limit ({} samples)",
                self.max_input_samples
            )));
        }

        let next_frames = self.total_frames.checked_add(frames).ok_or_else(|| {
            WhixpiError::AudioDecode("decoded audio frame count overflow".to_string())
        })?;
        if next_frames > self.max_input_samples {
            return Err(WhixpiError::AudioDecode(format!(
                "decoded audio length ({next_frames} samples) exceeds safety limit ({} samples)",
                self.max_input_samples
            )));
        }

        if sample_rate != SAMPLE_RATE_HZ {
            let estimated_out = (next_frames as u128)
                .saturating_mul(u128::from(SAMPLE_RATE_HZ))
                .div_ceil(u128::from(sample_rate));
            if estimated_out > self.max_output_samples as u128 {
                return Err(WhixpiError::AudioDecode(format!(
                    "estimated resampled output length ({estimated_out} samples) exceeds safety limit ({} samples)",
                    self.max_output_samples
                )));
            }
        }
        Ok(())
    }

    fn push_interleaved_packet(
        &mut self,
        packet_samples: &[f32],
        sample_rate: u32,
        channels: usize,
    ) -> Result<()> {
        if channels == 0 || packet_samples.is_empty() {
            return Ok(());
        }
        let frames = packet_samples.len() / channels;
        if frames == 0 {
            return Ok(());
        }
        self.validate_packet_metadata(sample_rate, channels, frames)?;

        if channels == 6 && self.prefer_fc_5_1 {
            let complete_frames = packet_samples.as_chunks::<6>().0;
            self.mono.reserve(complete_frames.len());
            self.mono_fc_alt.reserve(complete_frames.len());
            for frame in complete_frames {
                for (ch, &raw) in frame.iter().enumerate() {
                    let v = if raw.is_finite() { f64::from(raw) } else { 0.0 };
                    self.ch_sum_sq[ch] += v * v;
                }
                let fl = sanitize_sample(frame[0]);
                let fr = sanitize_sample(frame[1]);
                let fc = sanitize_sample(frame[2]);
                let sl = sanitize_sample(frame[4]);
                let sr = sanitize_sample(frame[5]);

                let lr_avg = 0.5 * (fl + fr);
                self.mono_fc_alt
                    .push((FC_WEIGHT * fc + LR_WEIGHT * lr_avg).clamp(-1.0, 1.0));

                let mixed = W_FL * fl + W_FR * fr + W_FC * fc + W_SL * sl + W_SR * sr;
                self.mono.push((mixed / ITU_NORM).clamp(-1.0, 1.0));
            }
            self.total_frames += complete_frames.len();
            return Ok(());
        }

        let (packet_mono, _used_fc) = downmix_to_mono(packet_samples, channels, self.mode);
        self.total_frames += packet_mono.len();
        self.mono.extend_from_slice(&packet_mono);
        Ok(())
    }

    fn finish(self) -> Result<(Vec<f32>, u32, usize)> {
        let Some((sample_rate, channels)) = self.stream_format else {
            return Err(WhixpiError::AudioDecode(
                "symphonia decoded zero audio samples".to_string(),
            ));
        };
        if self.total_frames == 0 || self.mono.is_empty() {
            return Err(WhixpiError::AudioDecode(
                "symphonia decoded zero audio samples".to_string(),
            ));
        }
        if channels == 6 && self.prefer_fc_5_1 {
            let frames_f64 = self.total_frames as f64;
            let rms_per_ch: [f64; 6] =
                std::array::from_fn(|ch| (self.ch_sum_sq[ch] / frames_f64).sqrt());
            let fc_rms = rms_per_ch[2];
            let mix_rms = rms_per_ch.iter().sum::<f64>() / 6.0;
            if fc_rms >= FC_RATIO_THRESHOLD * mix_rms && fc_rms > FC_MIN_RMS {
                return Ok((self.mono_fc_alt, sample_rate, channels));
            }
        }
        Ok((self.mono, sample_rate, channels))
    }
}

const MAX_WAV_CHANNELS: u16 = 64;
const MAX_RIFF_CHUNKS_SCANNED: usize = 64;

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

/// Purely syntactic pre-flight check run BEFORE any OS filesystem call (`is_file`, `open`, etc.)
/// to prevent Windows SMB/NTLM network probes on UNC paths and Win32 device-namespace opens.
pub(crate) fn reject_unsafe_media_path(path: &Path) -> Result<()> {
    let raw = path.to_string_lossy();
    if raw.contains('\0') {
        return Err(WhixpiError::SecurityViolation(
            "NUL byte in media path is not allowed".to_string(),
        ));
    }

    let slashed = raw.replace('/', "\\");
    if slashed.starts_with(r"\\") {
        if slashed.starts_with(r"\\.\") || slashed == r"\\." {
            return Err(WhixpiError::SecurityViolation(
                "Win32 device path is not allowed".to_string(),
            ));
        }
        if slashed.starts_with(r"\\?\") {
            let is_unc = slashed.eq_ignore_ascii_case(r"\\?\UNC")
                || (slashed.len() >= 8
                    && slashed.is_char_boundary(8)
                    && slashed[..8].eq_ignore_ascii_case(r"\\?\UNC\"));
            if is_unc {
                return Err(WhixpiError::SecurityViolation(
                    "UNC path is not allowed".to_string(),
                ));
            }
            if !is_extended_drive_path(&slashed) {
                return Err(WhixpiError::SecurityViolation(
                    "Win32 device namespace path is not allowed".to_string(),
                ));
            }
        } else {
            return Err(WhixpiError::SecurityViolation(
                "UNC path is not allowed".to_string(),
            ));
        }
    }

    for seg in slashed.split('\\') {
        if is_windows_reserved_device_name(seg) {
            return Err(WhixpiError::SecurityViolation(
                "Windows reserved device name is not allowed".to_string(),
            ));
        }
    }

    Ok(())
}

/// Lightweight RIFF/WAVE `fmt ` chunk pre-validator to reject crafted headers before Symphonia
/// (mitigates `symphonia-format-riff 0.6.1` `u16` multiply overflow panic on extreme channels).
fn validate_riff_wave_fmt(path: &Path) -> Result<()> {
    let Ok(mut file) = File::open(path) else {
        return Ok(());
    };
    let mut header = [0_u8; 12];
    if file.read_exact(&mut header).is_err() {
        return Ok(());
    }
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Ok(());
    }

    for _ in 0..MAX_RIFF_CHUNKS_SCANNED {
        let mut chunk_hdr = [0_u8; 8];
        if file.read_exact(&mut chunk_hdr).is_err() {
            return Ok(());
        }
        let chunk_id = &chunk_hdr[0..4];
        let chunk_size =
            u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]);
        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err(WhixpiError::AudioDecode(
                    "invalid RIFF/WAVE fmt chunk size".to_string(),
                ));
            }
            let mut fmt = [0_u8; 16];
            if file.read_exact(&mut fmt).is_err() {
                return Err(WhixpiError::AudioDecode(
                    "truncated RIFF/WAVE fmt chunk".to_string(),
                ));
            }
            let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
            if channels == 0 || channels > MAX_WAV_CHANNELS {
                return Err(WhixpiError::AudioDecode(format!(
                    "invalid RIFF/WAVE channel count: {channels}"
                )));
            }
            if sample_rate == 0 {
                return Err(WhixpiError::AudioDecode(
                    "invalid RIFF/WAVE sample rate: 0".to_string(),
                ));
            }
            if bits_per_sample == 0 {
                return Err(WhixpiError::AudioDecode(
                    "invalid RIFF/WAVE bits per sample: 0".to_string(),
                ));
            }
            if channels.checked_mul(bits_per_sample / 8).is_none()
                || channels.checked_mul(bits_per_sample.div_ceil(8)).is_none()
            {
                return Err(WhixpiError::AudioDecode(
                    "RIFF/WAVE fmt block size overflow".to_string(),
                ));
            }
            return Ok(());
        }

        let padded_size = u64::from(chunk_size) + u64::from(chunk_size & 1);
        let Ok(offset) = i64::try_from(padded_size) else {
            return Ok(());
        };
        if file.seek(SeekFrom::Current(offset)).is_err() {
            return Ok(());
        }
    }

    Ok(())
}

fn catch_symphonia_panic<T, F>(op: &str, f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(WhixpiError::AudioDecode(format!(
            "symphonia panicked during {op}; rejected malformed media"
        )))
    })
}

/// Probes media container/codec/sample-rate/channels/duration metadata.
///
/// Uses `symphonia 0.6.1` first; falls back to safe `ffprobe` if Symphonia cannot probe the file.
pub fn probe_media(path: &Path) -> Result<MediaProbe> {
    reject_unsafe_media_path(path)?;
    if !path.is_file() {
        return Err(WhixpiError::InvalidInput(
            "media input file does not exist".to_string(),
        ));
    }
    validate_riff_wave_fmt(path)?;

    match probe_with_symphonia(path) {
        Ok(probe) => Ok(probe),
        Err(symphonia_err) => {
            let (source_tag, ffmpeg_path) = detect_ffmpeg_source();
            if let Some(ffprobe) = detect_ffprobe_path(ffmpeg_path.as_deref()) {
                probe_with_ffprobe(path, &ffprobe, safe_backend_label(source_tag))
            } else {
                Err(symphonia_err)
            }
        }
    }
}

/// Decodes any supported audio/video file to canonical 16 kHz mono `f32` PCM (`start_sample: 0`).
///
/// Uses `symphonia 0.6.1` + smart 5.1 `FC` selector + `rubato 5.2.0` first.
/// Falls back to safe shell-free `ffmpeg` pipe when Symphonia does not support the container/codec
/// (e.g., AC-3, E-AC-3, DTS, Opus, WMA, HE-AAC).
pub fn decode_to_16k_mono(path: &Path, mode: ContentMode) -> Result<(AudioChunk, MediaProbe)> {
    reject_unsafe_media_path(path)?;
    if !path.is_file() {
        return Err(WhixpiError::InvalidInput(
            "media input file does not exist".to_string(),
        ));
    }
    validate_riff_wave_fmt(path)?;

    match decode_with_symphonia(path, mode) {
        Ok(res) => Ok(res),
        Err(symphonia_err) => {
            let (source_tag, maybe_ffmpeg) = detect_ffmpeg_source();
            let Some(ffmpeg_exe) = maybe_ffmpeg else {
                return Err(symphonia_err);
            };

            let backend_label = safe_backend_label(source_tag);
            let probed = detect_ffprobe_path(Some(&ffmpeg_exe))
                .and_then(|ffprobe_exe| probe_with_ffprobe(path, &ffprobe_exe, backend_label).ok());

            let prefer_fc = mode.preset().prefer_center_channel_5_1;
            let use_fc_boost = prefer_fc
                && probed
                    .as_ref()
                    .is_some_and(|p| p.channels >= 6 && p.has_center_channel);
            let opts = FfmpegDecodeOptions {
                center_channel_boost: use_fc_boost,
                input_channels: probed.as_ref().map(|p| p.channels),
                timeout: DEFAULT_FFMPEG_TIMEOUT,
            };

            let chunk = match decode_with_ffmpeg_with_options(path, &ffmpeg_exe, opts) {
                Ok(chunk) => chunk,
                Err(err) if use_fc_boost && is_fc_filter_fallback_candidate(&err) => {
                    let fallback_opts = FfmpegDecodeOptions {
                        center_channel_boost: false,
                        input_channels: probed.as_ref().map(|p| p.channels),
                        timeout: DEFAULT_FFMPEG_TIMEOUT,
                    };
                    decode_with_ffmpeg_with_options(path, &ffmpeg_exe, fallback_opts)?
                }
                Err(err) => return Err(err),
            };
            let probe =
                probed.unwrap_or_else(|| fallback_probe_from_chunk(path, &chunk, backend_label));

            Ok((chunk, probe))
        }
    }
}

fn fallback_probe_from_chunk(path: &Path, chunk: &AudioChunk, backend_label: &str) -> MediaProbe {
    let container = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "unknown".to_string());
    MediaProbe {
        file_name: safe_file_name(path),
        duration_seconds: Some(chunk.duration_seconds()),
        sample_rate: chunk.sample_rate,
        channels: 1,
        codec: "unknown".to_string(),
        container,
        has_center_channel: false,
        decoder_backend: safe_backend_label(backend_label).to_string(),
    }
}

fn open_symphonia(
    path: &Path,
) -> Result<(Box<dyn symphonia::core::formats::FormatReader>, String)> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|err| WhixpiError::AudioDecode(format!("symphonia probe failed: {err}")))?;

    let container = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "unknown".to_string());

    Ok((format, container))
}

fn track_duration_seconds(track: &Track) -> Option<f64> {
    let (Some(tb), Some(n_frames)) = (track.time_base, track.num_frames) else {
        return None;
    };
    let time = tb.calc_duration(SymphoniaDuration::new(n_frames))?;
    let secs = time.as_secs_f64();
    if secs.is_finite() && secs >= 0.0 {
        Some(secs)
    } else {
        None
    }
}

fn probe_with_symphonia(path: &Path) -> Result<MediaProbe> {
    catch_symphonia_panic("probe", || {
        let (format, container) = open_symphonia(path)?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| WhixpiError::AudioDecode("no audio track found in media".to_string()))?;

        let audio_params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| {
                WhixpiError::AudioDecode("missing audio codec parameters".to_string())
            })?;

        let sample_rate = audio_params.sample_rate.unwrap_or(0);
        let channels_usize = audio_params
            .channels
            .as_ref()
            .map(|ch| ch.count())
            .unwrap_or(0);
        if sample_rate == 0 || channels_usize == 0 {
            return Err(WhixpiError::AudioDecode(
                "invalid audio stream metadata: zero sample rate or channel count".to_string(),
            ));
        }
        let channels = u16::try_from(channels_usize).unwrap_or(u16::MAX);
        let duration_seconds = track_duration_seconds(track);

        Ok(MediaProbe {
            file_name: safe_file_name(path),
            duration_seconds,
            sample_rate,
            channels,
            codec: format!("{:?}", audio_params.codec),
            container,
            has_center_channel: channels == 6,
            decoder_backend: "symphonia_native".to_string(),
        })
    })
}

fn decode_with_symphonia(path: &Path, mode: ContentMode) -> Result<(AudioChunk, MediaProbe)> {
    catch_symphonia_panic("decode", || {
        let (mut format, container) = open_symphonia(path)?;
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| WhixpiError::AudioDecode("no audio track found in media".to_string()))?;

        let track_id = track.id;
        let audio_params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| WhixpiError::AudioDecode("missing audio codec parameters".to_string()))?
            .clone();

        let codec_label = format!("{:?}", audio_params.codec);

        let header_duration = track_duration_seconds(track);

        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|err| {
                WhixpiError::AudioDecode(format!("symphonia decoder init failed: {err}"))
            })?;

        let mut accumulator = StreamingMonoAccumulator::new(mode);
        let mut packet_samples: Vec<f32> = Vec::new();
        const MAX_RESET_REQUIRED_RETRIES: usize = 64;
        let mut reset_retries: usize = 0;

        loop {
            let packet_opt = match format.next_packet() {
                Ok(pkt) => pkt,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    reset_retries += 1;
                    if reset_retries > MAX_RESET_REQUIRED_RETRIES {
                        return Err(WhixpiError::AudioDecode(
                            "symphonia decoder exceeded ResetRequired retry limit".to_string(),
                        ));
                    }
                    decoder.reset();
                    continue;
                }
                Err(err) => {
                    return Err(WhixpiError::AudioDecode(format!(
                        "symphonia packet read failed: {err}"
                    )));
                }
            };

            let Some(packet) = packet_opt else {
                break;
            };

            if packet.track_id != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = audio_buf.spec();
                    let pkt_sample_rate = spec.rate();
                    let pkt_channels = spec.channels().count();
                    let pkt_frames = audio_buf.frames();
                    if pkt_frames == 0 {
                        continue;
                    }
                    accumulator.validate_packet_metadata(
                        pkt_sample_rate,
                        pkt_channels,
                        pkt_frames,
                    )?;
                    audio_buf.copy_to_vec_interleaved(&mut packet_samples);
                    accumulator.push_interleaved_packet(
                        &packet_samples,
                        pkt_sample_rate,
                        pkt_channels,
                    )?;
                }
                Err(SymphoniaError::DecodeError(_)) => {
                    // Skip isolated corrupted frames and continue decoding stream.
                    continue;
                }
                Err(SymphoniaError::ResetRequired) => {
                    reset_retries += 1;
                    if reset_retries > MAX_RESET_REQUIRED_RETRIES {
                        return Err(WhixpiError::AudioDecode(
                            "symphonia decoder exceeded ResetRequired retry limit".to_string(),
                        ));
                    }
                    decoder.reset();
                    continue;
                }
                Err(err) => {
                    return Err(WhixpiError::AudioDecode(format!(
                        "symphonia decode failed: {err}"
                    )));
                }
            }
        }

        let (mono, detected_sample_rate, detected_channels) = accumulator.finish()?;
        let samples_16k = resample_to_16k_mono(mono, detected_sample_rate)?;

        let chunk = AudioChunk {
            start_sample: 0,
            sample_rate: SAMPLE_RATE_HZ,
            samples: samples_16k,
        };

        let duration_seconds = header_duration.or_else(|| Some(chunk.duration_seconds()));
        let probe = MediaProbe {
            file_name: safe_file_name(path),
            duration_seconds,
            sample_rate: detected_sample_rate,
            channels: u16::try_from(detected_channels).unwrap_or(u16::MAX),
            codec: codec_label,
            container,
            has_center_channel: detected_channels == 6,
            decoder_backend: "symphonia_native".to_string(),
        };

        Ok((chunk, probe))
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::NamedTempFile;

    use super::*;

    fn write_pcm16_wav(
        sample_rate: u32,
        channels: u16,
        frames: usize,
        sample_fn: impl Fn(usize, u16) -> f32,
    ) -> std::result::Result<NamedTempFile, Box<dyn std::error::Error>> {
        let mut tmp = tempfile::Builder::new().suffix(".wav").tempfile()?;
        let data_bytes = u32::try_from(frames * usize::from(channels) * 2)?;
        let byte_rate = sample_rate * u32::from(channels) * 2;
        let block_align = channels * 2;
        let riff_size = 36 + data_bytes;

        tmp.write_all(b"RIFF")?;
        tmp.write_all(&riff_size.to_le_bytes())?;
        tmp.write_all(b"WAVE")?;
        tmp.write_all(b"fmt ")?;
        tmp.write_all(&16_u32.to_le_bytes())?;
        tmp.write_all(&1_u16.to_le_bytes())?; // PCM
        tmp.write_all(&channels.to_le_bytes())?;
        tmp.write_all(&sample_rate.to_le_bytes())?;
        tmp.write_all(&byte_rate.to_le_bytes())?;
        tmp.write_all(&block_align.to_le_bytes())?;
        tmp.write_all(&16_u16.to_le_bytes())?; // bits per sample
        tmp.write_all(b"data")?;
        tmp.write_all(&data_bytes.to_le_bytes())?;

        for f in 0..frames {
            for ch in 0..channels {
                let s = sample_fn(f, ch).clamp(-1.0, 1.0);
                let i16_val = (s * 32_767.0) as i16;
                tmp.write_all(&i16_val.to_le_bytes())?;
            }
        }
        tmp.flush()?;
        Ok(tmp)
    }

    #[test]
    fn probes_and_decodes_16k_mono_wav() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let wav = write_pcm16_wav(16_000, 1, 16_000, |f, _| {
            ((f as f32) * 2.0 * std::f32::consts::PI * 440.0 / 16_000.0).sin() * 0.4
        })?;

        let probe = probe_media(wav.path())?;
        assert_eq!(probe.sample_rate, 16_000);
        assert_eq!(probe.channels, 1);
        assert!(!probe.has_center_channel);
        assert_eq!(probe.decoder_backend, "symphonia_native");

        let (chunk, dec_probe) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;
        assert_eq!(chunk.start_sample, 0);
        assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);
        assert_eq!(chunk.samples.len(), 16_000);
        assert!((chunk.duration_seconds() - 1.0).abs() < 1e-3);
        assert_eq!(dec_probe.channels, 1);
        Ok(())
    }

    #[test]
    fn decodes_48k_stereo_wav_and_resamples_to_16k()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let wav = write_pcm16_wav(48_000, 2, 48_000, |f, _ch| {
            ((f as f32) * 2.0 * std::f32::consts::PI * 300.0 / 48_000.0).sin() * 0.5
        })?;

        let (chunk, probe) = decode_to_16k_mono(wav.path(), ContentMode::Podcast)?;
        assert_eq!(probe.sample_rate, 48_000);
        assert_eq!(probe.channels, 2);
        assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);
        assert!(chunk.samples.len().abs_diff(16_000) <= 64);
        Ok(())
    }

    #[test]
    fn u64_sample_offset_preserves_sub_millisecond_precision_at_3_hours() {
        // 3 hours = 10,800 seconds = 172,800,000 samples @ 16 kHz.
        let three_hours_samples: u64 = 3 * 3600 * u64::from(SAMPLE_RATE_HZ);
        let chunk = AudioChunk {
            start_sample: three_hours_samples + 16, // +1.000 ms
            sample_rate: SAMPLE_RATE_HZ,
            samples: Vec::new(),
        };
        let expected_seconds = 10_800.001_f64;
        let drift_ms = (chunk.start_seconds() - expected_seconds).abs() * 1000.0;
        assert!(drift_ms < 1.0, "drift was {drift_ms} ms");

        // Contrast: f32 loses precision at 172,800,000 samples while u64/f64 stays exact.
        let back_to_sample = (chunk.start_seconds() * f64::from(SAMPLE_RATE_HZ)).round() as u64;
        assert_eq!(back_to_sample, three_hours_samples + 16);
    }

    #[test]
    fn streaming_accumulator_rejects_mid_stream_format_change_and_oom_limits() {
        let mut ch_change = StreamingMonoAccumulator::with_limits(ContentMode::Video, 1024, 1024);
        assert!(
            ch_change
                .push_interleaved_packet(&[0.1, 0.2, 0.3, 0.4], 16_000, 2)
                .is_ok()
        );
        assert!(matches!(
            ch_change.push_interleaved_packet(&[0.1, 0.2], 16_000, 1),
            Err(WhixpiError::AudioDecode(msg)) if msg.contains("mid-stream")
        ));

        let mut sr_change = StreamingMonoAccumulator::with_limits(ContentMode::Video, 1024, 1024);
        assert!(
            sr_change
                .push_interleaved_packet(&[0.1, 0.2], 48_000, 2)
                .is_ok()
        );
        assert!(matches!(
            sr_change.push_interleaved_packet(&[0.1, 0.2], 44_100, 2),
            Err(WhixpiError::AudioDecode(msg)) if msg.contains("mid-stream")
        ));

        let mut cap_in = StreamingMonoAccumulator::with_limits(ContentMode::Podcast, 4, 1024);
        assert!(
            cap_in
                .push_interleaved_packet(&[0.1, 0.2, 0.3], 16_000, 1)
                .is_ok()
        );
        assert!(matches!(
            cap_in.push_interleaved_packet(&[0.4, 0.5], 16_000, 1),
            Err(WhixpiError::AudioDecode(msg)) if msg.contains("safety limit")
        ));

        // 8 kHz -> 16 kHz upsample of 5 frames estimates 10 output samples (> max_output_samples=8).
        let mut cap_out = StreamingMonoAccumulator::with_limits(ContentMode::Podcast, 100, 8);
        assert!(matches!(
            cap_out.push_interleaved_packet(&[0.1; 5], 8_000, 1),
            Err(WhixpiError::AudioDecode(msg)) if msg.contains("safety limit")
        ));

        let mut pkt_bomb = StreamingMonoAccumulator::with_limits(ContentMode::Video, 10, 100);
        assert!(matches!(
            pkt_bomb.validate_packet_metadata(48_000, 6, 2),
            Err(WhixpiError::AudioDecode(msg)) if msg.contains("exceeds safety limit")
        ));

        let empty = StreamingMonoAccumulator::new(ContentMode::Video);
        assert!(matches!(empty.finish(), Err(WhixpiError::AudioDecode(_))));
    }

    #[test]
    fn streaming_accumulator_matches_full_5_1_film_downmix_across_packets()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Case 1: Packet 1 has silent FC, Packet 2 has strong speech on FC so whole-stream RMS activates FC.
        let mut all_active = Vec::new();
        let mut pkt1 = Vec::new();
        let mut pkt2 = Vec::new();
        for _ in 0..64 {
            pkt1.extend_from_slice(&[0.05_f32, 0.05, 0.0, 0.0, 0.01, 0.01]);
        }
        for i in 0..192 {
            let voice = 0.85_f32 * ((i as f32) * 0.1).sin();
            pkt2.extend_from_slice(&[0.05_f32, 0.05, voice, 0.0, 0.01, 0.01]);
        }
        all_active.extend_from_slice(&pkt1);
        all_active.extend_from_slice(&pkt2);

        let (expected_active, used_fc) = downmix_to_mono(&all_active, 6, ContentMode::Film);
        assert!(used_fc);

        let mut acc = StreamingMonoAccumulator::new(ContentMode::Film);
        acc.push_interleaved_packet(&pkt1, 48_000, 6)?;
        acc.push_interleaved_packet(&pkt2, 48_000, 6)?;
        let (actual_active, rate, ch) = acc.finish()?;
        assert_eq!((rate, ch), (48_000, 6));
        assert_eq!(actual_active.len(), expected_active.len());
        for (a, b) in actual_active.iter().zip(&expected_active) {
            assert!((a - b).abs() < 1e-6, "mismatch: {a} vs {b}");
        }

        // Case 2: Silent FC across stream falls back identically to ITU weighted mix.
        let mut fallback_stream = Vec::new();
        for i in 0..128 {
            let bg = 0.5_f32 * ((i as f32) * 0.07).sin();
            fallback_stream.extend_from_slice(&[bg, bg, 0.0, 0.3, 0.1 * bg, 0.1 * bg]);
        }
        let (expected_fb, used_fc_fb) = downmix_to_mono(&fallback_stream, 6, ContentMode::Film);
        assert!(!used_fc_fb);

        let mut acc_fb = StreamingMonoAccumulator::new(ContentMode::Film);
        acc_fb.push_interleaved_packet(&fallback_stream[..300], 48_000, 6)?;
        acc_fb.push_interleaved_packet(&fallback_stream[300..], 48_000, 6)?;
        let (actual_fb, _, _) = acc_fb.finish()?;
        assert_eq!(actual_fb.len(), expected_fb.len());
        for (a, b) in actual_fb.iter().zip(&expected_fb) {
            assert!((a - b).abs() < 1e-6, "fallback mismatch: {a} vs {b}");
        }
        Ok(())
    }

    #[test]
    fn probe_with_symphonia_rejects_zero_sample_rate_wav()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("whixpi_zero_sr_{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let wav_path = dir.join("zero_sr.wav");
        // Craft minimal PCM WAV header with sample_rate = 0 and channels = 1.
        let mut wav = Vec::with_capacity(48);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&40u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // channels = 1
        wav.extend_from_slice(&0u32.to_le_bytes()); // sample_rate = 0 (invalid)
        wav.extend_from_slice(&0u32.to_le_bytes()); // byte_rate
        wav.extend_from_slice(&2u16.to_le_bytes()); // block_align
        wav.extend_from_slice(&16u16.to_le_bytes()); // bits_per_sample
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&4u32.to_le_bytes());
        wav.extend_from_slice(&[0u8; 4]);
        std::fs::write(&wav_path, &wav)?;

        let err = probe_with_symphonia(&wav_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            matches!(err, Err(WhixpiError::AudioDecode(_))),
            "expected AudioDecode error for 0 Hz WAV, got {err:?}"
        );
        Ok(())
    }
}
