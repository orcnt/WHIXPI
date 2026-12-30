//! Integration contract test suite for `whixpi-asr`.
//!
//! Covers pure-Rust NeMo 128-bin log-mel extraction, overlapping Turkish/English
//! chunk stitching, SentencePiece vocab parsing and token-to-word decoding, and
//! fail-closed `GgmlSubprocessEngine` + Whisper JSON parsing contracts.

use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use whixpi_asr::mel::{HOP_LEN, MEL_SAMPLE_RATE_HZ, N_MELS, nemo_log_mel_128};
use whixpi_asr::onnx_parakeet::{decode_tokens_with_vocab, parse_sentencepiece_vocab};
use whixpi_asr::stitcher::{ChunkWords, stitch_overlapping_chunks};
use whixpi_asr::subprocess_runner::{
    GgmlSubprocessConfig, GgmlSubprocessEngine, parse_whisper_cli_json,
};
use whixpi_core::{TimingStatus, WhixpiError, WordRecord};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFixtureFile {
    path: PathBuf,
}

impl TempFixtureFile {
    fn create(label: &str, bytes: &[u8]) -> std::io::Result<Self> {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "whixpi_asr_contract_{}_{}_{}.tmp",
            std::process::id(),
            seq,
            label
        ));
        std::fs::write(&path, bytes)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFixtureFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn synthetic_speech_like(duration_sec: f64) -> Vec<f32> {
    let n = (MEL_SAMPLE_RATE_HZ * duration_sec).round() as usize;
    (0..n)
        .map(|i| {
            let t = (i as f64) / MEL_SAMPLE_RATE_HZ;
            let f1 = (2.0 * PI * 220.0 * t).sin();
            let f2 = 0.5 * (2.0 * PI * 880.0 * t).sin();
            let f3 = 0.25 * (2.0 * PI * 2_100.0 * t).sin();
            let env = 0.5 + 0.5 * (2.0 * PI * 3.0 * t).sin();
            ((f1 + f2 + f3) * env * 0.25) as f32
        })
        .collect()
}

fn timed_word(id: u32, text: &str, start: f64, end: f64) -> WordRecord {
    WordRecord::from_raw(id, text.to_string(), Some(start), Some(end), Some(0.92))
}

#[test]
fn mel_shape_and_finiteness_across_durations() -> TestResult {
    let cases = [(0.1_f64, 1_600_usize), (1.0, 16_000), (5.0, 80_000)];
    for (duration_sec, expected_samples) in cases {
        let samples = synthetic_speech_like(duration_sec);
        assert_eq!(samples.len(), expected_samples);
        let expected_frames = 1 + samples.len() / HOP_LEN;

        let (mel, num_frames) = nemo_log_mel_128(&samples);
        assert_eq!(num_frames, expected_frames);
        assert_eq!(mel.len(), N_MELS * num_frames);
        assert!(mel.iter().all(|v| v.is_finite()));
        assert!(
            mel.iter().any(|&v| v.abs() > 0.1),
            "expected non-trivial normalized energy for {duration_sec}s signal"
        );
    }
    Ok(())
}

#[test]
fn mel_silence_and_dc_are_finite_and_bounded() -> TestResult {
    let silence = vec![0.0_f32; 16_000];
    let (sil_mel, sil_frames) = nemo_log_mel_128(&silence);
    assert_eq!(sil_frames, 1 + silence.len() / HOP_LEN);
    assert_eq!(sil_mel.len(), N_MELS * sil_frames);
    assert!(sil_mel.iter().all(|v| v.is_finite() && v.abs() < 1e-5));

    let dc = vec![0.25_f32; 1_600];
    let (dc_mel, dc_frames) = nemo_log_mel_128(&dc);
    assert_eq!(dc_frames, 1 + dc.len() / HOP_LEN);
    assert_eq!(dc_mel.len(), N_MELS * dc_frames);
    assert!(dc_mel.iter().all(|v| v.is_finite()));
    Ok(())
}

#[test]
fn mel_clipped_plus_minus_one_rails_stay_finite() -> TestResult {
    let mut clipped = Vec::with_capacity(8_000);
    for i in 0..8_000_usize {
        let val = if (i / 16) % 2 == 0 { 1.0_f32 } else { -1.0_f32 };
        clipped.push(val);
    }
    let (mel, num_frames) = nemo_log_mel_128(&clipped);
    assert_eq!(num_frames, 51);
    assert_eq!(mel.len(), N_MELS * 51);
    assert!(mel.iter().all(|v| v.is_finite()));
    assert!(mel.iter().any(|&v| v.abs() > 0.1));

    let steady_pos = vec![1.0_f32; 1_600];
    let (pos_mel, pos_frames) = nemo_log_mel_128(&steady_pos);
    assert_eq!(pos_frames, 11);
    assert_eq!(pos_mel.len(), N_MELS * 11);
    assert!(pos_mel.iter().all(|v| v.is_finite()));

    let steady_neg = vec![-1.0_f32; 1_600];
    let (neg_mel, neg_frames) = nemo_log_mel_128(&steady_neg);
    assert_eq!(neg_frames, 11);
    assert_eq!(neg_mel.len(), N_MELS * 11);
    assert!(neg_mel.iter().all(|v| v.is_finite()));
    Ok(())
}

#[test]
fn mel_sanitizes_nan_and_inf_without_poisoning_output() -> TestResult {
    let mut mixed = synthetic_speech_like(1.0);
    if let Some(first) = mixed.first_mut() {
        *first = f32::NAN;
    }
    if let Some(mid_a) = mixed.get_mut(4_000) {
        *mid_a = f32::INFINITY;
    }
    if let Some(mid_b) = mixed.get_mut(8_000) {
        *mid_b = f32::NEG_INFINITY;
    }
    if let Some(last) = mixed.last_mut() {
        *last = f32::NAN;
    }
    let (mel, num_frames) = nemo_log_mel_128(&mixed);
    assert_eq!(num_frames, 101);
    assert_eq!(mel.len(), N_MELS * 101);
    assert!(mel.iter().all(|v| v.is_finite()));

    let all_bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY].repeat(1_067);
    let (bad_mel, bad_frames) = nemo_log_mel_128(&all_bad);
    assert_eq!(bad_frames, 1 + all_bad.len() / HOP_LEN);
    assert_eq!(bad_mel.len(), N_MELS * bad_frames);
    assert!(bad_mel.iter().all(|v| v.is_finite()));
    Ok(())
}

#[test]
fn mel_empty_and_hop_boundary_lengths() -> TestResult {
    let (empty, empty_frames) = nemo_log_mel_128(&[]);
    assert!(empty.is_empty());
    assert_eq!(empty_frames, 0);

    for (len, expected_frames) in [
        (1_usize, 1_usize),
        (HOP_LEN - 1, 1),
        (HOP_LEN, 2),
        (HOP_LEN + 1, 2),
    ] {
        let sig = vec![0.1_f32; len];
        let (mel, num_frames) = nemo_log_mel_128(&sig);
        assert_eq!(num_frames, expected_frames);
        assert_eq!(mel.len(), N_MELS * expected_frames);
        assert!(mel.iter().all(|v| v.is_finite()));
    }
    Ok(())
}

#[test]
fn stitch_three_overlapping_chunks_with_turkish_boundaries() -> TestResult {
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            timed_word(1, "Şirket", 0.0, 0.45),
            timed_word(2, "İstanbul'da", 0.5, 1.15),
            timed_word(3, "güneş", 1.2, 1.55),
            timed_word(4, "ışığı", 1.6, 2.0),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 1.15,
        words: vec![
            timed_word(1, "güneş", 1.2, 1.55),
            timed_word(2, "Işığı,", 1.6, 2.0),
            timed_word(3, "özel", 2.1, 2.45),
            timed_word(4, "çağrıları", 2.5, 3.1),
            timed_word(5, "Şişli'de", 3.15, 3.7),
        ],
    };
    let c3 = ChunkWords {
        chunk_start_sec: 2.45,
        words: vec![
            timed_word(1, "çağrıları", 2.5, 3.1),
            timed_word(2, "Şişlide", 3.15, 3.7),
            timed_word(3, "ÖÇüğıŞ", 3.8, 4.35),
            timed_word(4, "tamamladı.", 4.4, 5.0),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2, c3], 8);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "Şirket",
            "İstanbul'da",
            "güneş",
            "ışığı",
            "özel",
            "çağrıları",
            "Şişli'de",
            "ÖÇüğıŞ",
            "tamamladı."
        ]
    );

    let mut prev_start = 0.0_f64;
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
        assert_eq!(w.timing_status, TimingStatus::Timed);
        let s = w.start.ok_or("missing word start")?;
        let e = w.end.ok_or("missing word end")?;
        assert!(s >= prev_start && e >= s);
        prev_start = s;
    }
    Ok(())
}

#[test]
fn stitch_handles_empty_chunks_and_empty_slice() -> TestResult {
    let none = stitch_overlapping_chunks(&[], 6);
    assert!(none.is_empty());

    let empty_only = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 10.0,
            words: Vec::new(),
        },
    ];
    assert!(stitch_overlapping_chunks(&empty_only, 6).is_empty());

    let sparse = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 1.0,
            words: vec![
                timed_word(1, "Çiçek", 1.0, 1.4),
                timed_word(2, "yağmurda", 1.5, 2.0),
            ],
        },
        ChunkWords {
            chunk_start_sec: 1.8,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 1.5,
            words: vec![
                timed_word(1, "yağmurda", 1.5, 2.0),
                timed_word(2, "büyüdü.", 2.1, 2.6),
            ],
        },
    ];

    let merged = stitch_overlapping_chunks(&sparse, 6);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["Çiçek", "yağmurda", "büyüdü."]);
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
    }
    Ok(())
}

#[test]
fn stitch_zero_overlap_and_zero_window_preserve_all_words() -> TestResult {
    let chunks = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                timed_word(1, "Birinci", 0.0, 0.4),
                timed_word(2, "kesit", 0.5, 0.9),
            ],
        },
        ChunkWords {
            chunk_start_sec: 1.0,
            words: vec![
                timed_word(1, "ikinci", 1.0, 1.4),
                timed_word(2, "kesit", 1.5, 1.9),
            ],
        },
        ChunkWords {
            chunk_start_sec: 2.0,
            words: vec![
                timed_word(1, "üçüncü", 2.0, 2.4),
                timed_word(2, "bölüm", 2.5, 2.9),
            ],
        },
    ];

    // `max_overlap_words = 0` must remain safe (internally clamped to 1) and keep disjoint words.
    let merged = stitch_overlapping_chunks(&chunks, 0);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec!["Birinci", "kesit", "ikinci", "kesit", "üçüncü", "bölüm"]
    );

    let mut prev_start = 0.0_f64;
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
        let s = w.start.ok_or("missing word start")?;
        let e = w.end.ok_or("missing word end")?;
        assert!(s >= prev_start && e >= s);
        prev_start = s;
    }
    Ok(())
}

#[test]
fn stitch_smith_waterman_fallback_aligns_jittered_overlap() -> TestResult {
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            timed_word(1, "Bugün", 0.0, 0.3),
            timed_word(2, "Claude", 0.35, 0.7),
            timed_word(3, "Desktop", 0.75, 1.2),
            timed_word(4, "arayüzünü", 1.25, 1.8),
            timed_word(5, "inceliyoruz", 1.85, 2.4),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 0.7,
        words: vec![
            timed_word(1, "Desktop", 0.75, 1.2),
            timed_word(2, "hmm", 1.21, 1.24),
            timed_word(3, "arayüzünü", 1.25, 1.8),
            timed_word(4, "inceliyoruz", 1.85, 2.4),
            timed_word(5, "şimdi.", 2.45, 2.9),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2], 10);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "Bugün",
            "Claude",
            "Desktop",
            "arayüzünü",
            "inceliyoruz",
            "şimdi."
        ]
    );
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
    }
    Ok(())
}

#[test]
fn stitch_preserves_untimed_and_flags_invalid_timing() -> TestResult {
    let bad_word = WordRecord::from_raw(1, "bozuk".to_string(), Some(2.0), Some(1.5), Some(0.5));
    let untimed = WordRecord::from_raw(2, "zamansız".to_string(), None, None, None);
    let chunks = vec![ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![bad_word, untimed],
    }];

    let merged = stitch_overlapping_chunks(&chunks, 4);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].id, 1);
    assert_eq!(merged[0].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(merged[1].id, 2);
    assert_eq!(merged[1].timing_status, TimingStatus::MissingBoth);
    assert!(merged[1].start.is_none() && merged[1].end.is_none());
    Ok(())
}

#[test]
fn vocab_parser_handles_crlf_sparse_ids_and_fallback_lines() -> TestResult {
    let content = "<blk> 0\r\n\r\n\u{2581}Şirket 2\r\n\u{2581}çağrı 5\r\n<pad> 6\r\n";
    let vocab = parse_sentencepiece_vocab(content);
    assert_eq!(vocab.len(), 7);
    assert_eq!(vocab[0], "<blk>");
    assert_eq!(vocab[1], "");
    assert_eq!(vocab[2], "\u{2581}Şirket");
    assert_eq!(vocab[3], "");
    assert_eq!(vocab[4], "");
    assert_eq!(vocab[5], "\u{2581}çağrı");
    assert_eq!(vocab[6], "<pad>");

    let fallback = parse_sentencepiece_vocab("<blank>\n\u{2581}özgür\n");
    assert_eq!(fallback, vec!["<blank>", "\u{2581}özgür"]);
    Ok(())
}

#[test]
fn decode_tokens_skips_blank_pad_empty_and_out_of_bounds() -> TestResult {
    let vocab_txt = "<blk> 0\n<blank> 1\n<pad> 2\n\u{2581}Merhaba 4\n\u{2581}dünya 5\n";
    let vocab = parse_sentencepiece_vocab(vocab_txt);

    let tokens = [
        (0, 0.0, 0.08),
        (1, 0.08, 0.16),
        (2, 0.16, 0.24),
        (3, 0.24, 0.32),
        (4, 0.32, 0.72),
        (0, 0.72, 0.80),
        (2, 0.80, 0.88),
        (99, 0.88, 0.96),
        (5, 0.96, 1.44),
        (1, 1.44, 1.52),
    ];

    let words = decode_tokens_with_vocab(&vocab, &tokens, 0.0);
    assert_eq!(words.len(), 2);
    assert_eq!(words[0].id, 1);
    assert_eq!(words[0].word, "Merhaba");
    assert_eq!(words[0].start, Some(0.32));
    assert_eq!(words[0].end, Some(0.72));
    assert_eq!(words[1].id, 2);
    assert_eq!(words[1].word, "dünya");
    assert_eq!(words[1].start, Some(0.96));
    assert_eq!(words[1].end, Some(1.44));
    Ok(())
}

#[test]
fn decode_tokens_reconstructs_turkish_words_with_chunk_offset() -> TestResult {
    let vocab_txt = concat!(
        "<blk> 0\n",
        "\u{2581}Şğ 1\n",
        "üıÖÇ 2\n",
        "\u{2581}İstanbul 3\n",
        " Claude 4\n",
        "\u{2581}çağ 5\n",
        "rısı 6\n",
    );
    let vocab = parse_sentencepiece_vocab(vocab_txt);
    let offset = 12.5_f64;

    let tokens = [
        (1, 0.0, 0.16),
        (2, 0.16, 0.40),
        (0, 0.40, 0.48),
        (3, 0.48, 1.04),
        (4, 1.12, 1.60),
        (5, 1.68, 1.92),
        (6, 1.92, 2.32),
    ];

    let words = decode_tokens_with_vocab(&vocab, &tokens, offset);
    let texts: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["ŞğüıÖÇ", "İstanbul", "Claude", "çağrısı"]);

    let expected_bounds = [(12.5, 12.9), (12.98, 13.54), (13.62, 14.1), (14.18, 14.82)];
    for (idx, (w, (exp_s, exp_e))) in words.iter().zip(expected_bounds).enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
        assert_eq!(w.timing_status, TimingStatus::Timed);
        let s = w.start.ok_or("missing offset start")?;
        let e = w.end.ok_or("missing offset end")?;
        assert!((s - exp_s).abs() < 1e-6, "start mismatch: {s} vs {exp_s}");
        assert!((e - exp_e).abs() < 1e-6, "end mismatch: {e} vs {exp_e}");
    }
    Ok(())
}

#[test]
fn decode_tokens_empty_and_non_finite_timestamps() -> TestResult {
    let vocab = parse_sentencepiece_vocab("<blk> 0\n\u{2581}örnek 1\n");
    assert!(decode_tokens_with_vocab(&vocab, &[], 5.0).is_empty());

    let bad_ts = decode_tokens_with_vocab(&vocab, &[(1, f64::NAN, f64::INFINITY)], 3.0);
    assert_eq!(bad_ts.len(), 1);
    assert_eq!(bad_ts[0].word, "örnek");
    assert_eq!(bad_ts[0].timing_status, TimingStatus::InvalidTiming);
    assert!(bad_ts[0].start.is_none() && bad_ts[0].end.is_none());
    Ok(())
}

#[test]
fn ggml_subprocess_rejects_missing_binary_and_model_without_panic() -> TestResult {
    let existing_model = TempFixtureFile::create("fake_model", b"ggml")?;
    let existing_runner = TempFixtureFile::create("fake_runner", b"mz")?;
    let missing_runner =
        std::env::temp_dir().join(format!("whixpi_missing_runner_{}.exe", std::process::id()));
    let missing_model =
        std::env::temp_dir().join(format!("whixpi_missing_model_{}.bin", std::process::id()));

    let err_missing_bin = GgmlSubprocessEngine::new(GgmlSubprocessConfig {
        runner_exe: missing_runner.clone(),
        model_path: existing_model.path().to_path_buf(),
        use_gpu: true,
        threads: 4,
    });
    assert!(matches!(
        err_missing_bin,
        Err(WhixpiError::ModelNotFound(_))
    ));

    let err_missing_model = GgmlSubprocessEngine::new(GgmlSubprocessConfig {
        runner_exe: existing_runner.path().to_path_buf(),
        model_path: missing_model.clone(),
        use_gpu: false,
        threads: 2,
    });
    assert!(matches!(
        err_missing_model,
        Err(WhixpiError::ModelNotFound(_))
    ));

    let err_missing_both = GgmlSubprocessEngine::new(GgmlSubprocessConfig {
        runner_exe: missing_runner,
        model_path: missing_model,
        use_gpu: true,
        threads: 1,
    });
    assert!(matches!(
        err_missing_both,
        Err(WhixpiError::ModelNotFound(_))
    ));
    Ok(())
}

#[test]
fn whisper_json_parser_handles_control_tokens_untimed_and_invalid_json() -> TestResult {
    let sample = r#"{
        "transcription": [
            {
                "text": "Çağrılar İzmir'de",
                "tokens": [
                    {"text": "[_BEG_]", "offsets": {"from": 0, "to": 0}, "p": 1.0},
                    {"text": " Çağ", "offsets": {"from": 100, "to": 250}, "p": 0.9},
                    {"text": "rılar", "offsets": {"from": 250, "to": 600}, "p": 0.7},
                    {"text": "[_TT_30]", "offsets": {"from": 600, "to": 600}, "p": 1.0},
                    {"text": " İzmir'de", "offsets": {"from": 700, "to": 1200}, "p": 0.95}
                ]
            },
            {
                "text": "zamansız sözcük",
                "offsets": {"from": 1500, "to": 2200}
            }
        ]
    }"#;

    let out = parse_whisper_cli_json(sample, 10.0)?;
    assert_eq!(out.words.len(), 4);
    assert_eq!(out.words[0].word, "Çağrılar");
    assert_eq!(out.words[0].start, Some(10.1));
    assert_eq!(out.words[0].end, Some(10.6));
    assert_eq!(out.words[0].alignment_score, Some(0.8));
    assert_eq!(out.words[1].word, "İzmir'de");
    assert_eq!(out.words[1].start, Some(10.7));
    assert_eq!(out.words[1].end, Some(11.2));
    assert_eq!(out.words[2].word, "zamansız");
    assert_eq!(out.words[2].timing_status, TimingStatus::MissingBoth);
    assert!(out.words[2].start.is_none() && out.words[2].end.is_none());
    assert_eq!(out.words[3].word, "sözcük");
    assert_eq!(out.words[3].timing_status, TimingStatus::MissingBoth);

    let invalid = parse_whisper_cli_json("{not valid json", 0.0);
    assert!(matches!(invalid, Err(WhixpiError::Serialization(_))));
    Ok(())
}
