use std::f32::consts::PI;

use whixpi_core::{
    ContentMode, SAMPLE_RATE_HZ, SentenceRecord, TimingOverrides, TimingStatus, WordRecord,
};
use whixpi_timing::{
    TimingPipelineConfig, apply_sentence_bridge, apply_word_bridge, build_isolated_branches,
    build_isolated_branches_with_overrides, refine_chronos_2, segment_miller_2,
    segment_miller_2_with_overrides,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_word(id: u32, text: &str, start: f64, end: f64) -> WordRecord {
    WordRecord::from_raw(id, text.to_string(), Some(start), Some(end), Some(0.9))
}

fn make_sine_burst(
    total_ms: usize,
    burst_start_ms: usize,
    burst_end_ms: usize,
    freq_hz: f32,
    amp: f32,
) -> Vec<f32> {
    let sr = SAMPLE_RATE_HZ as usize;
    let total_samples = total_ms * (sr / 1000);
    let s0 = burst_start_ms * (sr / 1000);
    let s1 = burst_end_ms * (sr / 1000);
    let mut out = vec![0.0f32; total_samples];
    for (idx, sample) in out.iter_mut().enumerate() {
        if idx >= s0 && idx < s1 {
            let t = (idx as f32) / (SAMPLE_RATE_HZ as f32);
            *sample = amp * (2.0 * PI * freq_hz * t).sin();
        }
    }
    out
}

fn assert_word_monotonic_invariants(words: &[WordRecord]) -> TestResult {
    let mut prev_end: Option<f64> = None;
    for w in words {
        if w.timing_status == TimingStatus::Timed {
            let s = w.start.ok_or("timed word missing start")?;
            let e = w.end.ok_or("timed word missing end")?;
            assert!(s.is_finite() && e.is_finite());
            assert!(s >= 0.0);
            assert!(s <= e);
            if let Some(pe) = prev_end {
                assert!(pe <= s + 1e-9, "monotonicity violated: {pe} > {s}");
            }
            prev_end = Some(e);
        } else {
            prev_end = None;
        }
    }
    Ok(())
}

fn assert_sentence_invariants(
    sentences: &[SentenceRecord],
    max_cpl: usize,
    max_lines: usize,
    min_gap_ms: u64,
) -> TestResult {
    let mut prev_end: Option<f64> = None;
    for (idx, s) in sentences.iter().enumerate() {
        assert_eq!(s.id, u32::try_from(idx + 1)?);
        let st = s.start.ok_or("sentence missing start")?;
        let en = s.end.ok_or("sentence missing end")?;
        assert!(st.is_finite() && en.is_finite());
        assert!(st >= 0.0 && st <= en);
        let lines: Vec<&str> = s.text.lines().collect();
        assert!(lines.len() <= max_lines);
        if s.text.split_whitespace().count() > 1 {
            for line in lines {
                assert!(line.chars().count() <= max_cpl, "line too long: '{line}'");
            }
        }
        if let Some(pe) = prev_end {
            let gap_ms = ((st - pe) * 1000.0).round() as i64;
            assert!(
                gap_ms >= i64::try_from(min_gap_ms)?,
                "min_gap_ms violated: {gap_ms} < {min_gap_ms}"
            );
        }
        prev_end = Some(en);
    }
    Ok(())
}

#[test]
fn timing_pipeline_config_mirrors_mode_presets() {
    let video = TimingPipelineConfig::from(ContentMode::Video.preset());
    assert_eq!(video.max_cpl, 42);
    assert_eq!(video.max_lines, 2);
    assert!((video.max_cps - 17.0).abs() < f32::EPSILON);
    assert_eq!(video.min_duration_ms, 833);
    assert_eq!(video.max_duration_ms, 7000);
    assert_eq!(video.min_gap_ms, 84);
    assert_eq!(video.word_bridge_ms, 50);
    assert_eq!(video.sentence_bridge_ms, 100);
    assert_eq!(video.dialogue_dash_prefix, "-");

    let music = TimingPipelineConfig::from(ContentMode::Music.preset());
    assert!((music.max_cps - 20.0).abs() < f32::EPSILON);
    assert_eq!(music.min_gap_ms, 40);
}

#[test]
fn chronos_2_snaps_to_speech_band_and_ignores_out_of_band_noise() -> TestResult {
    let mut samples = make_sine_burst(1500, 500, 900, 1000.0, 0.5);
    // Inject strong 100 Hz rumble outside speech band during silence.
    for (idx, sample) in samples.iter_mut().enumerate() {
        let t = (idx as f32) / (SAMPLE_RATE_HZ as f32);
        *sample += 0.25 * (2.0 * PI * 100.0 * t).sin();
    }

    let words = vec![make_word(1, "merhaba", 0.525, 0.875)];
    let refined = refine_chronos_2(&words, &samples);
    assert_word_monotonic_invariants(&refined)?;

    let s = refined[0].start.ok_or("missing start")?;
    let e = refined[0].end.ok_or("missing end")?;
    assert!(
        (s - 0.500).abs() <= 0.015,
        "start did not snap to onset: {s}"
    );
    assert!(
        (e - 0.900).abs() <= 0.015,
        "end did not snap to offset: {e}"
    );
    Ok(())
}

#[test]
fn chronos_2_never_fabricates_missing_or_invalid_timestamps() -> TestResult {
    let samples = make_sine_burst(2000, 400, 800, 1000.0, 0.5);
    let words = vec![
        WordRecord::from_raw(1, "eksik-bas".into(), None, Some(0.3), None),
        WordRecord::from_raw(2, "eksik-son".into(), Some(0.4), None, None),
        WordRecord::from_raw(3, "ikisi-yok".into(), None, None, None),
        WordRecord::from_raw(4, "ters".into(), Some(0.9), Some(0.6), None),
        make_word(5, "saglam", 1.1, 1.4),
    ];

    let refined = refine_chronos_2(&words, &samples);
    assert_eq!(refined[0].start, None);
    assert_eq!(refined[0].timing_status, TimingStatus::MissingStart);
    assert_eq!(refined[1].end, None);
    assert_eq!(refined[1].timing_status, TimingStatus::MissingEnd);
    assert_eq!(refined[2].start, None);
    assert_eq!(refined[2].end, None);
    assert_eq!(refined[2].timing_status, TimingStatus::MissingBoth);
    assert_eq!(refined[3].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(refined[3].start, Some(0.9));
    assert_eq!(refined[3].end, Some(0.6));
    assert_eq!(refined[4].timing_status, TimingStatus::Timed);
    Ok(())
}

#[test]
fn chronos_2_handles_silence_without_drift_and_keeps_monotonicity() -> TestResult {
    let silence = vec![0.0f32; SAMPLE_RATE_HZ as usize * 2];
    let words = vec![
        make_word(1, "bir", 0.1, 0.4),
        make_word(2, "iki", 0.35, 0.7), // intentional input overlap
        make_word(3, "uc", 0.9, 1.2),
    ];

    let refined = refine_chronos_2(&words, &silence);
    assert_word_monotonic_invariants(&refined)?;
    assert_eq!(refined[2].start, Some(0.9));
    assert_eq!(refined[2].end, Some(1.2));
    Ok(())
}

#[test]
fn chronos_2_preserves_monotonicity_across_untimed_words() -> TestResult {
    // Case 1: two timed words separated by untimed words near a continuous tone burst
    // must not expand across each other.
    let samples = make_sine_burst(2000, 200, 1200, 1000.0, 0.5);
    let words = vec![
        make_word(1, "bir", 0.400, 0.600),
        WordRecord::from_raw(2, "bosluk".into(), None, None, None),
        WordRecord::from_raw(3, "eksik".into(), None, Some(0.610), None),
        make_word(4, "iki", 0.610, 0.900),
    ];

    let refined = refine_chronos_2(&words, &samples);
    assert_eq!(refined[1].timing_status, TimingStatus::MissingBoth);
    assert_eq!(refined[2].timing_status, TimingStatus::MissingStart);
    let mut prev_end: Option<f64> = None;
    for w in &refined {
        if w.timing_status == TimingStatus::Timed {
            let s = w.start.ok_or("timed start")?;
            let e = w.end.ok_or("timed end")?;
            assert!(s <= e);
            if let Some(pe) = prev_end {
                assert!(pe <= s + 1e-9, "overlap across untimed word: {pe} > {s}");
            }
            prev_end = Some(e);
        }
    }

    // Case 2: input overlap between timed words separated by an untimed word is reconciled.
    let silence = vec![0.0f32; SAMPLE_RATE_HZ as usize * 2];
    let overlapping = vec![
        make_word(1, "sol", 0.200, 0.550),
        WordRecord::from_raw(2, "kayip".into(), None, None, None),
        make_word(3, "sag", 0.450, 0.800),
    ];
    let fixed = refine_chronos_2(&overlapping, &silence);
    let e0 = fixed[0].end.ok_or("fixed[0].end")?;
    let s2 = fixed[2].start.ok_or("fixed[2].start")?;
    assert!(
        e0 <= s2 + 1e-9,
        "expected monotonic across None: {e0} > {s2}"
    );
    assert_eq!(fixed[1].timing_status, TimingStatus::MissingBoth);
    Ok(())
}

#[test]
fn word_bridge_closes_small_gaps_without_crossing_or_fabricating() -> TestResult {
    let words = vec![
        make_word(1, "bir", 0.0, 0.400),
        make_word(2, "iki", 0.440, 0.800), // 40 ms gap <= 50 ms -> bridged
        make_word(3, "uc", 0.950, 1.200),  // 150 ms gap > 50 ms -> untouched
        WordRecord::from_raw(4, "kayip".into(), None, Some(1.4), None),
        make_word(5, "son", 1.410, 1.700),
    ];

    let bridged = apply_word_bridge(&words, 50);
    assert_eq!(bridged[0].end, Some(0.440));
    assert_eq!(bridged[1].end, Some(0.800));
    assert_eq!(bridged[3].start, None);
    assert_eq!(bridged[3].timing_status, TimingStatus::MissingStart);
    assert_word_monotonic_invariants(&bridged)?;
    Ok(())
}

#[test]
fn miller_2_protects_turkish_ordinals_and_abbreviations() -> TestResult {
    let preset = ContentMode::Video.preset();
    let words = vec![
        make_word(1, "3.", 0.0, 0.3),
        make_word(2, "videosu", 0.35, 0.8),
        make_word(3, "Dr.", 0.9, 1.1),
        make_word(4, "Ali", 1.15, 1.5),
        make_word(5, "vb.", 1.55, 1.8),
        make_word(6, "konular", 1.85, 2.3),
        make_word(7, "hazır.", 2.35, 2.9),
        make_word(8, "Sonraki", 3.5, 4.0),
        make_word(9, "cümle.", 4.05, 4.7),
    ];

    let sentences = segment_miller_2(&words, &preset);
    assert_sentence_invariants(
        &sentences,
        preset.subtitle_max_cpl,
        preset.subtitle_max_lines,
        preset.min_gap_ms,
    )?;
    assert_eq!(sentences.len(), 2);
    assert!(sentences[0].text.contains("3. videosu"));
    assert!(sentences[0].text.contains("Dr. Ali"));
    assert!(sentences[0].text.contains("vb. konular"));
    assert_eq!(sentences[1].text, "Sonraki cümle.");
    Ok(())
}

#[test]
fn miller_2_balances_two_lines_and_avoids_conjunction_at_line_end() -> TestResult {
    let mut preset = ContentMode::Video.preset();
    preset.subtitle_max_cpl = 20;
    preset.subtitle_max_lines = 2;

    let words = vec![
        make_word(1, "aaaaa", 0.0, 0.3),
        make_word(2, "bbbbb", 0.35, 0.7),
        make_word(3, "ve", 0.75, 0.95),
        make_word(4, "ccccc", 1.0, 1.4),
        make_word(5, "ddddd", 1.45, 1.9),
    ];

    let sentences = segment_miller_2(&words, &preset);
    assert_eq!(sentences.len(), 1);
    assert_eq!(sentences[0].text, "aaaaa bbbbb\nve ccccc ddddd");
    assert_sentence_invariants(&sentences, 20, 2, preset.min_gap_ms)?;
    Ok(())
}

#[test]
fn miller_2_splits_on_long_silence_and_omits_untimed_without_fabricating() -> TestResult {
    let preset = ContentMode::Video.preset();
    let words = vec![
        WordRecord::from_raw(1, "kayıp".into(), None, Some(0.2), None),
        make_word(2, "Bir", 0.3, 0.6),
        make_word(3, "Sonra", 1.6, 2.0), // 1.0 s breath > 500 ms
    ];

    let sentences = segment_miller_2(&words, &preset);
    assert_eq!(sentences.len(), 2);
    assert_eq!(sentences[0].text, "Bir");
    assert_eq!(sentences[1].text, "Sonra");
    assert_sentence_invariants(
        &sentences,
        preset.subtitle_max_cpl,
        preset.subtitle_max_lines,
        preset.min_gap_ms,
    )?;
    Ok(())
}

#[test]
fn miller_2_respects_max_duration_and_min_gap_on_long_input() -> TestResult {
    let preset = ContentMode::Video.preset();
    let mut words = Vec::new();
    let mut t = 0.0;
    for i in 1..=35u32 {
        words.push(make_word(i, "kelime", t, t + 0.32));
        t += 0.34;
    }

    let sentences = segment_miller_2(&words, &preset);
    assert!(sentences.len() >= 2);
    assert_sentence_invariants(
        &sentences,
        preset.subtitle_max_cpl,
        preset.subtitle_max_lines,
        preset.min_gap_ms,
    )?;
    for s in &sentences {
        let dur_ms = ((s.end.ok_or("end")? - s.start.ok_or("start")?) * 1000.0).round() as u64;
        assert!(dur_ms <= preset.max_duration_ms);
    }
    Ok(())
}

#[test]
fn sentence_bridge_never_violates_min_gap_ms() -> TestResult {
    let sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Birinci.".into(),
            start: Some(0.0),
            end: Some(1.000),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "İkinci.".into(),
            start: Some(1.150), // 150 ms gap <= 200 ms bridge -> closed to 84 ms
            end: Some(2.000),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Üçüncü.".into(),
            start: Some(2.050), // 50 ms gap < 84 ms -> pulled back to 84 ms
            end: Some(3.000),
            speaker: None,
        },
    ];

    let bridged = apply_sentence_bridge(&sentences, 200);
    assert_eq!(bridged[0].end, Some(1.066));
    assert_eq!(bridged[1].end, Some(1.966));
    assert_sentence_invariants(&bridged, 42, 2, 84)?;
    Ok(())
}

#[test]
fn isolated_branches_never_cross_mutate_dmm_word_or_sentence_outputs() -> TestResult {
    let samples = make_sine_burst(2000, 500, 900, 1000.0, 0.5);
    let aligned = vec![
        make_word(1, "alpha", 0.525, 0.875),
        make_word(2, "beta", 0.910, 1.300), // 35 ms gap before bridge
        WordRecord::from_raw(3, "untimed".into(), None, Some(1.5), None),
    ];
    let preset = ContentMode::Video.preset();

    let mut branches = build_isolated_branches(&aligned, &samples, &preset);

    // DMM remains exact raw input snapshot even though Chronos snapped word 1.
    assert_eq!(branches.dmm_words[0].start, Some(0.525));
    assert_eq!(branches.dmm_words[0].end, Some(0.875));
    assert_eq!(
        branches.dmm_words[2].timing_status,
        TimingStatus::MissingStart
    );

    // Word SRT branch received Chronos snapping + Word Bridge without affecting DMM.
    let ws0 = branches.word_srt_words[0].start.ok_or("ws0 start")?;
    assert!((ws0 - 0.500).abs() <= 0.015);
    assert_eq!(
        branches.word_srt_words[0].end,
        branches.word_srt_words[1].start
    );

    // Mutating sentence output must not mutate DMM or Word SRT branches.
    if let Some(s0) = branches.sentences.first_mut() {
        s0.start = Some(0.999);
    }
    assert_eq!(branches.dmm_words[0].start, Some(0.525));
    assert!((branches.word_srt_words[0].start.ok_or("ws0")? - 0.500).abs() <= 0.015);
    assert_word_monotonic_invariants(&branches.word_srt_words)?;
    Ok(())
}

#[test]
fn seeded_fuzz_preserves_all_timing_invariants() -> TestResult {
    let preset = ContentMode::Video.preset();
    let mut state = 0x5EED_CAFE_1234_5678u64;
    let mut next_u64 = || -> u64 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state
    };

    let vocab = [
        "3.",
        "videosu",
        "Dr.",
        "Ali",
        "vb.",
        "ve",
        "merhaba",
        "dünya.",
        "nasılsın?",
        "Claude",
        "API",
        "güzel",
        "oldu",
        "çünkü",
        "hızlı",
        "çalışıyor.",
    ];

    for _round in 0..40 {
        let mut t_ms = 0u64;
        let count = 1 + (next_u64() % 28) as usize;
        let mut words = Vec::with_capacity(count);
        for i in 0..count {
            let text = vocab[(next_u64() as usize) % vocab.len()];
            let roll = next_u64() % 12;
            if roll == 0 {
                words.push(WordRecord::from_raw(
                    (i + 1) as u32,
                    text.into(),
                    None,
                    Some((t_ms + 200) as f64 / 1000.0),
                    None,
                ));
                t_ms += 250;
            } else {
                let dur = 120 + (next_u64() % 500);
                let gap = (next_u64() % 800).saturating_sub(20);
                let s = t_ms as f64 / 1000.0;
                let e = (t_ms + dur) as f64 / 1000.0;
                words.push(make_word((i + 1) as u32, text, s, e));
                t_ms += dur + gap;
            }
        }

        let bridged = apply_word_bridge(&words, preset.word_bridge_ms);
        assert_word_monotonic_invariants(&bridged)?;
        let sentences = segment_miller_2(&words, &preset);
        assert_sentence_invariants(
            &sentences,
            preset.subtitle_max_cpl,
            preset.subtitle_max_lines,
            preset.min_gap_ms,
        )?;
        let s_bridged = apply_sentence_bridge(&sentences, preset.sentence_bridge_ms);
        assert_sentence_invariants(
            &s_bridged,
            preset.subtitle_max_cpl,
            preset.subtitle_max_lines,
            preset.min_gap_ms,
        )?;
    }

    Ok(())
}

#[test]
fn miller_2_with_default_overrides_matches_baseline_exactly() -> TestResult {
    let words = vec![
        make_word(1, "Bugün", 0.0, 0.35),
        make_word(2, "Netflix", 0.38, 0.8),
        make_word(3, "Türkçe", 0.85, 1.25),
        make_word(4, "altyazı", 1.3, 1.75),
        make_word(5, "kurallarını", 1.8, 2.35),
        make_word(6, "ve", 2.4, 2.55),
        make_word(7, "yeni", 2.6, 2.9),
        make_word(8, "sınırları", 2.95, 3.45),
        make_word(9, "doğruluyoruz.", 3.5, 4.2),
    ];

    for mode in [
        ContentMode::Video,
        ContentMode::Film,
        ContentMode::Music,
        ContentMode::Podcast,
    ] {
        let preset = mode.preset();
        let baseline = segment_miller_2(&words, &preset);
        let overridden =
            segment_miller_2_with_overrides(&words, &preset, &TimingOverrides::default());
        assert_eq!(overridden, baseline);
    }
    Ok(())
}

#[test]
fn miller_2_with_overrides_enforces_max_words_reels_raw_and_base_limit() -> TestResult {
    let preset = ContentMode::Video.preset();
    let mut words = Vec::new();
    let mut t = 0.0;
    for i in 1..=14u32 {
        words.push(make_word(i, "deneme", t, t + 0.25));
        t += 0.28;
    }

    // max_words = 3 -> no cue exceeds 3 words.
    let capped_words = segment_miller_2_with_overrides(
        &words,
        &preset,
        &TimingOverrides {
            max_words: Some(3),
            ..TimingOverrides::default()
        },
    );
    assert!(capped_words.len() >= 5);
    for s in &capped_words {
        assert!(
            s.text.split_whitespace().count() <= 3,
            "cue too many words: {}",
            s.text
        );
    }
    assert_sentence_invariants(
        &capped_words,
        preset.subtitle_max_cpl,
        preset.subtitle_max_lines,
        preset.min_gap_ms,
    )?;

    // max_words = 0 -> unlimited (not clamped to 0 words).
    let unlimited_words = segment_miller_2_with_overrides(
        &words,
        &preset,
        &TimingOverrides {
            max_words: Some(0),
            ..TimingOverrides::default()
        },
    );
    assert_eq!(unlimited_words, segment_miller_2(&words, &preset));

    // max_lines = 1 (Reels) -> strictly single-line cues, no '\n'.
    let reels = segment_miller_2_with_overrides(
        &words,
        &preset,
        &TimingOverrides {
            max_lines: Some(1),
            ..TimingOverrides::default()
        },
    );
    assert!(reels.len() >= 2);
    for s in &reels {
        assert!(
            !s.text.contains('\n'),
            "Reels cue must be single-line: {}",
            s.text
        );
        assert_eq!(s.text.lines().count(), 1);
    }
    assert_sentence_invariants(&reels, preset.subtitle_max_cpl, 1, preset.min_gap_ms)?;

    // max_lines = 0 (RAW) -> allows > 2 * 42 = 84 chars in a single unwrapped cue.
    let raw_cfg = TimingPipelineConfig::from_preset_with_overrides(
        &preset,
        &TimingOverrides {
            max_lines: Some(0),
            ..TimingOverrides::default()
        },
    );
    assert_eq!(raw_cfg.max_lines, 0);
    let raw = segment_miller_2_with_overrides(
        &words,
        &preset,
        &TimingOverrides {
            max_lines: Some(0),
            ..TimingOverrides::default()
        },
    );
    assert_eq!(raw.len(), 1);
    assert!(!raw[0].text.contains('\n'));
    assert!(raw[0].text.chars().count() > 84);

    // Explicit base_limit = 26 enforces total char ceiling across every multi-word cue.
    let char_capped = segment_miller_2_with_overrides(
        &words,
        &preset,
        &TimingOverrides {
            base_limit: Some(26),
            ..TimingOverrides::default()
        },
    );
    assert!(char_capped.len() >= 4);
    for s in &char_capped {
        if s.text.split_whitespace().count() > 1 {
            assert!(
                s.text.chars().count() <= 26,
                "cue exceeded base_limit 26: '{}' ({} chars)",
                s.text,
                s.text.chars().count()
            );
        }
    }
    assert_sentence_invariants(&char_capped, 13, 2, preset.min_gap_ms)?;

    Ok(())
}

#[test]
fn isolated_branches_with_overrides_keeps_dmm_untouched() -> TestResult {
    let silence = vec![0.0f32; SAMPLE_RATE_HZ as usize * 3];
    let aligned = vec![
        make_word(1, "bir", 0.0, 0.2),
        make_word(2, "iki", 0.28, 0.5), // 80 ms gap: bridged only when word_bridge_ms >= 80
        make_word(3, "üç", 0.55, 0.8),
        make_word(4, "dört", 0.85, 1.1),
    ];
    let preset = ContentMode::Video.preset();
    let overrides = TimingOverrides {
        word_bridge_ms: Some(120),
        bridge_ms: Some(180),
        max_lines: Some(1),
        max_words: Some(2),
        base_limit: None,
    };

    let branches = build_isolated_branches_with_overrides(&aligned, &silence, &preset, &overrides);
    assert_eq!(branches.dmm_words, aligned);
    assert_eq!(
        branches.word_srt_words[0].end,
        branches.word_srt_words[1].start
    );
    assert!(branches.sentences.len() >= 2);
    for s in &branches.sentences {
        assert!(!s.text.contains('\n'));
        assert!(s.text.split_whitespace().count() <= 2);
    }
    assert_sentence_invariants(
        &branches.sentences,
        preset.subtitle_max_cpl,
        1,
        preset.min_gap_ms,
    )?;
    Ok(())
}

#[test]
fn miller_2_respects_sentence_boundaries_and_avoids_zero_duration_orphan_o() -> TestResult {
    let preset = ContentMode::Video.preset();
    // Real-world fast YouTube speech pattern (~24 CPS) that previously ripped "yapay | zekaya"
    // across cues and emitted a 0 ms orphan "O" cue before "yüzden".
    let words = vec![
        make_word(1, "Efendim", 0.08, 0.34),
        make_word(2, "merhabalar", 0.36, 0.68),
        make_word(3, "hoş", 0.72, 0.82),
        make_word(4, "geldiniz.", 0.90, 1.28),
        make_word(5, "Bugün", 1.36, 1.62),
        make_word(6, "sizinle", 1.72, 2.06),
        make_word(7, "birlikte", 2.12, 2.48),
        make_word(8, "yapay", 2.82, 3.12),
        make_word(9, "zekaya", 3.18, 3.54),
        make_word(10, "giriş", 3.66, 3.90),
        make_word(11, "serisinin", 3.98, 4.50),
        make_word(12, "mi", 4.54, 4.60),
        make_word(13, "diyelim", 4.64, 4.92),
        make_word(14, "artık.", 4.96, 5.16),
        make_word(15, "Ama", 6.00, 6.18),
        make_word(16, "sohbetle", 6.22, 6.62),
        make_word(17, "kod", 6.66, 6.86),
        make_word(18, "arasında", 6.90, 7.26),
        make_word(19, "öyle", 7.30, 7.50),
        make_word(20, "inanılmaz", 7.54, 7.98),
        make_word(21, "dağlar", 8.02, 8.32),
        make_word(22, "taşlar", 8.36, 8.68),
        make_word(23, "bir", 8.72, 8.80),
        make_word(24, "fark", 8.84, 9.02),
        make_word(25, "yok.", 9.14, 9.26),
        make_word(26, "O", 9.68, 9.70),
        make_word(27, "yüzden", 9.76, 9.98),
        make_word(28, "efendim", 10.02, 10.24),
        make_word(29, "ben", 10.30, 10.40),
        make_word(30, "bugün", 10.46, 10.62),
        make_word(31, "sohbet", 10.72, 11.06),
        make_word(32, "kısmından", 11.12, 11.58),
        make_word(33, "anlatacağım.", 11.62, 12.18),
    ];

    let sentences = segment_miller_2(&words, &preset);
    assert_sentence_invariants(
        &sentences,
        preset.subtitle_max_cpl,
        preset.subtitle_max_lines,
        preset.min_gap_ms,
    )?;

    // First finished sentence stays cleanly closed without stealing "Bugün ... yapay".
    assert_eq!(sentences[0].text, "Efendim merhabalar hoş geldiniz.");
    assert!(
        sentences[1].text.contains("yapay") && sentences[1].text.contains("zekaya"),
        "expected 'yapay zekaya' intact in cue 2, got: {:?}",
        sentences
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
    );
    // No 0 ms or lone "O" orphan cue may appear anywhere.
    for s in &sentences {
        let dur = s.end.ok_or("end")? - s.start.ok_or("start")?;
        assert!(dur > 0.05, "zero/ultra-short cue detected: {:?}", s);
        assert_ne!(s.text.trim(), "O", "orphan 'O' cue must never be emitted");
    }
    Ok(())
}

#[test]
fn miller_2_natural_break_char_buffer_keeps_finished_sentences_intact() -> TestResult {
    let preset = ContentMode::Video.preset();

    // 79-char complete Turkish sentence ending with '.' — slightly above YouTube's 75 base_limit,
    // well inside the 84-char (2 x 42) natural-break buffer.
    let yt_words = vec![
        make_word(1, "Bugün", 0.00, 0.30),
        make_word(2, "sizinle", 0.34, 0.72),
        make_word(3, "birlikte", 0.76, 1.12),
        make_word(4, "yapay", 1.16, 1.48),
        make_word(5, "zekaya", 1.52, 1.90),
        make_word(6, "giriş", 1.94, 2.24),
        make_word(7, "serisinin", 2.28, 2.74),
        make_word(8, "üçüncü", 2.78, 3.12),
        make_word(9, "videosunu", 3.16, 3.66),
        make_word(10, "çekiyoruz.", 3.70, 4.25),
    ];
    let yt_overrides = TimingOverrides {
        max_lines: Some(2),
        base_limit: Some(75),
        bridge_ms: Some(100),
        word_bridge_ms: Some(50),
        max_words: None,
    };
    let yt_cues = segment_miller_2_with_overrides(&yt_words, &preset, &yt_overrides);
    assert_eq!(
        yt_cues.len(),
        1,
        "79-char finished sentence should stay in 1 buffered cue under base_limit=75, got: {:?}",
        yt_cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
    );
    assert_sentence_invariants(&yt_cues, 42, 2, preset.min_gap_ms)?;

    // Reels preset (1 line, base_limit=24 -> buffer 28):
    // 26-char complete phrase ending with '!' stays intact in 1 line instead of stranding "faydalı!".
    let reels_words = vec![
        make_word(1, "Bu", 0.00, 0.18),
        make_word(2, "ayar", 0.22, 0.48),
        make_word(3, "gerçekten", 0.52, 1.02),
        make_word(4, "faydalı!", 1.06, 1.60),
    ];
    let reels_overrides = TimingOverrides {
        max_lines: Some(1),
        base_limit: Some(24),
        bridge_ms: Some(150),
        word_bridge_ms: Some(80),
        max_words: None,
    };
    let reels_cues = segment_miller_2_with_overrides(&reels_words, &preset, &reels_overrides);
    assert_eq!(
        reels_cues.len(),
        1,
        "26-char complete Reels phrase should stay intact inside +15% natural-break buffer, got: {:?}",
        reels_cues
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
    );
    assert!(!reels_cues[0].text.contains('\n'));
    assert_sentence_invariants(&reels_cues, 28, 1, preset.min_gap_ms)?;

    // 30-char Reels phrase (> 28 buffer cap) still splits cleanly into 2 single-line cues.
    let reels_over_buffer = vec![
        make_word(1, "Bu", 0.00, 0.18),
        make_word(2, "ayar", 0.22, 0.48),
        make_word(3, "gerçekten", 0.52, 1.02),
        make_word(4, "çok", 1.06, 1.28),
        make_word(5, "faydalı!", 1.32, 1.85),
    ];
    let reels_split =
        segment_miller_2_with_overrides(&reels_over_buffer, &preset, &reels_overrides);
    assert_eq!(reels_split.len(), 2);
    assert_sentence_invariants(&reels_split, 28, 1, preset.min_gap_ms)?;

    Ok(())
}
