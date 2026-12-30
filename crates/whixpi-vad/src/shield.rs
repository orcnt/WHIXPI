//! 4-layer Turkish hallucination shield.
//!
//! Layers:
//! 1. Silence / `no_speech_prob > 0.75` and words completely outside detected speech segments.
//! 2. Consecutive repeated n-gram loop breaker (`1..=6` word phrases repeated `>= 4` times).
//! 3. Known Turkish / YouTube phantom phrases (`"Altyazı M.K."`, `"Abone olmayı unutmayın"`,
//!    `"İzlediğiniz için teşekkürler"`, `"Beğenmeyi unutmayın"`, isolated `"şey."`, and
//!    low-confidence/stretched standalone `"altyazı"`) — evaluated before Layer 1c drops
//!    out-of-speech words so straddling phrases are not amputated — while preserving real
//!    in-sentence usage such as `"bir şey söyleyeceğim"` or `"Türkçe altyazı üretiyoruz"`.
//! 4. Impossible CPS anomaly warnings (`> 55.0` alphanumeric chars/sec for words with `>= 7`
//!    alphanumeric chars, or non-positive duration).
//!
//! Privacy invariant: warning messages NEVER include raw transcript words.

use unicode_normalization::UnicodeNormalization;
use whixpi_core::{SpeechSegment, WarningRecord, WordRecord};

const STAGE_NAME: &str = "vad_shield";
const MAX_NO_SPEECH_PROB: f32 = 0.75;
const SPEECH_BOUNDARY_PAD_SEC: f64 = 0.25;
const LOW_SPEECH_PROB_THRESHOLD: f32 = 0.65;
const ISOLATED_GAP_SEC: f64 = 0.60;
const MIN_NGRAM_REPEATS: usize = 4;
const MAX_NGRAM_LEN: usize = 6;
const MAX_POSSIBLE_CPS: f64 = 55.0;
const MIN_IMPOSSIBLE_CPS_ALPHA_CHARS: usize = 7;
const PHANTOM_LOW_ALIGNMENT_MEAN: f64 = 0.05;
const PHANTOM_STRETCHED_WORD_SCORE: f64 = 0.02;
const PHANTOM_STRETCHED_WORD_SEC: f64 = 3.0;
const STANDALONE_ALTYAZI_STRETCH_SEC: f64 = 2.5;

/// Unconditional subtitle-watermark phantom phrases (normalized Turkish tokens).
const UNCONDITIONAL_PHANTOMS: &[&[&str]] = &[&["altyazı", "mk"], &["altyazı", "m", "k"]];

/// YouTube boilerplate phantom phrases pruned when low-energy, isolated, or alignment-collapsed.
const CONTEXTUAL_PHANTOMS: &[&[&str]] = &[
    &["kanalımıza", "abone", "olmayı", "unutmayın"],
    &["kanala", "abone", "olmayı", "unutmayın"],
    &["abone", "olmayı", "unutmayın"],
    &["izlediğiniz", "için", "teşekkür", "ederim"],
    &["izlediğiniz", "için", "teşekkürler"],
    &["izlediğiniz", "için", "teşekkür"],
    &["dinlediğiniz", "için", "teşekkürler"],
    &["videoyu", "beğenmeyi", "unutmayın"],
    &["beğenmeyi", "unutmayın"],
];

/// Stateless 4-layer ASR hallucination filter.
pub struct HallucinationShield;

impl HallucinationShield {
    /// Filters hallucinated words and emits non-leaking structured [`WarningRecord`] items.
    #[must_use]
    pub fn filter_words(
        words: Vec<WordRecord>,
        speech_segments: &[SpeechSegment],
        no_speech_prob: Option<f32>,
    ) -> (Vec<WordRecord>, Vec<WarningRecord>) {
        let mut warnings = Vec::new();
        if words.is_empty() {
            return (words, warnings);
        }

        // Layer 1a: high chunk-level no_speech_prob.
        if let Some(p) = no_speech_prob
            && p.is_finite()
            && p > MAX_NO_SPEECH_PROB
        {
            warnings.push(WarningRecord {
                code: "hallucination_no_speech_prob".to_string(),
                message: format!(
                    "dropped {} word(s) due to no_speech_prob={p:.3} > {MAX_NO_SPEECH_PROB:.2}",
                    words.len()
                ),
                stage: Some(STAGE_NAME.to_string()),
            });
            return (Vec::new(), warnings);
        }

        // Layer 1b: zero detected speech activity.
        if speech_segments.is_empty() {
            warnings.push(WarningRecord {
                code: "hallucination_silence_words".to_string(),
                message: format!(
                    "dropped {} word(s) inside pure silence (0 speech segments)",
                    words.len()
                ),
                stage: Some(STAGE_NAME.to_string()),
            });
            return (Vec::new(), warnings);
        }

        // Layer 3 (pre-VAD pass): prune complete known Turkish / YouTube phantom phrases BEFORE
        // Layer 1c drops out-of-speech words, preventing boundary amputation (e.g. "Altyazı M.K."
        // losing "M.K." and leaving a stray "Altyazı" inside a false-positive music segment).
        let (after_pre_phantoms, dropped_pre_phantoms) =
            prune_phantom_phrases(words, speech_segments);

        // Layer 1c: drop timed words completely outside all speech segments.
        let mut after_vad = Vec::with_capacity(after_pre_phantoms.len());
        let mut dropped_outside = 0usize;
        for word in after_pre_phantoms {
            if is_word_outside_all_speech(&word, speech_segments) {
                dropped_outside += 1;
            } else {
                after_vad.push(word);
            }
        }
        if dropped_outside > 0 {
            warnings.push(WarningRecord {
                code: "hallucination_outside_speech".to_string(),
                message: format!(
                    "dropped {dropped_outside} word(s) outside detected speech segments"
                ),
                stage: Some(STAGE_NAME.to_string()),
            });
        }

        // Layer 2: repeated 1..=6 word n-gram loop breaker (>= 4 consecutive repetitions).
        let (after_loops, dropped_loop_words) = prune_ngram_loops(after_vad);
        if dropped_loop_words > 0 {
            warnings.push(WarningRecord {
                code: "hallucination_ngram_loop".to_string(),
                message: format!("pruned {dropped_loop_words} repeated n-gram loop word(s)"),
                stage: Some(STAGE_NAME.to_string()),
            });
        }

        // Layer 3 (post-VAD/loop pass): catch any remaining isolated or newly exposed phantoms.
        let (after_phantoms, dropped_post_phantoms) =
            prune_phantom_phrases(after_loops, speech_segments);
        let dropped_phantom_words = dropped_pre_phantoms + dropped_post_phantoms;
        if dropped_phantom_words > 0 {
            warnings.push(WarningRecord {
                code: "hallucination_phantom_phrase".to_string(),
                message: format!("dropped {dropped_phantom_words} phantom hallucination word(s)"),
                stage: Some(STAGE_NAME.to_string()),
            });
        }

        // Re-index kept words deterministically to 1-based IDs.
        let mut finalized = after_phantoms;
        for (idx, word) in finalized.iter_mut().enumerate() {
            if let Ok(new_id) = u32::try_from(idx + 1) {
                word.id = new_id;
            }
        }

        // Layer 4: impossible CPS / zero-duration anomaly warnings (never fabricates timestamps).
        for word in &finalized {
            if let (Some(start), Some(end)) = (word.start, word.end)
                && start.is_finite()
                && end.is_finite()
                && end >= start
            {
                let char_count = word.word.trim().chars().count();
                if char_count == 0 {
                    continue;
                }
                let alpha_count = word.word.chars().filter(|c| c.is_alphanumeric()).count();
                let dur = end - start;
                if dur <= 0.0 {
                    warnings.push(WarningRecord {
                        code: "hallucination_zero_duration".to_string(),
                        message: format!(
                            "word_id={} has non-positive duration ({dur:.3}s)",
                            word.id
                        ),
                        stage: Some(STAGE_NAME.to_string()),
                    });
                } else if alpha_count >= MIN_IMPOSSIBLE_CPS_ALPHA_CHARS {
                    let cps = (alpha_count as f64) / dur;
                    if cps > MAX_POSSIBLE_CPS {
                        warnings.push(WarningRecord {
                            code: "hallucination_impossible_cps".to_string(),
                            message: format!(
                                "word_id={} exceeds {MAX_POSSIBLE_CPS:.0} cps ({cps:.1} cps)",
                                word.id
                            ),
                            stage: Some(STAGE_NAME.to_string()),
                        });
                    }
                }
            }
        }

        (finalized, warnings)
    }
}

fn is_word_outside_all_speech(word: &WordRecord, speech_segments: &[SpeechSegment]) -> bool {
    let (Some(start), Some(end)) = (word.start, word.end) else {
        return false;
    };
    if !start.is_finite() || !end.is_finite() || end < start {
        return false;
    }

    !speech_segments.iter().any(|seg| {
        let seg_start = (seg.start_seconds() - SPEECH_BOUNDARY_PAD_SEC).max(0.0);
        let seg_end = seg.end_seconds() + SPEECH_BOUNDARY_PAD_SEC;
        end >= seg_start && start <= seg_end
    })
}

fn prune_ngram_loops(words: Vec<WordRecord>) -> (Vec<WordRecord>, usize) {
    let tokens: Vec<String> = words.iter().map(|w| normalize_token(&w.word)).collect();
    let mut keep = vec![true; words.len()];
    let mut i = 0usize;

    while i < tokens.len() {
        if tokens[i].is_empty() {
            i += 1;
            continue;
        }

        let mut matched: Option<(usize, usize)> = None;
        for n in 1..=MAX_NGRAM_LEN {
            if i + n > tokens.len() {
                break;
            }
            if tokens[i..i + n].iter().any(String::is_empty) {
                continue;
            }
            let pattern = &tokens[i..i + n];
            let mut repeats = 1usize;
            while i + (repeats + 1) * n <= tokens.len()
                && &tokens[i + repeats * n..i + (repeats + 1) * n] == pattern
            {
                repeats += 1;
            }
            if repeats >= MIN_NGRAM_REPEATS {
                matched = Some((n, repeats));
                break;
            }
        }

        if let Some((n, repeats)) = matched {
            // Keep first occurrence; prune subsequent repetitions in the hallucinated loop.
            let drop_start = i + n;
            let drop_end = i + repeats * n;
            for flag in &mut keep[drop_start..drop_end] {
                *flag = false;
            }
            i = drop_end;
        } else {
            i += 1;
        }
    }

    let mut out = Vec::with_capacity(words.len());
    let mut dropped = 0usize;
    for (word, should_keep) in words.into_iter().zip(keep) {
        if should_keep {
            out.push(word);
        } else {
            dropped += 1;
        }
    }
    (out, dropped)
}

fn prune_phantom_phrases(
    words: Vec<WordRecord>,
    speech_segments: &[SpeechSegment],
) -> (Vec<WordRecord>, usize) {
    let tokens: Vec<String> = words.iter().map(|w| normalize_token(&w.word)).collect();
    let mut keep = vec![true; words.len()];
    let mut i = 0usize;

    while i < tokens.len() {
        if let Some(len) = match_any_phrase(&tokens[i..], UNCONDITIONAL_PHANTOMS) {
            for flag in &mut keep[i..i + len] {
                *flag = false;
            }
            i += len;
            continue;
        }

        if let Some(len) = match_any_phrase(&tokens[i..], CONTEXTUAL_PHANTOMS) {
            let span = &words[i..i + len];
            let low_energy = is_span_low_energy(span, speech_segments);
            let isolated = is_span_isolated(&words, i, i + len);
            let collapsed_align = is_span_very_low_alignment(span);
            if low_energy || isolated || collapsed_align {
                for flag in &mut keep[i..i + len] {
                    *flag = false;
                }
            }
            i += len;
            continue;
        }

        // Isolated standalone phantom "şey." is pruned; in-sentence "bir şey söyleyeceğim" is kept.
        if tokens[i] == "şey" && is_span_isolated(&words, i, i + 1) {
            keep[i] = false;
        } else if tokens[i] == "altyazı" {
            // Standalone "Altyazı" watermark hallucination (e.g. truncated "Altyazı M.K." on music
            // or scene breaks) has near-zero CTC alignment or multi-second stretched duration,
            // while real spoken "altyazı" inside a sentence has normal alignment and duration.
            let single = &words[i..i + 1];
            let w = &words[i];
            let low_score = w
                .alignment_score
                .is_some_and(|s| s.is_finite() && s < PHANTOM_LOW_ALIGNMENT_MEAN);
            let stretched = match (w.start, w.end) {
                (Some(s), Some(e)) if s.is_finite() && e.is_finite() && e > s => {
                    e - s >= STANDALONE_ALTYAZI_STRETCH_SEC
                }
                _ => false,
            };
            if (is_span_isolated(&words, i, i + 1) || is_span_low_energy(single, speech_segments))
                && (low_score || stretched)
            {
                keep[i] = false;
            }
        }

        i += 1;
    }

    let mut out = Vec::with_capacity(words.len());
    let mut dropped = 0usize;
    for (word, should_keep) in words.into_iter().zip(keep) {
        if should_keep {
            out.push(word);
        } else {
            dropped += 1;
        }
    }
    (out, dropped)
}

fn match_any_phrase(tokens: &[String], phrases: &[&[&str]]) -> Option<usize> {
    for phrase in phrases {
        if tokens.len() < phrase.len() {
            continue;
        }
        if tokens[..phrase.len()]
            .iter()
            .zip(phrase.iter())
            .all(|(tok, &pat)| tok == pat)
        {
            return Some(phrase.len());
        }
    }
    None
}

fn is_span_low_energy(span: &[WordRecord], speech_segments: &[SpeechSegment]) -> bool {
    let mut saw_valid_timing = false;
    let mut max_prob: Option<f32> = None;
    for word in span {
        let (Some(start), Some(end)) = (word.start, word.end) else {
            continue;
        };
        if !start.is_finite() || !end.is_finite() || end <= start {
            continue;
        }
        saw_valid_timing = true;
        for seg in speech_segments {
            if !seg.avg_speech_prob.is_finite() {
                continue;
            }
            let seg_start = (seg.start_seconds() - SPEECH_BOUNDARY_PAD_SEC).max(0.0);
            let seg_end = seg.end_seconds() + SPEECH_BOUNDARY_PAD_SEC;
            if end >= seg_start && start <= seg_end {
                max_prob =
                    Some(max_prob.map_or(seg.avg_speech_prob, |p| p.max(seg.avg_speech_prob)));
            }
        }
    }
    if !saw_valid_timing {
        return false;
    }
    match max_prob {
        Some(p) => p < LOW_SPEECH_PROB_THRESHOLD,
        None => true,
    }
}

fn is_span_very_low_alignment(span: &[WordRecord]) -> bool {
    let mut score_sum = 0.0_f64;
    let mut score_count = 0usize;
    for w in span {
        if let Some(score) = w.alignment_score
            && score.is_finite()
        {
            score_sum += score;
            score_count += 1;
            if score <= PHANTOM_STRETCHED_WORD_SCORE
                && let (Some(s), Some(e)) = (w.start, w.end)
                && s.is_finite()
                && e.is_finite()
                && e - s >= PHANTOM_STRETCHED_WORD_SEC
            {
                return true;
            }
        }
    }
    score_count > 0 && (score_sum / (score_count as f64)) < PHANTOM_LOW_ALIGNMENT_MEAN
}

fn is_span_isolated(words: &[WordRecord], start_idx: usize, end_idx: usize) -> bool {
    let span_start = words.get(start_idx).and_then(|w| w.start);
    let span_end = end_idx
        .checked_sub(1)
        .and_then(|idx| words.get(idx))
        .and_then(|w| w.end);

    let prev_far = if start_idx == 0 {
        true
    } else if let (Some(prev_end), Some(cur_start)) = (words[start_idx - 1].end, span_start) {
        cur_start - prev_end >= ISOLATED_GAP_SEC
    } else {
        false
    };

    let next_far = if end_idx >= words.len() {
        true
    } else if let (Some(cur_end), Some(next_start)) = (span_end, words[end_idx].start) {
        next_start - cur_end >= ISOLATED_GAP_SEC
    } else {
        false
    };

    prev_far && next_far
}

/// Turkish-aware NFC lowercase token normalizer stripping punctuation (so `"M.K."` -> `"mk"`).
fn normalize_token(raw: &str) -> String {
    let mut lowered = String::with_capacity(raw.len());
    for ch in raw.nfc() {
        match ch {
            'İ' => lowered.push('i'),
            'I' => lowered.push('ı'),
            other => {
                for lc in other.to_lowercase() {
                    lowered.push(lc);
                }
            }
        }
    }
    lowered.nfc().filter(|ch| ch.is_alphanumeric()).collect()
}

#[cfg(test)]
mod tests {
    use whixpi_core::SAMPLE_RATE_HZ;

    use super::*;

    fn seg(start_s: f64, end_s: f64, avg_prob: f32) -> SpeechSegment {
        let sr = f64::from(SAMPLE_RATE_HZ);
        SpeechSegment {
            start_sample: (start_s * sr).round() as u64,
            end_sample: (end_s * sr).round() as u64,
            avg_speech_prob: avg_prob,
        }
    }

    fn word(id: u32, text: &str, start_s: f64, end_s: f64) -> WordRecord {
        WordRecord::from_raw(id, text.to_string(), Some(start_s), Some(end_s), Some(0.9))
    }

    #[test]
    fn pure_silence_drops_all_words_and_warns() {
        let words = vec![word(1, "Merhaba", 0.5, 1.0)];
        let (out, warnings) = HallucinationShield::filter_words(words, &[], Some(0.1));
        assert!(out.is_empty());
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_silence_words")
        );
    }

    #[test]
    fn high_no_speech_prob_drops_all_words() {
        let words = vec![word(1, "Merhaba", 0.5, 1.0)];
        let (out, warnings) =
            HallucinationShield::filter_words(words, &[seg(0.0, 2.0, 0.8)], Some(0.85));
        assert!(out.is_empty());
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_no_speech_prob")
        );
    }

    #[test]
    fn filters_altyazi_mk_and_isolated_sey_while_preserving_in_sentence_sey() {
        let words = vec![
            word(1, "Altyazı", 0.2, 0.6),
            word(2, "M.K.", 0.6, 0.9),
            word(3, "şey.", 2.5, 2.8),
            word(4, "bir", 5.0, 5.2),
            word(5, "şey", 5.25, 5.45),
            word(6, "söyleyeceğim", 5.5, 6.2),
        ];
        let segs = vec![seg(0.1, 1.0, 0.8), seg(2.4, 2.9, 0.5), seg(4.9, 6.3, 0.85)];
        let (out, warnings) = HallucinationShield::filter_words(words, &segs, Some(0.1));
        let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["bir", "şey", "söyleyeceğim"]);
        assert_eq!(out[0].id, 1);
        assert_eq!(out[1].id, 2);
        assert_eq!(out[2].id, 3);
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );
        // Verify zero transcript text leaks into warning messages.
        for w in &warnings {
            assert!(!w.message.contains("Altyazı"));
            assert!(!w.message.contains("şey"));
        }
    }

    #[test]
    fn prunes_five_times_repeated_ngram_loop() {
        let words = vec![
            word(1, "evet", 0.2, 0.4),
            word(2, "evet", 0.45, 0.65),
            word(3, "evet", 0.7, 0.9),
            word(4, "evet", 0.95, 1.15),
            word(5, "evet", 1.2, 1.4),
            word(6, "tamam", 1.5, 1.9),
        ];
        let (out, warnings) =
            HallucinationShield::filter_words(words, &[seg(0.0, 2.0, 0.9)], Some(0.05));
        let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["evet", "tamam"]);
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_ngram_loop")
        );
    }

    #[test]
    fn flags_impossible_cps_without_fabricating_timestamps() {
        let words = vec![
            word(1, "bu", 0.6, 0.64), // 2 chars in 40ms is natural Turkish function word -> no warning
            word(2, "süperuzunkelime", 1.0, 1.1), // 15 chars in 0.1s = 150 cps -> warning
        ];
        let (out, warnings) = HallucinationShield::filter_words(words, &[seg(0.5, 2.0, 0.9)], None);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].start, Some(1.0));
        assert_eq!(out[1].end, Some(1.1));
        assert_eq!(
            warnings
                .iter()
                .filter(|w| w.code == "hallucination_impossible_cps")
                .count(),
            1
        );
    }

    #[test]
    fn is_span_low_energy_does_not_drop_untimed_or_invalid_spans() {
        let segs = vec![seg(0.0, 2.0, 0.40), seg(3.0, 5.0, 0.90)];

        let all_none = vec![
            WordRecord::from_raw(1, "izlediğiniz".to_string(), None, None, None),
            WordRecord::from_raw(2, "için".to_string(), None, None, None),
        ];
        assert!(!is_span_low_energy(&all_none, &segs));

        let half_none = vec![
            WordRecord::from_raw(1, "abone".to_string(), Some(0.5), None, None),
            WordRecord::from_raw(2, "olmayı".to_string(), None, Some(1.0), None),
        ];
        assert!(!is_span_low_energy(&half_none, &segs));

        let inverted = vec![word(1, "test", 1.5, 0.5)];
        assert!(!is_span_low_energy(&inverted, &segs));

        let zero_dur = vec![word(1, "test", 1.0, 1.0)];
        assert!(!is_span_low_energy(&zero_dur, &segs));

        let non_finite = vec![word(1, "test", f64::NAN, 1.0)];
        assert!(!is_span_low_energy(&non_finite, &segs));

        // Valid start < end spans still evaluate speech probability accurately.
        assert!(is_span_low_energy(&[word(1, "test", 0.5, 1.0)], &segs));
        assert!(!is_span_low_energy(&[word(1, "test", 3.5, 4.0)], &segs));
        assert!(is_span_low_energy(&[word(1, "test", 9.0, 9.5)], &segs));

        // Non-finite segment probability is ignored safely.
        let nan_seg = vec![SpeechSegment {
            start_sample: 0,
            end_sample: u64::from(SAMPLE_RATE_HZ) * 2,
            avg_speech_prob: f32::NAN,
        }];
        assert!(is_span_low_energy(&[word(1, "test", 0.5, 1.0)], &nan_seg));
    }

    #[test]
    fn filter_words_keeps_untimed_contextual_phrase_surrounded_by_speech() {
        let words = vec![
            word(1, "Merhaba", 0.2, 0.7),
            WordRecord::from_raw(2, "İzlediğiniz".to_string(), None, None, None),
            WordRecord::from_raw(3, "için".to_string(), None, None, None),
            WordRecord::from_raw(4, "teşekkürler".to_string(), None, None, None),
            word(5, "arkadaşlar", 1.0, 1.8),
        ];
        let segs = vec![seg(0.0, 2.0, 0.40)];
        let (out, warnings) = HallucinationShield::filter_words(words, &segs, Some(0.1));
        let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Merhaba",
                "İzlediğiniz",
                "için",
                "teşekkürler",
                "arkadaşlar"
            ]
        );
        assert!(
            !warnings
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );
    }

    #[test]
    fn normalize_token_applies_nfc_before_turkish_lowercasing() {
        assert_eq!(normalize_token("I\u{0307}"), "i");
        assert_eq!(normalize_token("İ"), "i");
        assert_eq!(normalize_token("I"), "ı");
        assert_eq!(normalize_token("ALTYAZI"), "altyazı");
        assert_eq!(
            normalize_token("I\u{0307}zledig\u{0306}iniz"),
            "izlediğiniz"
        );
        assert_eq!(normalize_token("ic\u{0327}in"), "için");
        assert_eq!(
            normalize_token("tes\u{0327}ekku\u{0308}rler"),
            "teşekkürler"
        );
    }

    #[test]
    fn filters_nfd_decomposed_turkish_phantom_phrases() {
        let words = vec![
            word(1, "I\u{0307}zledig\u{0306}iniz", 0.2, 0.8),
            word(2, "ic\u{0327}in", 0.85, 1.1),
            word(3, "tes\u{0327}ekku\u{0308}rler", 1.15, 1.7),
            word(4, "s\u{0327}ey.", 3.0, 3.3),
            word(5, "Merhaba", 5.0, 5.6),
        ];
        let segs = vec![seg(0.1, 1.8, 0.45), seg(2.9, 3.4, 0.8), seg(4.9, 5.8, 0.9)];
        let (out, warnings) = HallucinationShield::filter_words(words, &segs, Some(0.05));
        let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["Merhaba"]);
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );
    }

    #[test]
    fn prunes_four_word_repeated_ngram_loop_and_keeps_short_repetitions() {
        let mut words = Vec::new();
        let mut id = 1u32;
        let mut t = 0.5_f64;
        for _ in 0..5 {
            for tok in ["Bu", "da", "ne", "yapacaksın?"] {
                words.push(word(id, tok, t, t + 0.15));
                id += 1;
                t += 0.2;
            }
        }
        // Short 3x comedy exclamation must survive (< 4 repeats).
        for _ in 0..3 {
            words.push(word(id, "Değil", t, t + 0.2));
            id += 1;
            t += 0.25;
            words.push(word(id, "işte.", t, t + 0.2));
            id += 1;
            t += 0.25;
        }
        let segs = vec![seg(0.0, t + 1.0, 0.9)];
        let (out, warnings) = HallucinationShield::filter_words(words, &segs, Some(0.05));
        let texts: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Bu",
                "da",
                "ne",
                "yapacaksın?",
                "Değil",
                "işte.",
                "Değil",
                "işte.",
                "Değil",
                "işte."
            ]
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.code == "hallucination_ngram_loop")
        );
    }

    #[test]
    fn filters_music_and_straddling_phantoms_while_preserving_real_speech() {
        // 1) Music-boundary truncated "İzlediğiniz için teşekkür" with collapsed alignment (M-05).
        let music_words = vec![
            WordRecord::from_raw(1, "İzlediğiniz".into(), Some(0.15), Some(1.79), Some(0.002)),
            WordRecord::from_raw(2, "için".into(), Some(1.87), Some(2.49), Some(0.002)),
            WordRecord::from_raw(3, "teşekkür".into(), Some(2.69), Some(9.40), Some(0.003)),
        ];
        let (out_m5, warns_m5) =
            HallucinationShield::filter_words(music_words, &[seg(0.0, 10.0, 0.85)], Some(0.1));
        assert!(out_m5.is_empty());
        assert!(
            warns_m5
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );

        // 2) Standalone stretched low-score "Altyazı" on music (M-06).
        let song_words = vec![WordRecord::from_raw(
            1,
            "Altyazı".into(),
            Some(0.92),
            Some(20.50),
            Some(0.001),
        )];
        let (out_m6, warns_m6) =
            HallucinationShield::filter_words(song_words, &[seg(0.5, 21.0, 0.8)], Some(0.1));
        assert!(out_m6.is_empty());
        assert!(
            warns_m6
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );

        // 3) Real spoken "altyazı" and real spoken YouTube outro must remain intact.
        let real_words = vec![
            word(1, "Türkçe", 1.0, 1.3),
            word(2, "altyazı", 1.35, 1.7),
            word(3, "üretiyoruz.", 1.75, 2.3),
            word(4, "İzlediğiniz", 2.4, 2.8),
            word(5, "için", 2.85, 3.0),
            word(6, "teşekkür", 3.05, 3.4),
            word(7, "ederim.", 3.45, 3.8),
            word(8, "Görüşürüz.", 3.85, 4.3),
        ];
        let (out_real, warns_real) =
            HallucinationShield::filter_words(real_words, &[seg(0.8, 4.5, 0.92)], Some(0.05));
        assert_eq!(out_real.len(), 8);
        assert!(
            !warns_real
                .iter()
                .any(|w| w.code == "hallucination_phantom_phrase")
        );
    }
}
