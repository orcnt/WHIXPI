use std::fs;
use std::io::Write;
use std::path::Path;

use tempfile::{NamedTempFile, TempDir};
use whixpi_audio::downmix::{channel_rms, downmix_to_mono, rms_f32};
use whixpi_audio::resample::resample_to_16k_mono;
use whixpi_audio::{decode_to_16k_mono, detect_ffmpeg_source, probe_media};
use whixpi_core::{ContentMode, SAMPLE_RATE_HZ, WhixpiError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_pcm16_wav_at(
    path: &Path,
    sample_rate: u32,
    channels: u16,
    frames: usize,
    sample_fn: impl Fn(usize, u16) -> f32,
) -> TestResult {
    let mut file = fs::File::create(path)?;
    let data_bytes = u32::try_from(frames * usize::from(channels) * 2)?;
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = channels * 2;
    let riff_size = 36 + data_bytes;

    file.write_all(b"RIFF")?;
    file.write_all(&riff_size.to_le_bytes())?;
    file.write_all(b"WAVE")?;
    file.write_all(b"fmt ")?;
    file.write_all(&16_u32.to_le_bytes())?;
    file.write_all(&1_u16.to_le_bytes())?;
    file.write_all(&channels.to_le_bytes())?;
    file.write_all(&sample_rate.to_le_bytes())?;
    file.write_all(&byte_rate.to_le_bytes())?;
    file.write_all(&block_align.to_le_bytes())?;
    file.write_all(&16_u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data_bytes.to_le_bytes())?;

    for f in 0..frames {
        for ch in 0..channels {
            let s = sample_fn(f, ch).clamp(-1.0, 1.0);
            let i16_val = (s * 32_767.0) as i16;
            file.write_all(&i16_val.to_le_bytes())?;
        }
    }
    file.flush()?;
    Ok(())
}

fn write_pcm16_wav(
    sample_rate: u32,
    channels: u16,
    frames: usize,
    sample_fn: impl Fn(usize, u16) -> f32,
) -> Result<NamedTempFile, Box<dyn std::error::Error>> {
    let tmp = tempfile::Builder::new().suffix(".wav").tempfile()?;
    write_pcm16_wav_at(tmp.path(), sample_rate, channels, frames, sample_fn)?;
    Ok(tmp)
}

/// Writes a spec-compliant `WAVE_FORMAT_EXTENSIBLE` 5.1 (6-channel) PCM16 WAV
/// with layout `[FL, FR, FC, LFE, BL, BR]` (`dwChannelMask = 0x3F`).
fn write_5_1_extensible_wav(
    sample_rate: u32,
    frames: usize,
    sample_fn: impl Fn(usize, u16) -> f32,
) -> Result<NamedTempFile, Box<dyn std::error::Error>> {
    let mut tmp = tempfile::Builder::new().suffix(".wav").tempfile()?;
    let channels: u16 = 6;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate * u32::from(block_align);
    let data_bytes = u32::try_from(frames * usize::from(block_align))?;
    let fmt_chunk_size: u32 = 40;
    let riff_size: u32 = 4 + (8 + fmt_chunk_size) + (8 + data_bytes);
    let ks_dataformat_subtype_pcm: [u8; 16] = [
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
        0x71,
    ];

    tmp.write_all(b"RIFF")?;
    tmp.write_all(&riff_size.to_le_bytes())?;
    tmp.write_all(b"WAVE")?;
    tmp.write_all(b"fmt ")?;
    tmp.write_all(&fmt_chunk_size.to_le_bytes())?;
    tmp.write_all(&0xFFFE_u16.to_le_bytes())?; // WAVE_FORMAT_EXTENSIBLE
    tmp.write_all(&channels.to_le_bytes())?;
    tmp.write_all(&sample_rate.to_le_bytes())?;
    tmp.write_all(&byte_rate.to_le_bytes())?;
    tmp.write_all(&block_align.to_le_bytes())?;
    tmp.write_all(&bits_per_sample.to_le_bytes())?;
    tmp.write_all(&22_u16.to_le_bytes())?; // cbSize
    tmp.write_all(&bits_per_sample.to_le_bytes())?; // wValidBitsPerSample
    tmp.write_all(&0x003F_u32.to_le_bytes())?; // FL|FR|FC|LFE|BL|BR
    tmp.write_all(&ks_dataformat_subtype_pcm)?;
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
fn nonexistent_and_directory_paths_return_invalid_input() -> TestResult {
    let dir = TempDir::new()?;
    let missing = dir.path().join("missing.wav");

    assert!(matches!(
        probe_media(&missing),
        Err(WhixpiError::InvalidInput(_))
    ));
    assert!(matches!(
        decode_to_16k_mono(&missing, ContentMode::Video),
        Err(WhixpiError::InvalidInput(_))
    ));
    assert!(matches!(
        probe_media(dir.path()),
        Err(WhixpiError::InvalidInput(_))
    ));
    assert!(matches!(
        decode_to_16k_mono(dir.path(), ContentMode::Film),
        Err(WhixpiError::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn zero_byte_file_fails_cleanly_without_panic() -> TestResult {
    let mut tmp = tempfile::Builder::new().suffix(".wav").tempfile()?;
    tmp.flush()?;

    assert!(probe_media(tmp.path()).is_err());
    assert!(decode_to_16k_mono(tmp.path(), ContentMode::Video).is_err());
    Ok(())
}

#[test]
fn corrupt_truncated_and_empty_data_wav_fail_cleanly() -> TestResult {
    // 1. Arbitrary corrupt bytes.
    let mut garbage = tempfile::Builder::new().suffix(".wav").tempfile()?;
    garbage.write_all(b"\xff\xfe\x00\x01NOT_A_VALID_MEDIA_FILE_PAYLOAD_1234567890")?;
    garbage.flush()?;
    assert!(probe_media(garbage.path()).is_err());
    assert!(decode_to_16k_mono(garbage.path(), ContentMode::Podcast).is_err());

    // 2. Truncated RIFF/WAVE header (only 20 bytes).
    let mut truncated = tempfile::Builder::new().suffix(".wav").tempfile()?;
    truncated.write_all(b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00")?;
    truncated.flush()?;
    assert!(probe_media(truncated.path()).is_err());
    assert!(decode_to_16k_mono(truncated.path(), ContentMode::Video).is_err());

    // 3. Valid header with zero PCM frames.
    let zero_frames = write_pcm16_wav(16_000, 1, 0, |_, _| 0.0)?;
    assert!(decode_to_16k_mono(zero_frames.path(), ContentMode::Video).is_err());

    // 4. Malformed header claiming 0 channels and 0 Hz sample rate.
    let mut bad_fmt = tempfile::Builder::new().suffix(".wav").tempfile()?;
    bad_fmt.write_all(b"RIFF")?;
    bad_fmt.write_all(&36_u32.to_le_bytes())?;
    bad_fmt.write_all(b"WAVEfmt ")?;
    bad_fmt.write_all(&16_u32.to_le_bytes())?;
    bad_fmt.write_all(&1_u16.to_le_bytes())?;
    bad_fmt.write_all(&0_u16.to_le_bytes())?;
    bad_fmt.write_all(&0_u32.to_le_bytes())?;
    bad_fmt.write_all(&0_u32.to_le_bytes())?;
    bad_fmt.write_all(&0_u16.to_le_bytes())?;
    bad_fmt.write_all(&16_u16.to_le_bytes())?;
    bad_fmt.write_all(b"data")?;
    bad_fmt.write_all(&0_u32.to_le_bytes())?;
    bad_fmt.flush()?;
    assert!(decode_to_16k_mono(bad_fmt.path(), ContentMode::Video).is_err());
    Ok(())
}

#[test]
fn decodes_44k1_stereo_wav_to_16k_mono_with_accurate_duration() -> TestResult {
    let sample_rate = 44_100u32;
    let frames = 88_200usize; // exactly 2.0 seconds
    let wav = write_pcm16_wav(sample_rate, 2, frames, |f, _ch| {
        ((f as f32) * 2.0 * std::f32::consts::PI * 440.0 / (sample_rate as f32)).sin() * 0.5
    })?;

    let (chunk, probe) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;
    assert_eq!(probe.sample_rate, sample_rate);
    assert_eq!(probe.channels, 2);
    assert!(!probe.has_center_channel);
    assert_eq!(chunk.start_sample, 0);
    assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);

    let expected_samples = 32_000usize;
    assert!(
        chunk.samples.len().abs_diff(expected_samples) <= 128,
        "expected ~{expected_samples} samples, got {}",
        chunk.samples.len()
    );
    assert!((chunk.duration_seconds() - 2.0).abs() < 0.02);
    assert!(chunk.samples.iter().all(|s| s.is_finite()));
    assert!(rms_f32(&chunk.samples) > 0.25);
    Ok(())
}

#[test]
fn decodes_48k_mono_wav_to_16k_mono_with_accurate_duration() -> TestResult {
    let sample_rate = 48_000u32;
    let frames = 72_000usize; // exactly 1.5 seconds
    let wav = write_pcm16_wav(sample_rate, 1, frames, |f, _| {
        ((f as f32) * 2.0 * std::f32::consts::PI * 330.0 / (sample_rate as f32)).sin() * 0.6
    })?;

    let (chunk, probe) = decode_to_16k_mono(wav.path(), ContentMode::Podcast)?;
    assert_eq!(probe.sample_rate, sample_rate);
    assert_eq!(probe.channels, 1);
    assert!(!probe.has_center_channel);
    assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);

    let expected_samples = 24_000usize;
    assert!(
        chunk.samples.len().abs_diff(expected_samples) <= 96,
        "expected ~{expected_samples} samples, got {}",
        chunk.samples.len()
    );
    assert!((chunk.duration_seconds() - 1.5).abs() < 0.015);
    assert!(chunk.samples.iter().all(|s| s.is_finite()));
    assert!(rms_f32(&chunk.samples) > 0.30);
    Ok(())
}

#[test]
fn stereo_left_only_and_phase_inverted_downmix_behave_accurately() -> TestResult {
    let sample_rate = 16_000u32;
    let frames = 16_000usize;

    let left_only = write_pcm16_wav(sample_rate, 2, frames, |f, ch| {
        if ch == 0 {
            ((f as f32) * 2.0 * std::f32::consts::PI * 440.0 / (sample_rate as f32)).sin() * 0.6
        } else {
            0.0
        }
    })?;
    let (lo_chunk, _) = decode_to_16k_mono(left_only.path(), ContentMode::Video)?;
    let lo_rms = rms_f32(&lo_chunk.samples);
    let expected_rms = 0.3 / 2.0_f64.sqrt();
    assert!(
        (lo_rms - expected_rms).abs() < 0.01,
        "rms={lo_rms}, expected={expected_rms}"
    );

    let inverted = write_pcm16_wav(sample_rate, 2, frames, |f, ch| {
        let s =
            ((f as f32) * 2.0 * std::f32::consts::PI * 440.0 / (sample_rate as f32)).sin() * 0.5;
        if ch == 0 { s } else { -s }
    })?;
    let (inv_chunk, _) = decode_to_16k_mono(inverted.path(), ContentMode::Video)?;
    assert!(rms_f32(&inv_chunk.samples) < 1e-4);
    Ok(())
}

#[test]
fn surround_5_1_wav_film_mode_boosts_active_center_over_video_mode() -> TestResult {
    let sample_rate = 48_000u32;
    let frames = 48_000usize;
    let wav = write_5_1_extensible_wav(sample_rate, frames, |f, ch| {
        let t = (f as f32) / (sample_rate as f32);
        match ch {
            0 | 1 => 0.05 * (2.0 * std::f32::consts::PI * 150.0 * t).sin(), // FL, FR quiet
            2 => 0.80 * (2.0 * std::f32::consts::PI * 600.0 * t).sin(),     // FC strong speech
            3 => 0.0,                                                       // LFE
            _ => 0.02 * (2.0 * std::f32::consts::PI * 120.0 * t).sin(),     // SL, SR faint
        }
    })?;

    let (film_chunk, film_probe) = decode_to_16k_mono(wav.path(), ContentMode::Film)?;
    let (video_chunk, video_probe) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;

    assert_eq!(film_probe.channels, 6);
    assert!(film_probe.has_center_channel);
    assert_eq!(video_probe.channels, 6);
    assert!(video_probe.has_center_channel);
    assert_eq!(film_chunk.sample_rate, SAMPLE_RATE_HZ);
    assert!(film_chunk.samples.len().abs_diff(16_000) <= 96);
    assert_eq!(film_chunk.samples.len(), video_chunk.samples.len());

    let film_rms = rms_f32(&film_chunk.samples);
    let video_rms = rms_f32(&video_chunk.samples);
    assert!(
        film_rms > video_rms * 1.8,
        "expected Film FC boost > 1.8x Video mix (film_rms={film_rms}, video_rms={video_rms})"
    );
    Ok(())
}

#[test]
fn surround_5_1_wav_silent_center_falls_back_identically_in_film_and_video() -> TestResult {
    let sample_rate = 48_000u32;
    let frames = 48_000usize;
    let wav = write_5_1_extensible_wav(sample_rate, frames, |f, ch| {
        let t = (f as f32) / (sample_rate as f32);
        match ch {
            0 | 1 => 0.60 * (2.0 * std::f32::consts::PI * 300.0 * t).sin(),
            2 => 0.0,                                                  // silent FC
            3 => 0.40 * (2.0 * std::f32::consts::PI * 60.0 * t).sin(), // LFE rumble
            _ => 0.15 * (2.0 * std::f32::consts::PI * 300.0 * t).sin(),
        }
    })?;

    let (film_chunk, _) = decode_to_16k_mono(wav.path(), ContentMode::Film)?;
    let (video_chunk, _) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;

    assert_eq!(film_chunk.samples.len(), video_chunk.samples.len());
    let max_diff = film_chunk
        .samples
        .iter()
        .zip(&video_chunk.samples)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_diff < 1e-5,
        "expected identical fallback mix, max_diff={max_diff}"
    );
    assert!(rms_f32(&film_chunk.samples) > 0.15);
    Ok(())
}

#[test]
fn downmix_5_1_gates_center_channel_threshold_and_excludes_lfe() {
    let frames = 1_024usize;

    // 1. LFE-only signal must be completely muted in ITU fallback.
    let mut lfe_only = Vec::with_capacity(frames * 6);
    for _ in 0..frames {
        lfe_only.extend_from_slice(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    }
    let (lfe_mono, used_fc_lfe) = downmix_to_mono(&lfe_only, 6, ContentMode::Film);
    assert!(!used_fc_lfe);
    assert!(rms_f32(&lfe_mono) == 0.0);

    // 2. Active FC below 0.35 * mix_rms must fall back cleanly.
    let mut quiet_fc = Vec::with_capacity(frames * 6);
    for i in 0..frames {
        let s = ((i as f32) * 0.1).sin();
        quiet_fc.extend_from_slice(&[0.9 * s, 0.9 * s, 0.05 * s, 0.0, 0.9 * s, 0.9 * s]);
    }
    let (_q_mono, used_fc_quiet) = downmix_to_mono(&quiet_fc, 6, ContentMode::Film);
    assert!(!used_fc_quiet);

    // 3. FC below absolute 1e-4 floor must not activate FC boost even if alone.
    let mut tiny_fc = Vec::with_capacity(frames * 6);
    for _ in 0..frames {
        tiny_fc.extend_from_slice(&[0.0, 0.0, 5e-5, 0.0, 0.0, 0.0]);
    }
    let (_t_mono, used_fc_tiny) = downmix_to_mono(&tiny_fc, 6, ContentMode::Film);
    assert!(!used_fc_tiny);

    // 4. Strong FC activates in Film, stays off in Video and Podcast.
    let mut strong_fc = Vec::with_capacity(frames * 6);
    for i in 0..frames {
        let s = ((i as f32) * 0.05).sin();
        strong_fc.extend_from_slice(&[0.1 * s, 0.1 * s, 0.8 * s, 0.0, 0.0, 0.0]);
    }
    let (_, film_used) = downmix_to_mono(&strong_fc, 6, ContentMode::Film);
    let (_, video_used) = downmix_to_mono(&strong_fc, 6, ContentMode::Video);
    let (_, podcast_used) = downmix_to_mono(&strong_fc, 6, ContentMode::Podcast);
    assert!(film_used);
    assert!(!video_used);
    assert!(!podcast_used);
}

#[test]
fn downmix_and_rms_sanitize_non_finite_and_partial_frames() {
    assert_eq!(rms_f32(&[]), 0.0);
    assert_eq!(rms_f32(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY]), 0.0);
    assert!(channel_rms(&[], 2).is_empty());
    assert_eq!(channel_rms(&[0.5, 0.5], 0), Vec::<f64>::new());
    assert_eq!(channel_rms(&[0.5], 2), vec![0.0, 0.0]);

    let (empty_mono, empty_fc) = downmix_to_mono(&[0.1, 0.2], 0, ContentMode::Film);
    assert!(empty_mono.is_empty());
    assert!(!empty_fc);

    // Stereo with non-finite samples and trailing incomplete sample.
    let (mono, fc) = downmix_to_mono(
        &[0.4, f32::NAN, f32::INFINITY, -0.6, 0.9],
        2,
        ContentMode::Video,
    );
    assert!(!fc);
    assert_eq!(mono.len(), 2);
    assert!(mono.iter().all(|s| s.is_finite()));
    assert!((mono[0] - 0.2).abs() < 1e-6);
    assert!((mono[1] - (-0.3)).abs() < 1e-6);

    // 8-channel fallback branch with non-finite values.
    let eight = [
        0.8_f32,
        f32::NAN,
        0.0,
        f32::NEG_INFINITY,
        0.0,
        0.0,
        0.0,
        0.0,
    ];
    let (m8, fc8) = downmix_to_mono(&eight, 8, ContentMode::Film);
    assert!(!fc8);
    assert_eq!(m8.len(), 1);
    assert!((m8[0] - 0.1).abs() < 1e-6);
}

#[test]
fn resample_handles_zero_rate_empty_44k1_and_8k_upsample() -> TestResult {
    assert!(matches!(
        resample_to_16k_mono(vec![0.1, 0.2], 0),
        Err(WhixpiError::AudioDecode(_))
    ));
    assert!(resample_to_16k_mono(Vec::new(), 44_100)?.is_empty());

    let passthrough = vec![0.1_f32, -0.25, 0.5, 0.0];
    assert_eq!(
        resample_to_16k_mono(passthrough.clone(), SAMPLE_RATE_HZ)?,
        passthrough
    );

    // 8 kHz -> 16 kHz upsample (1 second = 8_000 -> ~16_000).
    let src_8k: Vec<f32> = (0..8_000)
        .map(|i| ((i as f32) * 2.0 * std::f32::consts::PI * 220.0 / 8_000.0).sin() * 0.4)
        .collect();
    let up = resample_to_16k_mono(src_8k, 8_000)?;
    assert!(up.len().abs_diff(16_000) <= 64);
    assert!(up.iter().all(|s| s.is_finite()));

    // 44.1 kHz -> 16 kHz non-integer ratio (1 second = 44_100 -> ~16_000).
    let src_44k: Vec<f32> = (0..44_100)
        .map(|i| ((i as f32) * 2.0 * std::f32::consts::PI * 440.0 / 44_100.0).sin() * 0.4)
        .collect();
    let down = resample_to_16k_mono(src_44k, 44_100)?;
    assert!(down.len().abs_diff(16_000) <= 64);
    assert!(down.iter().all(|s| s.is_finite()));
    Ok(())
}

#[test]
fn turkish_spaced_path_metadata_exposes_only_safe_basename_and_tag() -> TestResult {
    let root = TempDir::new()?;
    let nested = root.path().join("Alparslan Orçun");
    fs::create_dir_all(&nested)?;
    let media_path = nested.join("Gizli Kayıt 1.wav");
    write_pcm16_wav_at(&media_path, 16_000, 1, 16_000, |f, _| {
        ((f as f32) * 2.0 * std::f32::consts::PI * 440.0 / 16_000.0).sin() * 0.3
    })?;

    let probe = probe_media(&media_path)?;
    assert_eq!(probe.file_name, "Gizli Kayıt 1.wav");
    assert!(!probe.file_name.contains("Alparslan"));
    assert!(!probe.file_name.contains('\\'));
    assert!(!probe.file_name.contains('/'));
    assert!(!probe.decoder_backend.contains('\\'));
    assert!(!probe.decoder_backend.contains('/'));
    assert!(!probe.decoder_backend.contains(':'));

    let (chunk, _) = decode_to_16k_mono(&media_path, ContentMode::Video)?;
    assert_eq!(chunk.samples.len(), 16_000);

    let (tag, _exe) = detect_ffmpeg_source();
    assert!(matches!(
        tag,
        "bundled" | "system_path" | "symphonia_native"
    ));
    Ok(())
}
