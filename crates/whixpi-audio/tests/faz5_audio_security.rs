//! Faz 5 adversarial security & robustness integration tests for `whixpi-audio`.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use tempfile::{NamedTempFile, TempDir};
use whixpi_audio::downmix::{channel_rms, downmix_to_mono, rms_f32};
use whixpi_audio::resample::{MAX_SOURCE_SAMPLE_RATE_HZ, resample_to_16k_mono};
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
    let mut file = File::create(path)?;
    let data_bytes = u32::try_from(frames * usize::from(channels) * 2)?;
    let byte_rate = sample_rate.saturating_mul(u32::from(channels) * 2);
    let block_align = channels * 2;
    let riff_size = 36_u32.saturating_add(data_bytes);

    file.write_all(b"RIFF")?;
    file.write_all(&riff_size.to_le_bytes())?;
    file.write_all(b"WAVE")?;
    file.write_all(b"fmt ")?;
    file.write_all(&16_u32.to_le_bytes())?;
    file.write_all(&1_u16.to_le_bytes())?; // PCM16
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

fn write_ieee_float32_wav(
    sample_rate: u32,
    channels: u16,
    samples_interleaved: &[f32],
) -> Result<NamedTempFile, Box<dyn std::error::Error>> {
    let mut tmp = tempfile::Builder::new().suffix(".wav").tempfile()?;
    let data_bytes = u32::try_from(samples_interleaved.len() * 4)?;
    let block_align = channels * 4;
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let riff_size = 36_u32.saturating_add(data_bytes);

    tmp.write_all(b"RIFF")?;
    tmp.write_all(&riff_size.to_le_bytes())?;
    tmp.write_all(b"WAVE")?;
    tmp.write_all(b"fmt ")?;
    tmp.write_all(&16_u32.to_le_bytes())?;
    tmp.write_all(&3_u16.to_le_bytes())?; // WAVE_FORMAT_IEEE_FLOAT
    tmp.write_all(&channels.to_le_bytes())?;
    tmp.write_all(&sample_rate.to_le_bytes())?;
    tmp.write_all(&byte_rate.to_le_bytes())?;
    tmp.write_all(&block_align.to_le_bytes())?;
    tmp.write_all(&32_u16.to_le_bytes())?; // 32-bit float
    tmp.write_all(b"data")?;
    tmp.write_all(&data_bytes.to_le_bytes())?;

    for &s in samples_interleaved {
        tmp.write_all(&s.to_le_bytes())?;
    }
    tmp.flush()?;
    Ok(tmp)
}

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
    tmp.write_all(&22_u16.to_le_bytes())?;
    tmp.write_all(&bits_per_sample.to_le_bytes())?;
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

/// Normalized single-bin DFT magnitude at `freq_hz` for verifying frequency energy.
fn tone_magnitude(samples: &[f32], sample_rate: f64, freq_hz: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut re = 0.0_f64;
    let mut im = 0.0_f64;
    let omega = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
    for (i, &s) in samples.iter().enumerate() {
        let angle = omega * (i as f64);
        let v = f64::from(s);
        re += v * angle.cos();
        im += v * angle.sin();
    }
    (re * re + im * im).sqrt() / (samples.len() as f64)
}

/// Deterministic xorshift64 stream for reproducible fuzz payloads.
fn deterministic_garbage(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.max(1);
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push((x & 0xFF) as u8);
    }
    out
}

#[test]
fn rejects_zero_byte_files_across_extensions() -> TestResult {
    let dir = TempDir::new()?;
    for ext in ["wav", "mp4", "mkv", "mp3", "ogg"] {
        let path = dir.path().join(format!("empty.{ext}"));
        File::create(&path)?;
        assert!(
            probe_media(&path).is_err(),
            "zero-byte .{ext} must fail probe_media"
        );
        assert!(
            decode_to_16k_mono(&path, ContentMode::Video).is_err(),
            "zero-byte .{ext} must fail decode_to_16k_mono"
        );
    }
    // Zero-byte .flac must also fail decode cleanly (probe_media bug tracked in GERCEK_BUG-6).
    let empty_flac = dir.path().join("empty.flac");
    File::create(&empty_flac)?;
    assert!(
        decode_to_16k_mono(&empty_flac, ContentMode::Video).is_err(),
        "zero-byte .flac must fail decode_to_16k_mono"
    );
    Ok(())
}

#[test]
fn rejects_random_garbage_bytes_across_extensions() -> TestResult {
    let dir = TempDir::new()?;
    let payload = deterministic_garbage(32_768, 0xDEAD_BEEF_CAFE_BABE);
    for ext in ["wav", "mp4", "ogg", "m4a", "bin"] {
        let path = dir.path().join(format!("garbage.{ext}"));
        fs::write(&path, &payload)?;
        assert!(
            probe_media(&path).is_err(),
            "garbage .{ext} must fail probe_media"
        );
        assert!(
            decode_to_16k_mono(&path, ContentMode::Podcast).is_err(),
            "garbage .{ext} must fail decode_to_16k_mono"
        );
    }
    let garbage_flac = dir.path().join("garbage.flac");
    fs::write(&garbage_flac, &payload)?;
    assert!(
        decode_to_16k_mono(&garbage_flac, ContentMode::Podcast).is_err(),
        "garbage .flac must fail decode_to_16k_mono"
    );
    Ok(())
}

#[test]
fn rejects_truncated_riff_wav_headers_at_every_critical_prefix() -> TestResult {
    let dir = TempDir::new()?;
    let full = dir.path().join("template.wav");
    write_pcm16_wav_at(&full, 16_000, 1, 160, |_, _| 0.1)?;
    let full_bytes = fs::read(&full)?;
    assert!(full_bytes.len() > 44);

    // Every truncated header prefix from 1 byte up through 43 bytes (incomplete data chunk size)
    // plus exact 44-byte header with 0 actual PCM data must fail cleanly.
    for cut in [1usize, 3, 4, 8, 12, 16, 20, 24, 32, 36, 40, 43, 44] {
        let path = dir.path().join(format!("trunc_{cut}.wav"));
        fs::write(&path, &full_bytes[..cut])?;
        assert!(
            decode_to_16k_mono(&path, ContentMode::Video).is_err(),
            "truncated WAV ({cut} bytes) must fail decode_to_16k_mono"
        );
        if cut < 36 {
            assert!(
                probe_media(&path).is_err(),
                "truncated WAV header ({cut} bytes) must fail probe_media"
            );
        }
    }
    Ok(())
}

#[test]
fn rejects_fake_mp4_extension_containing_plain_text_and_shell_metachars() -> TestResult {
    let dir = TempDir::new()?;
    let path = dir.path().join("sahte_video.mp4");
    let text = concat!(
        "Bu dosya bir MP4 videosu değildir; düz metindir.\n",
        "$(whoami) && calc.exe | powershell -c Write-Host PWNED\n",
        "Türkçe karakterler: ğüşöçıİÖÇŞÜĞ\n"
    );
    fs::write(&path, text.as_bytes())?;

    assert!(probe_media(&path).is_err());
    assert!(decode_to_16k_mono(&path, ContentMode::Video).is_err());
    Ok(())
}

#[test]
fn handles_corrupt_wav_claiming_gigantic_chunk_sizes_without_oom_or_panic() -> TestResult {
    let dir = TempDir::new()?;

    // Case 1: WAV header claims ~4 GiB data chunk (0xFFFF_FF00) with 0 actual payload bytes.
    let bomb_empty = dir.path().join("huge_data_zero_body.wav");
    {
        let mut f = File::create(&bomb_empty)?;
        f.write_all(b"RIFF")?;
        f.write_all(&u32::MAX.to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&16_u32.to_le_bytes())?;
        f.write_all(&1_u16.to_le_bytes())?;
        f.write_all(&2_u16.to_le_bytes())?;
        f.write_all(&48_000_u32.to_le_bytes())?;
        f.write_all(&(48_000_u32 * 4).to_le_bytes())?;
        f.write_all(&4_u16.to_le_bytes())?;
        f.write_all(&16_u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&0xFFFF_FF00_u32.to_le_bytes())?;
        f.flush()?;
    }
    assert!(
        decode_to_16k_mono(&bomb_empty, ContentMode::Film).is_err(),
        "4 GiB fake data chunk with empty body must fail cleanly"
    );

    // Case 2: WAV header claims ~4 GiB `fmt ` chunk size (header bomb).
    let bomb_fmt = dir.path().join("huge_fmt_chunk.wav");
    {
        let mut f = File::create(&bomb_fmt)?;
        f.write_all(b"RIFF")?;
        f.write_all(&u32::MAX.to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&0xFFFF_FF00_u32.to_le_bytes())?;
        f.write_all(&[0_u8; 32])?;
        f.flush()?;
    }
    assert!(probe_media(&bomb_fmt).is_err());
    assert!(decode_to_16k_mono(&bomb_fmt, ContentMode::Video).is_err());

    // Case 3: WAV header claims excessive sample rate (> 768 kHz ceiling) with real PCM body.
    let bomb_rate = dir.path().join("excessive_rate.wav");
    write_pcm16_wav_at(
        &bomb_rate,
        MAX_SOURCE_SAMPLE_RATE_HZ + 1000,
        1,
        256,
        |_, _| 0.2,
    )?;
    assert!(
        decode_to_16k_mono(&bomb_rate, ContentMode::Video).is_err(),
        "sample rate above 768 kHz must be rejected cleanly"
    );

    // Case 4: WAV header claims u32::MAX sample rate with normal channel count (2 ch) + real body.
    let bomb_extreme_rate = dir.path().join("extreme_u32_max_rate.wav");
    {
        let mut f = File::create(&bomb_extreme_rate)?;
        f.write_all(b"RIFF")?;
        f.write_all(&64_u32.to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&16_u32.to_le_bytes())?;
        f.write_all(&1_u16.to_le_bytes())?;
        f.write_all(&2_u16.to_le_bytes())?;
        f.write_all(&u32::MAX.to_le_bytes())?;
        f.write_all(&u32::MAX.to_le_bytes())?;
        f.write_all(&4_u16.to_le_bytes())?;
        f.write_all(&16_u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&28_u32.to_le_bytes())?;
        f.write_all(&[0x11_u8; 28])?;
        f.flush()?;
    }
    assert!(decode_to_16k_mono(&bomb_extreme_rate, ContentMode::Video).is_err());
    Ok(())
}

#[test]
fn surround_5_1_film_mode_prioritizes_center_dialogue_and_rejects_lfe() -> TestResult {
    let sample_rate = 48_000_u32;
    let frames = 72_000_usize; // 1.5 seconds (spans multiple Symphonia packets)
    let wav = write_5_1_extensible_wav(sample_rate, frames, |f, ch| {
        let t = (f as f32) / (sample_rate as f32);
        match ch {
            0 | 1 => 0.12 * (2.0 * std::f32::consts::PI * 250.0 * t).sin(), // FL/FR quiet bg
            2 => 0.78 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin(),    // FC strong dialogue
            3 => 0.90 * (2.0 * std::f32::consts::PI * 55.0 * t).sin(),      // LFE loud rumble
            _ => 0.08 * (2.0 * std::f32::consts::PI * 180.0 * t).sin(),     // SL/SR ambient
        }
    })?;

    let (film_chunk, film_probe) = decode_to_16k_mono(wav.path(), ContentMode::Film)?;
    let (video_chunk, video_probe) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;

    assert_eq!(film_probe.sample_rate, 48_000);
    assert_eq!(film_probe.channels, 6);
    assert!(film_probe.has_center_channel);
    assert_eq!(video_probe.channels, 6);
    assert_eq!(film_chunk.sample_rate, SAMPLE_RATE_HZ);
    assert!(film_chunk.samples.len().abs_diff(24_000) <= 128);
    assert!(film_chunk.samples.iter().all(|s| s.is_finite()));
    assert!(video_chunk.samples.iter().all(|s| s.is_finite()));

    let film_fc_mag = tone_magnitude(&film_chunk.samples, f64::from(SAMPLE_RATE_HZ), 1000.0);
    let video_fc_mag = tone_magnitude(&video_chunk.samples, f64::from(SAMPLE_RATE_HZ), 1000.0);
    let film_lfe_mag = tone_magnitude(&film_chunk.samples, f64::from(SAMPLE_RATE_HZ), 55.0);

    // Film mode weights FC at 0.75 vs ITU normalized 1.0 / 3.414 ~= 0.293 (> 2.4x boost on FC).
    assert!(
        film_fc_mag > video_fc_mag * 2.0,
        "expected Film FC energy > 2.0x Video (film={film_fc_mag:.4}, video={video_fc_mag:.4})"
    );
    // LFE 55 Hz rumble must be excluded from mono downmix.
    assert!(
        film_lfe_mag < 0.01,
        "LFE rumble leaked into Film mono downmix: {film_lfe_mag:.4}"
    );
    Ok(())
}

#[test]
fn deterministic_48k_to_16k_resampling_is_bit_exact_and_finite() -> TestResult {
    let sample_rate = 48_000_u32;
    let frames = 48_000_usize; // 1.0 s
    let wav = write_5_1_extensible_wav(sample_rate, frames, |f, ch| {
        let t = (f as f32) / (sample_rate as f32);
        let base = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
        if ch == 2 { 0.7 * base } else { 0.1 * base }
    })?;

    let (run1, _) = decode_to_16k_mono(wav.path(), ContentMode::Film)?;
    let (run2, _) = decode_to_16k_mono(wav.path(), ContentMode::Film)?;

    assert_eq!(run1.sample_rate, SAMPLE_RATE_HZ);
    assert_eq!(run1.samples.len(), run2.samples.len());
    assert!(run1.samples.len().abs_diff(16_000) <= 64);
    assert!(run1.samples.iter().all(|s| s.is_finite()));
    for (idx, (&a, &b)) in run1.samples.iter().zip(&run2.samples).enumerate() {
        assert_eq!(
            a.to_bits(),
            b.to_bits(),
            "non-deterministic decode sample at index {idx}: {a} vs {b}"
        );
    }

    // Verify 440 Hz tone energy survived 48 kHz -> 16 kHz resampling cleanly.
    let mag_440 = tone_magnitude(&run1.samples, f64::from(SAMPLE_RATE_HZ), 440.0);
    let mag_2200 = tone_magnitude(&run1.samples, f64::from(SAMPLE_RATE_HZ), 2200.0);
    assert!(
        mag_440 > 0.20 && mag_440 > mag_2200 * 10.0,
        "unexpected resampled spectrum: mag_440={mag_440:.4}, mag_2200={mag_2200:.4}"
    );

    // Direct `resample_to_16k_mono` determinism check.
    let raw_48k: Vec<f32> = (0..48_000)
        .map(|i| ((i as f32) * 2.0 * std::f32::consts::PI * 523.25 / 48_000.0).sin() * 0.5)
        .collect();
    let rs1 = resample_to_16k_mono(raw_48k.clone(), 48_000)?;
    let rs2 = resample_to_16k_mono(raw_48k, 48_000)?;
    assert_eq!(rs1.len(), rs2.len());
    assert!(rs1.iter().all(|s| s.is_finite()));
    assert!(
        rs1.iter()
            .zip(&rs2)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "rubato 48k->16k resampling must be bit-for-bit deterministic"
    );
    Ok(())
}

#[test]
fn ieee_float32_wav_with_nan_and_inf_samples_sanitizes_to_finite_pcm() -> TestResult {
    let sample_rate = 48_000_u32;
    let frames = 12_000_usize; // 0.25 s
    let mut interleaved = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let s =
            ((i as f32) * 2.0 * std::f32::consts::PI * 440.0 / (sample_rate as f32)).sin() * 0.4;
        match i % 37 {
            0 => interleaved.extend_from_slice(&[f32::NAN, s]),
            1 => interleaved.extend_from_slice(&[s, f32::INFINITY]),
            2 => interleaved.extend_from_slice(&[f32::NEG_INFINITY, f32::NAN]),
            _ => interleaved.extend_from_slice(&[s, s]),
        }
    }

    let wav = write_ieee_float32_wav(sample_rate, 2, &interleaved)?;
    let (chunk, probe) = decode_to_16k_mono(wav.path(), ContentMode::Video)?;
    assert_eq!(probe.sample_rate, 48_000);
    assert_eq!(probe.channels, 2);
    assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);
    assert!(chunk.samples.len().abs_diff(4_000) <= 64);
    assert!(
        chunk.samples.iter().all(|s| s.is_finite()),
        "decoded 16 kHz PCM must contain zero NaN/Inf samples"
    );
    assert!(rms_f32(&chunk.samples) > 0.10);
    Ok(())
}

#[test]
fn unc_paths_and_windows_reserved_device_names_fail_cleanly_without_hang() {
    let adversarial_paths = [
        r"\\127.0.0.1\share\evil.wav",
        r"\\?\UNC\127.0.0.1\share\evil.wav",
        "NUL",
        "CON.wav",
        "PRN.wav",
        "AUX.mp3",
        "COM1.wav",
        "LPT1.wav",
    ];

    for raw in adversarial_paths {
        let started = Instant::now();
        let path = Path::new(raw);
        let probe_res = probe_media(path);
        let decode_res = decode_to_16k_mono(path, ContentMode::Video);
        let elapsed = started.elapsed();

        assert!(
            probe_res.is_err(),
            "adversarial path `{raw}` must not succeed in probe_media"
        );
        assert!(
            decode_res.is_err(),
            "adversarial path `{raw}` must not succeed in decode_to_16k_mono"
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "adversarial path `{raw}` stalled for {elapsed:?}"
        );
    }
}

#[test]
fn turkish_unicode_spaced_path_decodes_and_redacts_directory_in_probe() -> TestResult {
    let root = TempDir::new()?;
    let nested = root.path().join("Özel Kayıtlar — 2026").join("Şehir İçi");
    fs::create_dir_all(&nested)?;
    let wav_path = nested.join("Çalışma Şarkısı İğne Üçüncü.wav");
    write_pcm16_wav_at(&wav_path, 48_000, 1, 24_000, |f, _| {
        ((f as f32) * 2.0 * std::f32::consts::PI * 330.0 / 48_000.0).sin() * 0.45
    })?;

    let probe = probe_media(&wav_path)?;
    assert_eq!(probe.file_name, "Çalışma Şarkısı İğne Üçüncü.wav");
    assert!(!probe.file_name.contains("Özel Kayıtlar"));
    assert!(!probe.file_name.contains("Şehir İçi"));
    assert!(!probe.file_name.contains('\\'));
    assert!(!probe.file_name.contains('/'));
    assert!(!probe.decoder_backend.contains('\\'));
    assert!(!probe.decoder_backend.contains('/'));
    assert!(!probe.decoder_backend.contains(':'));

    let (chunk, dec_probe) = decode_to_16k_mono(&wav_path, ContentMode::Podcast)?;
    assert_eq!(dec_probe.file_name, "Çalışma Şarkısı İğne Üçüncü.wav");
    assert_eq!(chunk.sample_rate, SAMPLE_RATE_HZ);
    assert!(chunk.samples.len().abs_diff(8_000) <= 64);
    assert!(chunk.samples.iter().all(|s| s.is_finite()));

    let (tag, _) = detect_ffmpeg_source();
    assert!(matches!(
        tag,
        "bundled" | "system_path" | "symphonia_native"
    ));
    Ok(())
}

#[test]
fn resample_rejects_invalid_rates_and_upsample_oom_bombs() {
    for bad_rate in [0_u32, MAX_SOURCE_SAMPLE_RATE_HZ + 1, 1_000_000, u32::MAX] {
        assert!(
            matches!(
                resample_to_16k_mono(vec![0.1, -0.1, 0.2], bad_rate),
                Err(WhixpiError::AudioDecode(_))
            ),
            "expected AudioDecode error for sample rate {bad_rate}"
        );
    }

    // 1 Hz -> 16 kHz upsample of 20_000 samples estimates 320M samples (> 256M cap).
    assert!(matches!(
        resample_to_16k_mono(vec![0.0_f32; 20_000], 1),
        Err(WhixpiError::AudioDecode(_))
    ));
}

#[test]
fn downmix_handles_malformed_channel_counts_and_non_finite_extremes() {
    assert!(
        downmix_to_mono(&[0.5, -0.5], 0, ContentMode::Film)
            .0
            .is_empty()
    );
    assert!(channel_rms(&[0.5, -0.5], 0).is_empty());

    // 5.1 with NaN/Inf across all 6 channels in Film mode must yield finite zeros.
    let toxic_5_1 = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        10.0, // extreme out-of-range positive value should clamp to <= 1.0
        10.0,
        10.0,
        10.0,
        10.0,
        10.0,
    ];
    let (mono, _used_fc) = downmix_to_mono(&toxic_5_1, 6, ContentMode::Film);
    assert_eq!(mono.len(), 2);
    assert!(mono.iter().all(|s| s.is_finite()));
    assert_eq!(mono[0], 0.0);
    assert!(mono[1] <= 1.0 && mono[1] >= -1.0);

    // 7-channel and 16-channel arbitrary layouts with trailing partial frame.
    let ch7 = [0.7_f32, f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5];
    let (m7, fc7) = downmix_to_mono(&ch7, 7, ContentMode::Film);
    assert!(!fc7);
    assert_eq!(m7.len(), 1);
    assert!(m7[0].is_finite() && (m7[0] - 0.1).abs() < 1e-6);

    let ch16 = vec![0.32_f32; 35]; // 2 full frames + 3 trailing samples
    let (m16, fc16) = downmix_to_mono(&ch16, 16, ContentMode::Music);
    assert!(!fc16);
    assert_eq!(m16.len(), 2);
    assert!(m16.iter().all(|s| s.is_finite() && (s - 0.32).abs() < 1e-5));
}

#[test]
fn bug_repro_unc_path_rejected_syntactically_with_security_or_invalid_input_without_os_probe() {
    // Even before checking filesystem existence, UNC paths must be rejected as SecurityViolation
    // (or InvalidInput with explicit UNC rejection reason) rather than generic "does not exist"
    // after issuing an OS SMB lookup.
    let err = probe_media(Path::new(r"\\127.0.0.1\share\evil.wav"));
    let explicitly_rejected = match err {
        Err(WhixpiError::SecurityViolation(_)) => true,
        Err(WhixpiError::InvalidInput(ref m)) => m.to_ascii_lowercase().contains("unc"),
        _ => false,
    };
    assert!(
        explicitly_rejected,
        "expected explicit syntactic UNC rejection, got: {err:?}"
    );
}

#[test]
fn bug_repro_crafted_wav_max_channels_panics_symphonia_overflow() -> TestResult {
    let dir = TempDir::new()?;
    let bomb = dir.path().join("u16_max_channels_panic.wav");
    {
        let mut f = File::create(&bomb)?;
        f.write_all(b"RIFF")?;
        f.write_all(&64_u32.to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&16_u32.to_le_bytes())?;
        f.write_all(&1_u16.to_le_bytes())?; // PCM
        f.write_all(&u16::MAX.to_le_bytes())?; // num_channels = 65535 -> 65535 * 2 overflows u16
        f.write_all(&48_000_u32.to_le_bytes())?;
        f.write_all(&u32::MAX.to_le_bytes())?;
        f.write_all(&u16::MAX.to_le_bytes())?;
        f.write_all(&16_u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&28_u32.to_le_bytes())?;
        f.write_all(&[0x11_u8; 28])?;
        f.flush()?;
    }
    assert!(probe_media(&bomb).is_err());
    assert!(decode_to_16k_mono(&bomb, ContentMode::Video).is_err());
    Ok(())
}

#[test]
fn bug_repro_zero_byte_and_garbage_flac_accepted_by_probe_media() -> TestResult {
    let dir = TempDir::new()?;
    let empty_flac = dir.path().join("empty.flac");
    File::create(&empty_flac)?;
    assert!(
        probe_media(&empty_flac).is_err(),
        "0-byte .flac must fail probe_media, got: {:?}",
        probe_media(&empty_flac)
    );

    let garbage_flac = dir.path().join("garbage.flac");
    fs::write(&garbage_flac, deterministic_garbage(32_768, 0x1234_5678))?;
    assert!(
        probe_media(&garbage_flac).is_err(),
        "random-garbage .flac must fail probe_media, got: {:?}",
        probe_media(&garbage_flac)
    );
    Ok(())
}
