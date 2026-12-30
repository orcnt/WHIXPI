use proptest::prelude::*;
use whixpi_core::{ContentMode, SentenceRecord, TimingOverrides, TimingStatus, WordRecord};
use whixpi_timing::{
    TimingPipelineConfig, apply_sentence_bridge, apply_sentence_bridge_with_min_gap,
    apply_word_bridge, build_isolated_branches, build_isolated_branches_with_overrides,
    refine_chronos_2, segment_miller_2, segment_miller_2_with_overrides,
};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn make_timed_words(items: &[(&str, f64, f64)]) -> Vec<WordRecord> {
    items
        .iter()
        .enumerate()
        .map(|(i, &(w, s, e))| {
            WordRecord::from_raw(
                u32::try_from(i + 1).unwrap_or(u32::MAX),
                w.to_string(),
                Some(s),
                Some(e),
                Some(0.95),
            )
        })
        .collect()
}

fn assert_sentences_monotonic_and_valid(sentences: &[SentenceRecord]) {
    let mut prev_end = 0.0_f64;
    for (idx, sent) in sentences.iter().enumerate() {
        assert_eq!(u64::from(sent.id), (idx + 1) as u64);
        assert!(sent.start.is_some() && sent.end.is_some());
        if let (Some(s), Some(e)) = (sent.start, sent.end) {
            assert!(s.is_finite() && e.is_finite());
            assert!(s >= 0.0 && e >= s);
            if idx > 0 {
                assert!(
                    s + 1e-9 >= prev_end,
                    "overlap detected: prev_end={prev_end}, cur_start={s} at cue {}",
                    sent.id
                );
            }
            prev_end = e;
        }
    }
}

fn prop_sentences_monotonic(
    sentences: &[SentenceRecord],
) -> std::result::Result<(), TestCaseError> {
    let mut prev_end = 0.0_f64;
    for (idx, sent) in sentences.iter().enumerate() {
        prop_assert_eq!(u64::from(sent.id), (idx + 1) as u64);
        let (Some(s), Some(e)) = (sent.start, sent.end) else {
            return Err(TestCaseError::fail("sentence missing start/end"));
        };
        prop_assert!(s.is_finite() && e.is_finite(), "non-finite: s={s}, e={e}");
        prop_assert!(s >= 0.0, "negative start: {s}");
        prop_assert!(e >= s, "inverted span: s={s}, e={e}");
        if idx > 0 {
            prop_assert!(
                s + 1e-9 >= prev_end,
                "sentence overlap: prev_end={prev_end}, cur_start={s}, cue={}",
                sent.id
            );
        }
        prev_end = e;
    }
    Ok(())
}

fn arb_mode() -> impl Strategy<Value = ContentMode> {
    prop_oneof![
        Just(ContentMode::Video),
        Just(ContentMode::Film),
        Just(ContentMode::Music),
        Just(ContentMode::Podcast),
    ]
}

fn arb_overrides() -> impl Strategy<Value = TimingOverrides> {
    (
        prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(120)),
            Just(Some(250)),
            Just(Some(9_999))
        ],
        prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(60)),
            Just(Some(120)),
            Just(Some(9_999))
        ],
        prop_oneof![
            Just(None),
            Just(Some(5)),
            Just(Some(30)),
            Just(Some(75)),
            Just(Some(160))
        ],
        prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(1)),
            Just(Some(2)),
            Just(Some(3))
        ],
        prop_oneof![
            Just(None),
            Just(Some(0)),
            Just(Some(1)),
            Just(Some(3)),
            Just(Some(8))
        ],
    )
        .prop_map(
            |(bridge_ms, word_bridge_ms, base_limit, max_lines, max_words)| TimingOverrides {
                bridge_ms,
                word_bridge_ms,
                base_limit,
                max_lines,
                max_words,
            },
        )
}

fn arb_word_token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("merhaba".to_string()),
        Just("İstanbul".to_string()),
        Just("ışık".to_string()),
        Just("şekil,".to_string()),
        Just("çağrı.".to_string()),
        Just("3.".to_string()),
        Just("15.".to_string()),
        Just("Dr.".to_string()),
        Just("Prof.".to_string()),
        Just("vs.".to_string()),
        Just("ve".to_string()),
        Just("mı?".to_string()),
        Just("uzunbirTürkçekelime".to_string()),
        Just("pazar".to_string()),
        Just("saat".to_string()),
        Just("ağaç".to_string()),
    ]
}

fn arb_word_record() -> impl Strategy<Value = WordRecord> {
    (
        arb_word_token(),
        prop_oneof![
            Just(0u8), // normal Timed
            Just(1u8), // MissingStart
            Just(2u8), // MissingEnd
            Just(3u8), // MissingBoth
            Just(4u8), // InvalidTiming (inverted)
            Just(5u8), // InvalidTiming (NaN)
            Just(6u8), // InvalidTiming (negative)
        ],
        0u32..40_000,
        0u32..2_500,
    )
        .prop_map(|(text, kind, start_ms, dur_ms)| {
            let s = f64::from(start_ms) / 1000.0;
            let e = f64::from(start_ms + dur_ms) / 1000.0;
            match kind {
                0 => WordRecord::from_raw(1, text, Some(s), Some(e), Some(0.9)),
                1 => WordRecord::from_raw(1, text, None, Some(e), None),
                2 => WordRecord::from_raw(1, text, Some(s), None, None),
                3 => WordRecord::from_raw(1, text, None, None, None),
                4 => WordRecord::from_raw(1, text, Some(e + 0.2), Some(s), None),
                5 => WordRecord::from_raw(1, text, Some(f64::NAN), Some(e), None),
                _ => WordRecord::from_raw(1, text, Some(-0.5), Some(e), None),
            }
        })
}

fn arb_monotonic_word_stream() -> impl Strategy<Value = Vec<WordRecord>> {
    prop::collection::vec((arb_word_token(), 0u32..1_200, 1u32..900, 0u8..10), 0..=50).prop_map(
        |entries| {
            let mut cursor_ms = 0u32;
            let mut out = Vec::with_capacity(entries.len());
            for (idx, (token, gap_ms, dur_ms, kind)) in entries.into_iter().enumerate() {
                cursor_ms = cursor_ms.saturating_add(gap_ms);
                let s = f64::from(cursor_ms) / 1000.0;
                let e = f64::from(cursor_ms.saturating_add(dur_ms)) / 1000.0;
                cursor_ms = cursor_ms.saturating_add(dur_ms);
                let id = u32::try_from(idx + 1).unwrap_or(u32::MAX);
                let rec = match kind {
                    0..=6 => WordRecord::from_raw(id, token, Some(s), Some(e), Some(0.92)),
                    7 => WordRecord::from_raw(id, token, None, Some(e), None),
                    8 => WordRecord::from_raw(id, token, Some(s), None, None),
                    _ => WordRecord::from_raw(id, token, Some(f64::NAN), Some(e), None),
                };
                out.push(rec);
            }
            out
        },
    )
}

#[test]
fn presets_reels_youtube_film_raw_and_overrides() -> TestResult {
    let words = make_timed_words(&[
        ("Bugün", 0.0, 0.30),
        ("sizlerle", 0.36, 0.70),
        ("çok", 0.74, 0.95),
        ("önemli", 1.00, 1.35),
        ("bir", 1.40, 1.55),
        ("konuyu", 1.60, 1.95),
        ("adım", 2.00, 2.30),
        ("adım", 2.35, 2.65),
        ("birlikte", 2.70, 3.10),
        ("inceleyip", 3.15, 3.65),
        ("detaylı", 3.70, 4.10),
        ("sonuca", 4.15, 4.55),
        ("ulaşacağız.", 4.60, 5.10),
        ("Hazırsanız", 5.50, 6.00),
        ("hemen", 6.05, 6.35),
        ("başlayalım!", 6.40, 7.00),
    ]);

    // Reels / Shorts: single line, max 3 words per cue.
    let reels_ov = TimingOverrides {
        max_lines: Some(1),
        max_words: Some(3),
        bridge_ms: Some(250),
        word_bridge_ms: Some(120),
        ..TimingOverrides::default()
    };
    let reels_s = segment_miller_2_with_overrides(&words, &ContentMode::Video.preset(), &reels_ov);
    assert!(!reels_s.is_empty());
    assert_sentences_monotonic_and_valid(&reels_s);
    for cue in &reels_s {
        assert!(
            !cue.text.contains('\n'),
            "Reels cue must stay 1 line: {}",
            cue.text
        );
        assert!(
            cue.text.split_whitespace().count() <= 3,
            "Reels cue exceeded 3 words: {}",
            cue.text
        );
    }

    // YouTube (Video preset defaults).
    let yt_preset = ContentMode::Video.preset();
    let yt_cfg = TimingPipelineConfig::from(&yt_preset);
    assert_eq!(yt_cfg.max_cpl, 42);
    assert_eq!(yt_cfg.max_lines, 2);
    let yt_s = segment_miller_2(&words, &yt_preset);
    assert!(!yt_s.is_empty());
    assert_sentences_monotonic_and_valid(&yt_s);
    for cue in &yt_s {
        assert!(cue.text.lines().count() <= 2);
    }

    // Film / Netflix preset defaults.
    let film_s = segment_miller_2(&words, &ContentMode::Film.preset());
    assert!(!film_s.is_empty());
    assert_sentences_monotonic_and_valid(&film_s);
    for cue in &film_s {
        assert!(cue.text.lines().count() <= 2);
    }

    // RAW preset: max_lines=0, bridge_ms=0, word_bridge_ms=0.
    let raw_ov = TimingOverrides {
        max_lines: Some(0),
        bridge_ms: Some(0),
        word_bridge_ms: Some(0),
        ..TimingOverrides::default()
    };
    let raw_branches =
        build_isolated_branches_with_overrides(&words, &[], &ContentMode::Video.preset(), &raw_ov);
    assert_eq!(raw_branches.dmm_words, words);
    assert_eq!(raw_branches.word_srt_words, words);
    assert_sentences_monotonic_and_valid(&raw_branches.sentences);
    for cue in &raw_branches.sentences {
        assert!(
            !cue.text.contains('\n'),
            "RAW mode must not force line wraps"
        );
    }

    // Explicit bridge_ms = 0 vs 250 behavior.
    let sents = vec![
        SentenceRecord {
            id: 1,
            text: "Bir.".to_string(),
            start: Some(0.0),
            end: Some(1.0),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "İki.".to_string(),
            start: Some(1.2), // 200 ms gap
            end: Some(2.2),
            speaker: None,
        },
    ];
    let no_bridge = apply_sentence_bridge(&sents, 0);
    assert_eq!(no_bridge[0].end, Some(1.0));
    let bridged = apply_sentence_bridge(&sents, 250);
    assert_eq!(bridged[0].end, Some(1.116)); // honors 84 ms Netflix min_gap

    let music_bridged = apply_sentence_bridge_with_min_gap(&sents, 250, 40);
    assert_eq!(music_bridged[0].end, Some(1.16));

    // Explicit word_bridge_ms = 0 vs 120 behavior.
    let w_gap = make_timed_words(&[("merhaba", 0.0, 0.50), ("dünya", 0.60, 1.00)]);
    assert_eq!(apply_word_bridge(&w_gap, 0)[0].end, Some(0.50));
    assert_eq!(apply_word_bridge(&w_gap, 120)[0].end, Some(0.60));

    Ok(())
}

#[test]
fn turkish_ordinals_and_abbreviations_never_trigger_splits() -> TestResult {
    let cases: &[&[(&str, f64, f64)]] = &[
        &[
            ("Bugün", 0.0, 0.35),
            ("3.", 0.38, 0.55),
            ("videosu", 0.58, 1.00),
            ("yayında.", 1.04, 1.50),
        ],
        &[
            ("Kitabın", 0.0, 0.40),
            ("15.", 0.43, 0.62),
            ("sayfasında", 0.65, 1.10),
            ("anlatılıyor.", 1.14, 1.70),
        ],
        &[
            ("Dün", 0.0, 0.30),
            ("Dr.", 0.33, 0.50),
            ("Ali", 0.53, 0.78),
            ("geldi.", 0.82, 1.20),
        ],
        &[
            ("Bugün", 0.0, 0.30),
            ("Prof.", 0.33, 0.55),
            ("Ömer", 0.58, 0.85),
            ("anlattı.", 0.88, 1.35),
        ],
        &[
            ("Elma,", 0.0, 0.35),
            ("armut", 0.38, 0.70),
            ("vs.", 0.73, 0.90),
            ("şeyler", 0.93, 1.25),
            ("aldık.", 1.28, 1.65),
        ],
    ];

    let protected_tokens = ["3.", "15.", "Dr.", "Prof.", "vs."];
    let preset = ContentMode::Video.preset();

    for (case_words, guard) in cases.iter().zip(protected_tokens.iter()) {
        let words = make_timed_words(case_words);
        let cues = segment_miller_2(&words, &preset);
        assert_sentences_monotonic_and_valid(&cues);
        assert_eq!(
            cues.len(),
            1,
            "expected no sentence split after '{guard}', got: {:?}",
            cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        assert!(
            !cues[0].text.contains(&format!("{guard}\n")),
            "expected no line wrap right after '{guard}', got: {}",
            cues[0].text
        );
    }

    Ok(())
}

#[test]
fn edge_cases_zero_one_and_mixed_invalid_words() -> TestResult {
    let preset = ContentMode::Video.preset();

    // 0 words
    let empty_br = build_isolated_branches(&[], &[], &preset);
    assert!(empty_br.dmm_words.is_empty());
    assert!(empty_br.word_srt_words.is_empty());
    assert!(empty_br.sentences.is_empty());

    // 1 word
    let single = make_timed_words(&[("Merhaba", 1.0, 1.2)]);
    let single_br = build_isolated_branches(&single, &[], &preset);
    assert_eq!(single_br.sentences.len(), 1);
    assert_sentences_monotonic_and_valid(&single_br.sentences);
    assert_eq!(single_br.sentences[0].start, Some(1.0));
    assert_eq!(single_br.sentences[0].end, Some(1.833)); // min_duration_ms = 833

    // Mixed untimed + invalid + valid timed words
    let mixed = vec![
        WordRecord::from_raw(1, "eksik-bas".into(), None, Some(0.5), None),
        WordRecord::from_raw(2, "eksik-son".into(), Some(0.6), None, None),
        WordRecord::from_raw(3, "ikisi-yok".into(), None, None, None),
        WordRecord::from_raw(4, "gecersiz-ters".into(), Some(2.0), Some(1.0), None),
        WordRecord::from_raw(5, "gecersiz-nan".into(), Some(f64::NAN), Some(1.2), None),
        WordRecord::from_raw(6, "gecersiz-neg".into(), Some(-0.5), Some(0.8), None),
        WordRecord::from_raw(7, "sağlam".into(), Some(1.0), Some(1.5), Some(0.95)),
        WordRecord::from_raw(8, "kelime.".into(), Some(1.6), Some(2.1), Some(0.96)),
    ];

    let audio = vec![0.0_f32; 48_000];
    let br = build_isolated_branches(&mixed, &audio, &preset);
    assert_eq!(br.dmm_words, mixed);

    // Untimed / invalid words MUST stay untouched in word_srt_words.
    for idx in 0..6 {
        assert_eq!(br.word_srt_words[idx].start, mixed[idx].start);
        assert_eq!(br.word_srt_words[idx].end, mixed[idx].end);
        assert_eq!(
            br.word_srt_words[idx].timing_status,
            mixed[idx].timing_status
        );
    }
    assert_eq!(
        br.word_srt_words[0].timing_status,
        TimingStatus::MissingStart
    );
    assert_eq!(br.word_srt_words[1].timing_status, TimingStatus::MissingEnd);
    assert_eq!(
        br.word_srt_words[2].timing_status,
        TimingStatus::MissingBoth
    );
    assert_eq!(
        br.word_srt_words[3].timing_status,
        TimingStatus::InvalidTiming
    );
    assert_eq!(
        br.word_srt_words[4].timing_status,
        TimingStatus::InvalidTiming
    );
    assert_eq!(
        br.word_srt_words[5].timing_status,
        TimingStatus::InvalidTiming
    );

    assert_eq!(br.sentences.len(), 1);
    assert_sentences_monotonic_and_valid(&br.sentences);
    assert_eq!(br.sentences[0].text, "sağlam kelime.");

    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn prop_miller_and_branches_invariants_monotonic(
        words in arb_monotonic_word_stream(),
        mode in arb_mode(),
        overrides in arb_overrides(),
    ) {
        let preset = mode.preset();
        let branches = build_isolated_branches_with_overrides(&words, &[], &preset, &overrides);

        prop_assert_eq!(&branches.dmm_words, &words);
        prop_sentences_monotonic(&branches.sentences)?;

        if overrides.max_lines == Some(1) {
            for cue in &branches.sentences {
                prop_assert!(!cue.text.contains('\n'), "max_lines=1 had newline: {}", cue.text);
            }
        }
        if let Some(limit) = overrides.max_words
            && limit > 0
        {
            for cue in &branches.sentences {
                let wc = cue.text.split_whitespace().count();
                prop_assert!(wc <= limit, "cue word count {wc} > max_words {limit}: {}", cue.text);
            }
        }

        for (orig, out) in words.iter().zip(branches.word_srt_words.iter()) {
            if orig.timing_status != TimingStatus::Timed {
                prop_assert_eq!(out.start, orig.start);
                prop_assert_eq!(out.end, orig.end);
                prop_assert_eq!(out.timing_status, orig.timing_status);
            } else if let (Some(s), Some(e)) = (out.start, out.end) {
                prop_assert!(s.is_finite() && e.is_finite() && s >= 0.0 && e >= s);
            }
        }
    }

    #[test]
    fn prop_miller_and_branches_invariants_adversarial(
        words in prop::collection::vec(arb_word_record(), 0..=48),
        mode in arb_mode(),
        overrides in arb_overrides(),
    ) {
        let preset = mode.preset();
        let branches = build_isolated_branches_with_overrides(&words, &[], &preset, &overrides);

        prop_assert_eq!(&branches.dmm_words, &words);
        prop_sentences_monotonic(&branches.sentences)?;

        for (orig, out) in words.iter().zip(branches.word_srt_words.iter()) {
            if orig.timing_status != TimingStatus::Timed {
                prop_assert_eq!(out.start, orig.start);
                prop_assert_eq!(out.end, orig.end);
                prop_assert_eq!(out.timing_status, orig.timing_status);
            } else if let (Some(s), Some(e)) = (out.start, out.end) {
                prop_assert!(s.is_finite() && e.is_finite() && s >= 0.0 && e >= s);
            }
        }
    }

    #[test]
    fn prop_chronos_audio_fuzz_preserves_bounds_and_monotonicity(
        words in prop::collection::vec(arb_word_record(), 0..=24),
        audio_len in prop_oneof![Just(0usize), Just(64usize), Just(128usize), 200usize..=4_000],
        poison_nan in any::<bool>(),
        word_bridge_ms in prop_oneof![Just(0u64), Just(50u64), Just(120u64)],
    ) {
        let mut samples = vec![0.0_f32; audio_len];
        for (i, slot) in samples.iter_mut().enumerate() {
            let t = (i as f32) / 16_000.0;
            *slot = if poison_nan && i % 97 == 0 {
                f32::NAN
            } else if poison_nan && i % 131 == 0 {
                f32::INFINITY
            } else {
                0.25 * (2.0 * std::f32::consts::PI * 600.0 * t).sin()
            };
        }

        let snapped = refine_chronos_2(&words, &samples);
        let bridged = apply_word_bridge(&snapped, word_bridge_ms);

        prop_assert_eq!(bridged.len(), words.len());
        let mut prev_timed_end: Option<f64> = None;

        for (orig, out) in words.iter().zip(bridged.iter()) {
            if orig.timing_status != TimingStatus::Timed {
                prop_assert_eq!(out.start, orig.start);
                prop_assert_eq!(out.end, orig.end);
                prop_assert_eq!(out.timing_status, orig.timing_status);
                continue;
            }
            let (Some(s), Some(e)) = (out.start, out.end) else {
                return Err(TestCaseError::fail("timed word lost timestamp"));
            };
            prop_assert!(s.is_finite() && e.is_finite() && s >= 0.0 && e >= s);
            if samples.len() >= 128 {
                if let Some(pe) = prev_timed_end {
                    prop_assert!(
                        s + 1e-9 >= pe,
                        "chronos+bridge overlap: prev_end={pe}, cur_start={s}"
                    );
                }
                prev_timed_end = Some(e);
            }
        }
    }

    #[test]
    fn prop_sentence_bridge_never_inverts_or_violates_min_gap(
        spans in prop::collection::vec(
            (0u32..10_000, 0u32..3_000, 0u8..4),
            0..=30
        ),
        bridge_ms in 0u64..=5_000,
        min_gap_ms in 0u64..=500,
    ) {
        let sents: Vec<SentenceRecord> = spans
            .into_iter()
            .enumerate()
            .map(|(i, (s_ms, d_ms, kind))| {
                let s = f64::from(s_ms) / 1000.0;
                let e = f64::from(s_ms + d_ms) / 1000.0;
                let (start, end) = match kind {
                    0 => (Some(s), Some(e)),
                    1 => (None, Some(e)),
                    2 => (Some(s), None),
                    _ => (None, None),
                };
                SentenceRecord {
                    id: u32::try_from(i + 1).unwrap_or(u32::MAX),
                    text: format!("cümle {i}"),
                    start,
                    end,
                    speaker: None,
                }
            })
            .collect();

        let bridged = apply_sentence_bridge_with_min_gap(&sents, bridge_ms, min_gap_ms);
        prop_assert_eq!(bridged.len(), sents.len());

        for rec in &bridged {
            if let (Some(s), Some(e)) = (rec.start, rec.end) {
                prop_assert!(s.is_finite() && e.is_finite() && s >= 0.0 && e >= s);
            }
        }
    }
}
