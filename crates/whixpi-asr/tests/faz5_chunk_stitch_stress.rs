//! Faz 5 integration and stress test suite for `whixpi-asr` chunk stitching.
//!
//! Covers:
//! - Multi-window overlapping stitching (2, 5, and 20 consecutive windows)
//! - Turkish alphabet (İ ı Ş Ğ Ç Ö Ü) and NFC/NFD boundary case-folding
//! - Mixed Turkish/English technical terms across boundaries
//! - Empty, silent-VAD, single-word, and identical repeated windows
//! - Missing (`None`), inverted (`end < start`), and non-finite timestamps (no panics)
//! - `plan_parakeet_windows` + `stitch_parakeet_windows` disjoint/overlapping contracts
//! - 3-hour (10,800s), 120-window, 20,000+ word stress test

use std::time::{Duration, Instant};

use whixpi_asr::onnx_parakeet::{
    AudioWindow, MAX_SEGMENT_SAMPLES, OVERLAP_SAMPLES, STEP_SAMPLES, WINDOW_SAMPLES,
    plan_parakeet_windows, stitch_parakeet_windows,
};
use whixpi_asr::stitcher::{ChunkWords, stitch_overlapping_chunks};
use whixpi_core::{SAMPLE_RATE_HZ, SpeechSegment, TimingStatus, WordRecord};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn mk_word(id: u32, text: &str, start: f64, end: f64) -> WordRecord {
    WordRecord::from_raw(id, text.to_string(), Some(start), Some(end), Some(0.93))
}

fn assert_id_and_chrono_invariants(words: &[WordRecord]) -> TestResult {
    let mut prev_start: Option<f64> = None;
    for (idx, w) in words.iter().enumerate() {
        let expected_id = u32::try_from(idx + 1)?;
        assert_eq!(w.id, expected_id, "word.id mismatch at index {idx}");
        assert_eq!(
            w.timing_status,
            TimingStatus::Timed,
            "unexpected timing_status at word #{expected_id} ('{}'): {:?}",
            w.word,
            w.timing_status
        );
        let s = w.start.ok_or("missing word start")?;
        let e = w.end.ok_or("missing word end")?;
        assert!(
            s.is_finite() && e.is_finite(),
            "non-finite timestamp at #{expected_id}"
        );
        assert!(e >= s, "inverted span at #{expected_id}: {s} > {e}");
        if let Some(ps) = prev_start {
            assert!(
                s >= ps,
                "chronological order violated at #{expected_id} ('{}'): {s} < {ps}",
                w.word
            );
        }
        prev_start = Some(s);
    }
    Ok(())
}

fn build_chained_chunks(
    window_count: usize,
    unique_per_window: usize,
    overlap_fn: impl Fn(usize) -> usize,
    start_time_sec: f64,
    step_sec: f64,
    word_dur_sec: f64,
    word_gap_sec: f64,
) -> (Vec<ChunkWords>, Vec<String>) {
    let mut stream_words: Vec<WordRecord> = Vec::new();
    let mut expected_texts: Vec<String> = Vec::new();
    let mut chunks: Vec<ChunkWords> = Vec::with_capacity(window_count);
    let mut t = start_time_sec;
    let mut seq = 0_usize;

    for w_idx in 0..window_count {
        let ov = if w_idx == 0 {
            0
        } else {
            overlap_fn(w_idx).min(stream_words.len())
        };
        let prefix: Vec<WordRecord> = if ov > 0 {
            stream_words[stream_words.len() - ov..].to_vec()
        } else {
            Vec::new()
        };

        let mut chunk_words: Vec<WordRecord> = Vec::with_capacity(ov + unique_per_window);
        for (k, prev_w) in prefix.iter().enumerate() {
            let mut copy = prev_w.clone();
            copy.id = u32::try_from(k + 1).unwrap_or(u32::MAX);
            chunk_words.push(copy);
        }

        let chunk_start_sec = chunk_words.first().and_then(|w| w.start).unwrap_or(t);

        for u in 0..unique_per_window {
            let token = format!("kelime_{w_idx}_{u}_{seq}");
            let s = t;
            let e = t + word_dur_sec;
            t += word_dur_sec + word_gap_sec;
            seq += 1;
            let id = u32::try_from(chunk_words.len() + 1).unwrap_or(u32::MAX);
            let rec = mk_word(id, &token, s, e);
            stream_words.push(rec.clone());
            expected_texts.push(token);
            chunk_words.push(rec);
        }

        // Advance slightly between windows so step spacing mirrors realistic ASR chunks.
        let _ = step_sec;
        chunks.push(ChunkWords {
            chunk_start_sec,
            words: chunk_words,
        });
    }

    (chunks, expected_texts)
}

#[test]
fn stitch_two_overlapping_chunks_deduplicates_boundary() -> TestResult {
    let (chunks, expected) = build_chained_chunks(2, 6, |_| 3, 0.0, 2.0, 0.25, 0.05);
    let merged = stitch_overlapping_chunks(&chunks, 12);
    let got: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    let exp_ref: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_eq!(got, exp_ref);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_five_overlapping_chunks_variable_overlaps() -> TestResult {
    let (chunks, expected) = build_chained_chunks(5, 8, |i| i, 0.0, 3.0, 0.22, 0.06);
    let merged = stitch_overlapping_chunks(&chunks, 16);
    let got: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    let exp_ref: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_eq!(got, exp_ref);
    assert_eq!(merged.len(), 40);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_twenty_overlapping_chunks_long_chain() -> TestResult {
    let (chunks, expected) = build_chained_chunks(20, 15, |i| 2 + (i % 5), 0.0, 28.0, 0.25, 0.07);
    let merged = stitch_overlapping_chunks(&chunks, 24);
    let got: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    let exp_ref: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_eq!(got, exp_ref);
    assert_eq!(merged.len(), 300);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_turkish_full_alphabet_nfc_and_nfd_boundaries() -> TestResult {
    // NFC vs NFD decomposed sequences and dotted/dotless I distinctions.
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            mk_word(1, "ÖĞRETMEN", 0.0, 0.4),
            mk_word(2, "ŞİRİN", 0.5, 0.9),
            mk_word(3, "ÇÖLDE", 1.0, 1.4),
            mk_word(4, "I\u{0307}STANBUL", 1.5, 2.0),
            mk_word(5, "c\u{0327}ag\u{0306}rı", 2.1, 2.6),
            mk_word(6, "s\u{0327}u\u{0308}krü", 2.7, 3.2),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 1.5,
        words: vec![
            mk_word(1, "istanbul", 1.5, 2.0),
            mk_word(2, "ÇAĞRI", 2.1, 2.6),
            mk_word(3, "Şükrü", 2.7, 3.2),
            mk_word(4, "IĞDIR", 3.3, 3.8),
            mk_word(5, "üzerinden", 3.9, 4.4),
        ],
    };
    let c3 = ChunkWords {
        chunk_start_sec: 3.3,
        words: vec![
            mk_word(1, "ığdır", 3.3, 3.8),
            mk_word(2, "ÜZERİNDEN", 3.9, 4.4),
            mk_word(3, "gecti.", 4.5, 5.0),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2, c3], 12);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "ÖĞRETMEN",
            "ŞİRİN",
            "ÇÖLDE",
            "I\u{0307}STANBUL",
            "c\u{0327}ag\u{0306}rı",
            "s\u{0327}u\u{0308}krü",
            "IĞDIR",
            "üzerinden",
            "gecti.",
        ]
    );
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_turkish_dotted_vs_dotless_i_do_not_falsely_merge() -> TestResult {
    // "ILIK" normalizes to "ılık", whereas "İLİK" normalizes to "ilik" — distinct words.
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![mk_word(1, "hava", 0.0, 0.3), mk_word(2, "ILIK", 0.4, 0.8)],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 0.85,
        words: vec![mk_word(1, "İLİK", 0.9, 1.3), mk_word(2, "oldu", 1.4, 1.8)],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2], 8);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["hava", "ILIK", "İLİK", "oldu"]);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_mixed_tr_en_technical_terms_across_boundaries() -> TestResult {
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            mk_word(1, "Yeni", 0.0, 0.3),
            mk_word(2, "Antigravity", 0.35, 0.9),
            mk_word(3, "sürümü", 0.95, 1.3),
            mk_word(4, "CUDA", 1.35, 1.7),
            mk_word(5, "ve", 1.75, 1.9),
            mk_word(6, "RTX", 1.95, 2.2),
            mk_word(7, "4060", 2.25, 2.6),
            mk_word(8, "Ti", 2.65, 2.9),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 1.35,
        words: vec![
            mk_word(1, "cuda,", 1.35, 1.7),
            mk_word(2, "ve", 1.75, 1.9),
            mk_word(3, "RTX", 1.95, 2.2),
            mk_word(4, "4060", 2.25, 2.6),
            mk_word(5, "Ti.", 2.65, 2.9),
            mk_word(6, "üzerinde", 2.95, 3.3),
            mk_word(7, "JSON-RPC", 3.35, 3.85),
        ],
    };
    let c3 = ChunkWords {
        chunk_start_sec: 2.95,
        words: vec![
            mk_word(1, "üzerinde", 2.95, 3.3),
            mk_word(2, "jsonrpc!", 3.35, 3.85),
            mk_word(3, "protokolüyle", 3.9, 4.5),
            mk_word(4, "çalışıyor.", 4.55, 5.1),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2, c3], 12);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "Yeni",
            "Antigravity",
            "sürümü",
            "CUDA",
            "ve",
            "RTX",
            "4060",
            "Ti",
            "üzerinde",
            "JSON-RPC",
            "protokolüyle",
            "çalışıyor.",
        ]
    );
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_empty_slice_and_all_empty_chunks() {
    assert!(stitch_overlapping_chunks(&[], 10).is_empty());

    let empty_chunks: Vec<ChunkWords> = (0..10)
        .map(|i| ChunkWords {
            chunk_start_sec: (i as f64) * 28.0,
            words: Vec::new(),
        })
        .collect();
    assert!(stitch_overlapping_chunks(&empty_chunks, 24).is_empty());
}

#[test]
fn stitch_interleaved_empty_and_silent_vad_windows() -> TestResult {
    let silent_plan = plan_parakeet_windows(16_000 * 120, 0, Some(&[]));
    assert!(silent_plan.is_empty());

    let chunks = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 5.0,
            words: vec![
                mk_word(1, "Sessizlikten", 5.0, 5.6),
                mk_word(2, "sonra", 5.65, 6.0),
                mk_word(3, "ilk", 6.05, 6.3),
            ],
        },
        ChunkWords {
            chunk_start_sec: 6.0,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 6.2,
            words: Vec::new(),
        },
        ChunkWords {
            chunk_start_sec: 5.6,
            words: vec![
                mk_word(1, "sonra", 5.65, 6.0),
                mk_word(2, "ilk", 6.05, 6.3),
                mk_word(3, "cümle", 6.35, 6.7),
            ],
        },
        ChunkWords {
            chunk_start_sec: 12.0,
            words: Vec::new(),
        },
    ];

    let merged = stitch_overlapping_chunks(&chunks, 12);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["Sessizlikten", "sonra", "ilk", "cümle"]);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_single_word_windows_overlapping_and_disjoint() -> TestResult {
    let dup = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![mk_word(1, "Merhaba", 0.0, 0.5)],
        },
        ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![mk_word(1, "merhaba.", 0.0, 0.5)],
        },
    ];
    let merged_dup = stitch_overlapping_chunks(&dup, 8);
    assert_eq!(merged_dup.len(), 1);
    assert_eq!(merged_dup[0].word, "Merhaba");
    assert_id_and_chrono_invariants(&merged_dup)?;

    let distinct = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![mk_word(1, "Başla", 0.0, 0.4)],
        },
        ChunkWords {
            chunk_start_sec: 1.0,
            words: vec![mk_word(1, "Bitir", 1.0, 1.4)],
        },
    ];
    let merged_dist = stitch_overlapping_chunks(&distinct, 8);
    let texts: Vec<&str> = merged_dist.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["Başla", "Bitir"]);
    assert_id_and_chrono_invariants(&merged_dist)?;
    Ok(())
}

#[test]
fn stitch_identical_repeated_windows_deduplicate_within_overlap_limit() -> TestResult {
    let base_words = vec![
        mk_word(1, "Teşekkür", 10.0, 10.4),
        mk_word(2, "ederim", 10.45, 10.8),
        mk_word(3, "abone", 10.85, 11.2),
        mk_word(4, "olmayı", 11.25, 11.6),
        mk_word(5, "unutmayın.", 11.65, 12.1),
    ];
    let chunks: Vec<ChunkWords> = (0..5)
        .map(|_| ChunkWords {
            chunk_start_sec: 10.0,
            words: base_words.clone(),
        })
        .collect();

    let merged = stitch_overlapping_chunks(&chunks, 12);
    assert_eq!(merged.len(), 5);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_identical_repeated_window_longer_than_max_overlap_is_bounded() -> TestResult {
    let max_overlap = 8_usize;
    let window_len = 20_usize;
    let words: Vec<WordRecord> = (0..window_len)
        .map(|i| {
            let s = (i as f64) * 0.3;
            mk_word(
                u32::try_from(i + 1).unwrap_or(u32::MAX),
                &format!("tekrar{i}"),
                s,
                s + 0.25,
            )
        })
        .collect();

    let chunks = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: words.clone(),
        },
        ChunkWords {
            chunk_start_sec: 0.0,
            words,
        },
    ];

    let merged = stitch_overlapping_chunks(&chunks, max_overlap);
    // Because the tail (`tekrar12..19`) and head (`tekrar0..7`) do not overlap within `max_overlap`,
    // the stitcher safely preserves all 40 words without panicking or dropping real speech.
    assert_eq!(merged.len(), window_len * 2);
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
    }
    Ok(())
}

#[test]
fn stitch_missing_timestamps_none_never_fabricates_or_panics() -> TestResult {
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            WordRecord::from_raw(1, "Başlık".to_string(), None, Some(0.5), Some(0.7)),
            WordRecord::from_raw(2, "ortada".to_string(), Some(0.6), None, Some(0.8)),
            WordRecord::from_raw(3, "sınırda".to_string(), None, None, None),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 0.6,
        words: vec![
            WordRecord::from_raw(1, "sınırda".to_string(), None, None, None),
            WordRecord::from_raw(2, "devam".to_string(), Some(1.0), Some(1.4), Some(0.9)),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2], 8);
    assert_eq!(merged.len(), 4);
    assert_eq!(merged[0].id, 1);
    assert_eq!(merged[0].timing_status, TimingStatus::MissingStart);
    assert!(merged[0].start.is_none());
    assert_eq!(merged[1].id, 2);
    assert_eq!(merged[1].timing_status, TimingStatus::MissingEnd);
    assert!(merged[1].end.is_none());
    assert_eq!(merged[2].id, 3);
    assert_eq!(merged[2].timing_status, TimingStatus::MissingBoth);
    assert!(merged[2].start.is_none() && merged[2].end.is_none());
    assert_eq!(merged[3].id, 4);
    assert_eq!(merged[3].timing_status, TimingStatus::Timed);
    Ok(())
}

#[test]
fn stitch_inverted_and_non_finite_timestamps_flagged_invalid() -> TestResult {
    let raw_inverted = WordRecord::from_raw(1, "ters".to_string(), Some(5.0), Some(4.2), Some(0.5));
    let raw_nan = WordRecord::from_raw(2, "nan".to_string(), Some(f64::NAN), Some(1.0), Some(0.5));
    let raw_inf = WordRecord::from_raw(
        3,
        "inf".to_string(),
        Some(1.0),
        Some(f64::INFINITY),
        Some(0.5),
    );
    let raw_neg = WordRecord::from_raw(4, "neg".to_string(), Some(-1.5), Some(0.2), Some(0.5));
    // Construct a struct with `Timed` status manually to verify finalize_stitched_words catches it.
    let manually_corrupted = WordRecord {
        id: 5,
        word: "bozuk_timed".to_string(),
        start: Some(9.0),
        end: Some(8.5),
        alignment_score: Some(0.5),
        timing_status: TimingStatus::Timed,
    };

    let chunks = vec![ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![raw_inverted, raw_nan, raw_inf, raw_neg, manually_corrupted],
    }];

    let merged = stitch_overlapping_chunks(&chunks, 8);
    assert_eq!(merged.len(), 5);
    for (idx, w) in merged.iter().enumerate() {
        assert_eq!(w.id, u32::try_from(idx + 1)?);
        assert_eq!(
            w.timing_status,
            TimingStatus::InvalidTiming,
            "expected InvalidTiming for '{}'",
            w.word
        );
    }
    Ok(())
}

#[test]
fn stitch_parakeet_windows_disjoint_vad_keeps_repeated_phrases() -> TestResult {
    let sr = usize::try_from(SAMPLE_RATE_HZ)?;
    let w1 = AudioWindow {
        start_sample: 0,
        end_sample: 4 * sr,
    };
    let w2 = AudioWindow {
        start_sample: 10 * sr,
        end_sample: 14 * sr,
    };
    let r1 = vec![mk_word(1, "Evet", 0.5, 0.9), mk_word(2, "tamam", 1.0, 1.4)];
    let r2 = vec![
        mk_word(1, "Evet", 10.5, 10.9),
        mk_word(2, "tamam", 11.0, 11.4),
    ];

    let merged = stitch_parakeet_windows(&[(w1, r1), (w2, r2)], 0.0, 24);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(texts, vec!["Evet", "tamam", "Evet", "tamam"]);
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stitch_parakeet_windows_overlapping_merges_cleanly() -> TestResult {
    let sr = usize::try_from(SAMPLE_RATE_HZ)?;
    let w1 = AudioWindow {
        start_sample: 0,
        end_sample: 30 * sr,
    };
    let w2 = AudioWindow {
        start_sample: 28 * sr,
        end_sample: 58 * sr,
    };
    let r1 = vec![
        mk_word(1, "giriş", 1.0, 1.4),
        mk_word(2, "ve", 28.1, 28.3),
        mk_word(3, "ikinci", 28.4, 28.9),
        mk_word(4, "bölüm", 29.0, 29.5),
    ];
    let r2 = vec![
        mk_word(1, "ve", 28.1, 28.3),
        mk_word(2, "ikinci", 28.4, 28.9),
        mk_word(3, "bölüm", 29.0, 29.5),
        mk_word(4, "başladı.", 29.6, 30.2),
        mk_word(5, "harika", 31.0, 31.5),
    ];

    let merged = stitch_parakeet_windows(&[(w1, r1), (w2, r2)], 0.0, 24);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec!["giriş", "ve", "ikinci", "bölüm", "başladı.", "harika"]
    );
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn plan_parakeet_windows_covers_raw_and_long_vad_segments() -> TestResult {
    let sr = usize::try_from(SAMPLE_RATE_HZ)?;
    assert!(plan_parakeet_windows(0, 0, None).is_empty());

    let raw_90s = plan_parakeet_windows(90 * sr, 0, None);
    assert_eq!(raw_90s.len(), 4);
    assert_eq!(raw_90s[0].start_sample, 0);
    assert_eq!(raw_90s[0].end_sample, WINDOW_SAMPLES);
    assert_eq!(raw_90s[1].start_sample, STEP_SAMPLES);
    assert_eq!(
        raw_90s[0].end_sample - raw_90s[1].start_sample,
        OVERLAP_SAMPLES
    );
    assert_eq!(raw_90s.last().map(|w| w.end_sample), Some(90 * sr));

    let seg = SpeechSegment {
        start_sample: 5 * u64::from(SAMPLE_RATE_HZ),
        end_sample: 50 * u64::from(SAMPLE_RATE_HZ),
        avg_speech_prob: 0.92,
    };
    let vad_wins = plan_parakeet_windows(60 * sr, 0, Some(&[seg]));
    assert!(vad_wins.len() >= 2);
    for w in &vad_wins {
        assert!(w.len() <= MAX_SEGMENT_SAMPLES);
    }
    assert_eq!(vad_wins.first().map(|w| w.start_sample), Some(5 * sr));
    assert_eq!(vad_wins.last().map(|w| w.end_sample), Some(50 * sr));
    Ok(())
}

#[test]
fn stitch_zero_and_one_max_overlap_clamped_safely() -> TestResult {
    let dup = vec![
        ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![mk_word(1, "ilk", 0.0, 0.3), mk_word(2, "kelime", 0.4, 0.8)],
        },
        ChunkWords {
            chunk_start_sec: 0.4,
            words: vec![mk_word(1, "kelime", 0.4, 0.8), mk_word(2, "son", 0.9, 1.3)],
        },
    ];
    // max_overlap_words = 0 clamps internally to 1, still deduping the single overlapping word.
    let m0 = stitch_overlapping_chunks(&dup, 0);
    let m1 = stitch_overlapping_chunks(&dup, 1);
    let t0: Vec<&str> = m0.iter().map(|w| w.word.as_str()).collect();
    let t1: Vec<&str> = m1.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(t0, vec!["ilk", "kelime", "son"]);
    assert_eq!(t1, vec!["ilk", "kelime", "son"]);
    assert_id_and_chrono_invariants(&m0)?;
    assert_id_and_chrono_invariants(&m1)?;
    Ok(())
}

#[test]
fn stitch_smith_waterman_ignores_far_repeated_phrase_and_handles_jitter() -> TestResult {
    let c1 = ChunkWords {
        chunk_start_sec: 0.0,
        words: vec![
            mk_word(1, "örnek", 20.0, 20.4),
            mk_word(2, "Whisper.cpp", 20.45, 21.0),
            mk_word(3, "motoru", 21.05, 21.45),
            mk_word(4, "çalıştı", 21.5, 21.95),
        ],
    };
    let c2 = ChunkWords {
        chunk_start_sec: 20.45,
        words: vec![
            mk_word(1, "Whisper.cpp", 20.45, 21.0),
            mk_word(2, "eee", 21.01, 21.04),
            mk_word(3, "motoru", 21.05, 21.45),
            mk_word(4, "çalıştı.", 21.5, 21.95),
            mk_word(5, "sonra", 22.0, 22.35),
            mk_word(6, "bitirdik", 22.4, 22.9),
        ],
    };

    let merged = stitch_overlapping_chunks(&[c1, c2], 12);
    let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
    assert_eq!(
        texts,
        vec![
            "örnek",
            "Whisper.cpp",
            "motoru",
            "çalıştı",
            "sonra",
            "bitirdik"
        ]
    );
    assert_id_and_chrono_invariants(&merged)?;
    Ok(())
}

#[test]
fn stress_three_hours_120_windows_20k_plus_words() -> TestResult {
    // 3 hours = 10,800 seconds across 120 windows (90s stride, ~175 unique words/window = 21,000 words)
    let window_count = 120_usize;
    let unique_per_window = 175_usize;
    let overlap_words = 6_usize;
    let total_duration_sec = 10_800.0_f64;
    let total_unique = window_count * unique_per_window;
    let slot_sec = total_duration_sec / (total_unique as f64);
    let word_dur_sec = slot_sec * 0.72;
    let word_gap_sec = slot_sec * 0.28;

    let vocab = [
        "İstanbul",
        "çağrı",
        "Şişli'de",
        "öğretmen",
        "güneş",
        "ışığı",
        "Antigravity",
        "CUDA",
        "RTX",
        "4060",
        "Ti",
        "JSON-RPC",
        "çözüm",
        "üretildi",
        "örnek",
        "konuşma",
    ];

    let mut chunks: Vec<ChunkWords> = Vec::with_capacity(window_count);
    let mut prev_tail: Vec<WordRecord> = Vec::new();
    let mut expected_count = 0_usize;
    let mut seq = 0_usize;

    for w_idx in 0..window_count {
        let mut words: Vec<WordRecord> = Vec::with_capacity(prev_tail.len() + unique_per_window);
        for (k, tw) in prev_tail.iter().enumerate() {
            let mut copy = tw.clone();
            copy.id = u32::try_from(k + 1)?;
            words.push(copy);
        }

        let chunk_start_sec = words
            .first()
            .and_then(|w| w.start)
            .unwrap_or((seq as f64) * slot_sec);

        for _u in 0..unique_per_window {
            let s = (seq as f64) * slot_sec;
            let e = s + word_dur_sec;
            let base = vocab[seq % vocab.len()];
            let token = format!("{base}_{seq}");
            let id = u32::try_from(words.len() + 1)?;
            words.push(mk_word(id, &token, s, e));
            seq += 1;
            expected_count += 1;
        }
        let _ = w_idx;

        // Preserve exact overlap tail for the next window to simulate overlapping ASR frames.
        let tail_start = words.len().saturating_sub(overlap_words);
        prev_tail = words[tail_start..].to_vec();
        let _ = word_gap_sec;
        chunks.push(ChunkWords {
            chunk_start_sec,
            words,
        });
    }

    assert_eq!(expected_count, 21_000);

    let t0 = Instant::now();
    let merged = stitch_overlapping_chunks(&chunks, 24);
    let elapsed = t0.elapsed();

    assert_eq!(
        merged.len(),
        expected_count,
        "expected exactly {expected_count} stitched words across 120 windows, got {}",
        merged.len()
    );
    assert_id_and_chrono_invariants(&merged)?;

    let last_end = merged
        .last()
        .and_then(|w| w.end)
        .ok_or("missing last word end")?;
    assert!(
        last_end > 10_790.0 && last_end <= total_duration_sec + 1.0,
        "expected 3-hour span end near 10,800s, got {last_end}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "120-window stitch exceeded 10s budget: {:?}",
        elapsed
    );

    // Ensure non-trivial Turkish & English technical content survived unchanged.
    assert!(merged.iter().any(|w| w.word.starts_with("İstanbul_")));
    assert!(merged.iter().any(|w| w.word.starts_with("JSON-RPC_")));
    Ok(())
}
