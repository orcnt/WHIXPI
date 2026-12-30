use whixpi_core::{
    LanguageProfile, ModePreset, SentenceRecord, TimingOverrides, TimingStatus, TurkishProfile,
    WordRecord,
};

use crate::config::TimingPipelineConfig;
use crate::{ms_to_seconds, seconds_to_ms, tr_to_lowercase};

const EXTRA_TR_ABBREVIATIONS: &[&str] = &[
    "vd", "syf", "bk", "hz", "org", "alb", "yrd", "uzm", "müh", "mim", "ecz", "dt", "vet",
];

const NATURAL_BREAK_GAP_MS: i64 = 250;
const NATURAL_BREAK_BUFFER_PCT: usize = 15;
const NATURAL_BREAK_BUFFER_MIN_CHARS: usize = 4;
const NATURAL_BREAK_BUFFER_MAX_CHARS: usize = 15;

#[derive(Clone)]
struct TimedWord<'a> {
    text: &'a str,
    start_ms: i64,
    end_ms: i64,
}

#[derive(Clone)]
struct CueSpan {
    start_ms: i64,
    end_ms: i64,
    text: String,
}

/// Official Netflix Turkish TTSG Dynamic Programming (DP) subtitle segmenter (`Miller 2`).
///
/// Enforces:
/// - `max_cpl = 42` chars/line, `max_lines = 2` (balanced 2-line wrapping without orphan words)
/// - `max_cps = 17.0` (`Music`: `20.0`)
/// - `min_duration_ms = 833` (`Music`: `500`), `max_duration_ms = 7000` (`Music`: `8000`)
/// - `min_gap_ms = 84` (`Music`: `40`)
/// - Turkish ordinal (`"3."`, `"1."`) and abbreviation (`"Dr."`, `"vb."`, `"vs."`) guard
/// - Deterministic 1-based sequential `SentenceRecord.id`
/// - Never fabricates timestamps for untimed/invalid input words
#[must_use]
pub fn segment_miller_2(words: &[WordRecord], preset: &ModePreset) -> Vec<SentenceRecord> {
    let cfg = TimingPipelineConfig::from(preset);
    segment_miller_2_inner(words, &cfg, None, None, cfg.max_cpl)
}

/// Runs Netflix Turkish TTSG DP segmentation (`Miller 2`) with explicit [`TimingOverrides`].
///
/// - `max_words`: `Some(n)` with `n > 0` caps words per cue at `n`; `None`/`Some(0)` is unlimited.
/// - `max_lines`: `Some(0)` allows unlimited lines (RAW, no forced wrapping), `Some(1)` produces
///   single-line cues (Reels), `Some(2)` preserves Netflix 2-line balanced wrapping.
/// - `base_limit`: when explicitly `Some(_)`, enforces the clamped total character ceiling on
///   mid-phrase multi-word cues while allowing a bounded natural-break buffer (+15%, capped at
///   the mode's line ceiling when below it) if the cue ends cleanly at punctuation or a breath.
#[must_use]
pub fn segment_miller_2_with_overrides(
    words: &[WordRecord],
    preset: &ModePreset,
    overrides: &TimingOverrides,
) -> Vec<SentenceRecord> {
    let effective_preset = preset.with_overrides(overrides);
    let cfg = TimingPipelineConfig::from(&effective_preset);
    let max_words = overrides.max_words.filter(|&n| n > 0);
    let hard_base_limit = overrides
        .base_limit
        .map(|_| effective_preset.base_char_limit);
    let preset_max_cpl = TimingPipelineConfig::from(preset).max_cpl;
    segment_miller_2_inner(words, &cfg, max_words, hard_base_limit, preset_max_cpl)
}

fn segment_miller_2_inner(
    words: &[WordRecord],
    cfg: &TimingPipelineConfig,
    max_words: Option<usize>,
    hard_base_limit: Option<usize>,
    preset_max_cpl: usize,
) -> Vec<SentenceRecord> {
    let timed: Vec<TimedWord<'_>> = words
        .iter()
        .filter_map(|w| {
            if w.timing_status != TimingStatus::Timed {
                return None;
            }
            let text = w.word.trim();
            if text.is_empty() {
                return None;
            }
            let s = seconds_to_ms(w.start?)?;
            let e = seconds_to_ms(w.end?)?;
            if e < s {
                return None;
            }
            Some(TimedWord {
                text,
                start_ms: s,
                end_ms: e,
            })
        })
        .collect();

    if timed.is_empty() {
        return Vec::new();
    }

    let n = timed.len();
    let max_dur_ms = i64::try_from(cfg.max_duration_ms).unwrap_or(7000);
    let min_dur_ms = i64::try_from(cfg.min_duration_ms).unwrap_or(833);
    let min_gap_ms = i64::try_from(cfg.min_gap_ms).unwrap_or(84);
    let (soft_char_limit, buffered_hard_limit, buffered_cpl) =
        compute_char_buffer(cfg, hard_base_limit, preset_max_cpl);

    let mut dp = vec![f64::INFINITY; n + 1];
    let mut prev = vec![0usize; n + 1];
    dp[0] = 0.0;

    for i in 1..=n {
        let ends_natural = ends_at_natural_break(&timed, i);
        let active_hard_limit = if ends_natural {
            buffered_hard_limit
        } else {
            hard_base_limit
        };
        let active_cpl = if ends_natural {
            buffered_cpl
        } else {
            cfg.max_cpl
        };

        let mut j = i;
        while j > 0 {
            j -= 1;
            let count = i - j;
            let start_ms = timed[j].start_ms;
            let end_ms = timed[i - 1].end_ms.max(start_ms);
            let dur_ms = end_ms - start_ms;
            let raw_len = joined_char_len(&timed[j..i]);

            // Hard stop for multi-word cues exceeding max duration, word cap, char ceiling, or
            // max multi-line capacity. A single word is always allowed through so no word is dropped.
            if count > 1 {
                if dur_ms > max_dur_ms {
                    break;
                }
                if let Some(limit) = max_words
                    && count > limit
                {
                    break;
                }
                if let Some(char_limit) = active_hard_limit
                    && raw_len > char_limit
                {
                    break;
                }
                if cfg.max_lines > 0 {
                    if raw_len
                        > active_cpl
                            .saturating_mul(cfg.max_lines)
                            .saturating_add(cfg.max_lines)
                    {
                        break;
                    }
                    if !can_fit_in_lines(&timed[j..i], active_cpl, cfg.max_lines) {
                        // Monotonic: prepending more words can never fit once already over capacity.
                        break;
                    }
                }
            }

            let base_cost = cue_cost(
                &timed[j..i],
                raw_len,
                dur_ms,
                min_dur_ms,
                max_dur_ms,
                cfg,
                active_cpl,
                soft_char_limit,
                ends_natural,
            );
            let mut split_penalty = if i < n {
                boundary_cost(&timed[i - 1], &timed[i], min_gap_ms)
            } else {
                0.0
            };

            // Prevent `min_gap_ms` clamping from crushing a cue down to 0 ms duration
            // (e.g. a lone 20 ms word separated by < 84 ms from the next word).
            if i < n && max_words != Some(1) {
                let clamped_end = timed[i].start_ms.saturating_sub(min_gap_ms);
                if clamped_end <= start_ms {
                    split_penalty += 10_000.0;
                }
            }

            let candidate = dp[j] + base_cost + split_penalty;
            if candidate < dp[i] {
                dp[i] = candidate;
                prev[i] = j;
            }
        }
    }

    // Reconstruct cue spans backwards using the exact same natural-break CPL used in DP.
    let mut spans = Vec::new();
    let mut cursor = n;
    while cursor > 0 {
        let start_idx = prev[cursor];
        let cue_words = &timed[start_idx..cursor];
        let start_ms = cue_words.first().map_or(0, |w| w.start_ms);
        let end_ms = cue_words
            .last()
            .map_or(start_ms, |w| w.end_ms.max(start_ms));
        let wrap_cpl = if ends_at_natural_break(&timed, cursor) {
            buffered_cpl
        } else {
            cfg.max_cpl
        };
        let text = wrap_cue_lines(cue_words, wrap_cpl, cfg.max_lines);
        spans.push(CueSpan {
            start_ms,
            end_ms,
            text,
        });
        cursor = start_idx;
    }
    spans.reverse();

    // Enforce strict timing invariants in integer ms (monotonicity, min_gap_ms, min_duration_ms).
    let mut prev_end_guard = 0i64;
    for idx in 0..spans.len() {
        if idx > 0 && spans[idx].start_ms < prev_end_guard {
            spans[idx].start_ms = prev_end_guard;
            spans[idx].end_ms = spans[idx].end_ms.max(spans[idx].start_ms);
        }

        if idx + 1 < spans.len() {
            let next_start = spans[idx + 1].start_ms;
            let max_end_with_gap = next_start.saturating_sub(min_gap_ms);

            if max_end_with_gap > spans[idx].start_ms {
                if spans[idx].end_ms > max_end_with_gap {
                    spans[idx].end_ms = max_end_with_gap;
                } else if spans[idx].end_ms - spans[idx].start_ms < min_dur_ms {
                    let target_end = spans[idx].start_ms.saturating_add(min_dur_ms);
                    spans[idx].end_ms = target_end.min(max_end_with_gap).max(spans[idx].end_ms);
                }
            } else {
                // Forced split where `next_start - start_ms <= min_gap_ms`:
                // never crush the cue to 0 ms; preserve strictly positive duration (>= 1 ms)
                // while keeping `end_ms <= next_start` whenever possible.
                let min_positive_end = spans[idx].start_ms.saturating_add(1);
                let cap = next_start.max(min_positive_end);
                spans[idx].end_ms = spans[idx].end_ms.clamp(min_positive_end, cap);
            }
        } else {
            let effective_min_dur = min_dur_ms.max(1);
            if spans[idx].end_ms - spans[idx].start_ms < effective_min_dur {
                spans[idx].end_ms = spans[idx].start_ms.saturating_add(effective_min_dur);
            }
        }

        prev_end_guard = spans[idx].end_ms;
    }

    spans
        .into_iter()
        .enumerate()
        .map(|(idx, span)| SentenceRecord {
            id: u32::try_from(idx + 1).unwrap_or(u32::MAX),
            text: span.text,
            start: Some(ms_to_seconds(span.start_ms)),
            end: Some(ms_to_seconds(span.end_ms)),
            speaker: None,
        })
        .collect()
}

/// Bridges small gaps between consecutive timed sentences without violating
/// Netflix Turkish TTSG's `min_gap_ms` (84 ms).
#[must_use]
pub fn apply_sentence_bridge(sentences: &[SentenceRecord], bridge_ms: u64) -> Vec<SentenceRecord> {
    let default_min_gap = TurkishProfile.subtitle_policy().min_gap_ms;
    apply_sentence_bridge_with_min_gap(sentences, bridge_ms, default_min_gap)
}

/// Bridges gaps between consecutive timed sentences while strictly honoring a
/// mode-specific `min_gap_ms` (e.g., `84` ms for Video/Film/Podcast, `40` ms for Music).
#[must_use]
pub fn apply_sentence_bridge_with_min_gap(
    sentences: &[SentenceRecord],
    bridge_ms: u64,
    min_gap_ms: u64,
) -> Vec<SentenceRecord> {
    let mut out = sentences.to_vec();
    let max_bridge = i64::try_from(bridge_ms).unwrap_or(i64::MAX);
    let min_gap = i64::try_from(min_gap_ms).unwrap_or(84);

    for i in 0..out.len().saturating_sub(1) {
        let (Some(cur_s), Some(cur_e), Some(next_s), Some(next_e)) = (
            out[i].start.and_then(seconds_to_ms),
            out[i].end.and_then(seconds_to_ms),
            out[i + 1].start.and_then(seconds_to_ms),
            out[i + 1].end.and_then(seconds_to_ms),
        ) else {
            continue;
        };

        if cur_e < cur_s || next_e < next_s {
            continue;
        }

        let gap_ms = next_s - cur_e;
        let max_allowed_end = next_s.saturating_sub(min_gap);

        if max_allowed_end > cur_s && gap_ms <= max_bridge.max(min_gap) {
            // Pull back if `< min_gap`, or chain down to `min_gap` if `<= bridge_ms`.
            out[i].end = Some(ms_to_seconds(max_allowed_end));
        } else if cur_e > next_s && next_s > cur_s {
            // Eliminate overlap without crushing a short cue down to 0 ms.
            out[i].end = Some(ms_to_seconds(next_s));
        }
    }

    out
}

/// Computes `(soft_char_limit, buffered_hard_limit, buffered_cpl)` for the natural-break buffer.
///
/// - When `hard_base_limit` is explicitly set (e.g. `YouTube = 75`, `Reels = 24`), cues ending at
///   punctuation or a natural breath pause may stretch up to `+15%` (`+4..+15` chars), capped at
///   the mode's line capacity (`preset_max_cpl * max_lines`) whenever `limit` is below that cap.
/// - When `hard_base_limit` is `None` (Mode Default), `cfg.base_char_limit` acts as the soft target
///   when below `max_cpl * max_lines` (e.g. Video/Podcast `75` soft target inside the `84` ceiling).
fn compute_char_buffer(
    cfg: &TimingPipelineConfig,
    hard_base_limit: Option<usize>,
    preset_max_cpl: usize,
) -> (Option<usize>, Option<usize>, usize) {
    if let Some(limit) = hard_base_limit {
        let extra = (limit.saturating_mul(NATURAL_BREAK_BUFFER_PCT) / 100).clamp(
            NATURAL_BREAK_BUFFER_MIN_CHARS,
            NATURAL_BREAK_BUFFER_MAX_CHARS,
        );
        let raw_buffered = limit.saturating_add(extra);
        if cfg.max_lines > 0 {
            let preset_total_cap = preset_max_cpl.saturating_mul(cfg.max_lines);
            let buffered = if limit <= preset_total_cap {
                raw_buffered.min(preset_total_cap)
            } else {
                raw_buffered
            };
            let buffered_cpl = buffered.div_ceil(cfg.max_lines).max(cfg.max_cpl);
            (Some(limit), Some(buffered), buffered_cpl)
        } else {
            (
                Some(limit),
                Some(raw_buffered),
                raw_buffered.max(cfg.max_cpl),
            )
        }
    } else if cfg.max_lines > 0 {
        let total_cap = cfg.max_cpl.saturating_mul(cfg.max_lines);
        let soft = if cfg.base_char_limit > 0 && cfg.base_char_limit < total_cap {
            Some(cfg.base_char_limit)
        } else {
            None
        };
        (soft, None, cfg.max_cpl)
    } else {
        (None, None, cfg.max_cpl)
    }
}

/// Returns true when the cue ending at `timed[end_idx - 1]` terminates on a genuine natural stop:
/// sentence-ending punctuation (`. ? ! …`, excluding Turkish ordinals/abbreviations), clause
/// punctuation (`, ; :`), or a clear breath pause (`>= 250 ms`) before the next word.
fn ends_at_natural_break(timed: &[TimedWord<'_>], end_idx: usize) -> bool {
    let Some(last) = end_idx.checked_sub(1).and_then(|idx| timed.get(idx)) else {
        return false;
    };
    if ends_sentence(last.text) || ends_clause(last.text) {
        return true;
    }
    if let Some(next) = timed.get(end_idx) {
        return next.start_ms - last.end_ms >= NATURAL_BREAK_GAP_MS;
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn cue_cost(
    words: &[TimedWord<'_>],
    raw_len: usize,
    dur_ms: i64,
    min_dur_ms: i64,
    max_dur_ms: i64,
    cfg: &TimingPipelineConfig,
    active_cpl: usize,
    soft_char_limit: Option<usize>,
    ends_natural: bool,
) -> f64 {
    let mut cost = 120.0;

    // Duration comfort penalties.
    if dur_ms < min_dur_ms {
        let shortfall = (min_dur_ms - dur_ms) as f64;
        cost += (shortfall / 100.0) * 14.0;
    } else if dur_ms > (max_dur_ms * 85) / 100 {
        let over = (dur_ms - (max_dur_ms * 85) / 100) as f64;
        cost += (over / 500.0).powi(2) * 20.0;
    }

    // Soft character target + natural-break buffer zone (e.g. Video 75 soft -> 84 natural break).
    if let Some(soft) = soft_char_limit
        && raw_len > soft
    {
        let over = (raw_len - soft) as f64;
        if ends_natural {
            // Gentle nudge so complete sentences/clauses/breaths stay intact without stranding 1 word.
            cost += over * 3.0;
        } else {
            // Stronger discouragement against bloating arbitrary mid-phrase cuts past the target.
            cost += 80.0 + over * 14.0;
        }
    }

    // Reading speed (CPS) penalty — bounded linear curve so fast natural speech
    // (20–26 CPS) never overrides sentence punctuation or rips phrases in half.
    let eff_dur_s = (dur_ms.max(200) as f64) / 1000.0;
    let cps = (raw_len as f64) / eff_dur_s;
    let max_cps = f64::from(cfg.max_cps);
    if cps > max_cps {
        let excess = (cps - max_cps).min(12.0);
        cost += 20.0 + excess * 12.0;
    }

    // Two-line visual balance cost.
    if cfg.max_lines >= 2 && raw_len > active_cpl {
        if let Some((_k, split_cost)) = best_two_line_split(words, active_cpl) {
            cost += split_cost * 0.25;
        } else {
            cost += 500.0;
        }
    }

    // Strongly discourage lone non-terminal orphan cues (e.g. "O" | "yüzden...").
    if words.len() == 1 && !ends_sentence(words[0].text) {
        let char_len = words[0].text.chars().count();
        if char_len <= 2
            || is_turkish_leading_binder(words[0].text)
            || is_turkish_conjunction(words[0].text)
        {
            cost += 750.0;
        } else if dur_ms < 250 || char_len <= 4 {
            cost += 420.0;
        }
    }

    // Internal silences and internal sentence endings inside the same cue.
    let last_ends_sentence = words.last().is_some_and(|w| ends_sentence(w.text));
    for k in 0..words.len().saturating_sub(1) {
        let gap_ms = (words[k + 1].start_ms - words[k].end_ms).max(0);
        if gap_ms > 500 {
            cost += 320.0 + ((gap_ms - 500) as f64) * 1.2;
        }
        if ends_sentence(words[k].text) {
            cost += 280.0;
            if gap_ms > 150 {
                cost += 260.0;
            }
            // Heavily penalize appending an unfinished next sentence onto a finished one.
            if !last_ends_sentence {
                cost += 700.0;
            }
        }
    }

    cost
}

fn boundary_cost(left: &TimedWord<'_>, right: &TimedWord<'_>, min_gap_ms: i64) -> f64 {
    let gap_ms = (right.start_ms - left.end_ms).max(0);
    let mut cost = 0.0;

    if is_non_terminal_turkish_dot(left.text) {
        // Strong guard: NEVER break "3. | videosu", "1. | bölümde", "Dr. | Ali", "vb. | şeyler".
        cost += 600.0;
    } else if ends_sentence(left.text) {
        cost -= 320.0;
        if gap_ms > 150 {
            cost -= 140.0;
        }
    } else if ends_clause(left.text) {
        cost -= 95.0;
    } else if is_turkish_converb(left.text) {
        cost -= 45.0;
    } else if is_turkish_postposition(left.text) {
        cost -= 35.0;
    } else if is_turkish_conjunction(right.text) {
        cost -= 45.0;
    } else if is_turkish_conjunction(left.text) {
        cost += 160.0;
    }

    if !ends_sentence(left.text) && !ends_clause(left.text) {
        if is_turkish_leading_binder(left.text) && gap_ms < 350 {
            // Keep Turkish determiners/modifiers attached ("O yüzden", "bu uygulama", "bir fark").
            cost += 280.0;
        }
        if gap_ms < min_gap_ms {
            cost += 140.0;
        }
    }

    if is_turkish_question_particle(right.text) || is_turkish_separate_particle(right.text) {
        cost += 260.0;
    }
    if is_numeric_token(left.text) && !ends_sentence(left.text) && !ends_clause(left.text) {
        cost += 180.0;
    }

    if gap_ms >= 500 {
        cost -= 260.0 + ((gap_ms.min(2000) - 500) as f64) * 0.2;
    } else if gap_ms >= 250 {
        cost -= 110.0;
    } else if gap_ms >= 100 {
        cost -= 30.0;
    }

    cost
}

fn wrap_cue_lines(words: &[TimedWord<'_>], max_cpl: usize, max_lines: usize) -> String {
    if words.is_empty() {
        return String::new();
    }
    if max_lines <= 1 || joined_char_len(words) <= max_cpl {
        return join_words(words);
    }
    if max_lines == 2 {
        if let Some((k, _)) = best_two_line_split(words, max_cpl) {
            return format!("{}\n{}", join_words(&words[..k]), join_words(&words[k..]));
        }
        return join_words(words);
    }

    // Fallback for max_lines > 2: greedy wrap capped strictly at `max_lines`.
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for w in words {
        let w_len = w.text.chars().count();
        let cur_len = current.chars().count();
        if current.is_empty() {
            current.push_str(w.text);
        } else if cur_len + 1 + w_len <= max_cpl || lines.len() + 1 >= max_lines {
            current.push(' ');
            current.push_str(w.text);
        } else {
            lines.push(current);
            current = w.text.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines.join("\n")
}

fn best_two_line_split(words: &[TimedWord<'_>], max_cpl: usize) -> Option<(usize, f64)> {
    if words.len() < 2 {
        return None;
    }

    let mut best: Option<(usize, f64)> = None;
    for k in 1..words.len() {
        let l1 = joined_char_len(&words[..k]);
        let l2 = joined_char_len(&words[k..]);
        let overflow1 = l1.saturating_sub(max_cpl);
        let overflow2 = l2.saturating_sub(max_cpl);

        let mut cost = (overflow1 + overflow2) as f64 * 10_000.0;
        let diff = l1 as f64 - l2 as f64;
        cost += diff * diff * 1.5;
        if l1 > l2 {
            cost += (l1 - l2) as f64 * 0.8;
        }

        // Anti-orphan: avoid leaving a single dangling word on line 1 or line 2.
        if words.len() >= 3 && (k == 1 || k == words.len() - 1) {
            cost += 350.0;
            let lone_len = if k == 1 { l1 } else { l2 };
            if lone_len <= 8 {
                cost += 150.0;
            }
        }

        let left = &words[k - 1].text;
        let right = &words[k].text;

        if is_non_terminal_turkish_dot(left) {
            cost += 600.0;
        } else if ends_sentence(left) {
            cost -= 120.0;
        } else if ends_clause(left) {
            cost -= 80.0;
        } else if is_turkish_converb(left) {
            cost -= 50.0;
        } else if is_turkish_postposition(left) {
            cost -= 30.0;
        }

        if is_turkish_conjunction(left) {
            cost += 250.0;
        } else if is_turkish_conjunction(right) {
            cost -= 60.0;
        }

        if is_turkish_question_particle(right) || is_turkish_separate_particle(right) {
            cost += 300.0;
        }
        if is_numeric_token(left) {
            cost += 220.0;
        }

        match best {
            Some((_, best_cost)) if cost >= best_cost => {}
            _ => best = Some((k, cost)),
        }
    }

    best
}

fn can_fit_in_lines(words: &[TimedWord<'_>], max_cpl: usize, max_lines: usize) -> bool {
    if words.is_empty() {
        return true;
    }
    let mut lines = 1usize;
    let mut line_len = 0usize;

    for w in words {
        let wl = w.text.chars().count();
        if wl > max_cpl {
            return false;
        }
        if line_len == 0 {
            line_len = wl;
        } else if line_len + 1 + wl <= max_cpl {
            line_len += 1 + wl;
        } else {
            lines += 1;
            if lines > max_lines {
                return false;
            }
            line_len = wl;
        }
    }
    true
}

fn joined_char_len(words: &[TimedWord<'_>]) -> usize {
    if words.is_empty() {
        return 0;
    }
    let chars: usize = words.iter().map(|w| w.text.chars().count()).sum();
    chars + words.len() - 1
}

fn join_words(words: &[TimedWord<'_>]) -> String {
    let mut out = String::new();
    for (idx, w) in words.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        out.push_str(w.text);
    }
    out
}

fn is_non_terminal_turkish_dot(token: &str) -> bool {
    let cleaned = strip_surrounding_quotes_and_parens(token);
    let profile = TurkishProfile;
    if profile.is_non_terminal_dot(cleaned) {
        return true;
    }
    let lowered = tr_to_lowercase(cleaned);
    if profile.is_non_terminal_dot(&lowered) {
        return true;
    }
    let Some(stem) = lowered.strip_suffix('.') else {
        return false;
    };
    EXTRA_TR_ABBREVIATIONS.contains(&stem)
}

fn ends_sentence(token: &str) -> bool {
    let cleaned = strip_surrounding_quotes_and_parens(token);
    if cleaned.is_empty() {
        return false;
    }
    if cleaned.ends_with('?') || cleaned.ends_with('!') || cleaned.ends_with('…') {
        return true;
    }
    if cleaned.ends_with("...") {
        return true;
    }
    if cleaned.ends_with('.') {
        return !is_non_terminal_turkish_dot(cleaned);
    }
    false
}

fn ends_clause(token: &str) -> bool {
    let cleaned = strip_surrounding_quotes_and_parens(token);
    cleaned.ends_with(',') || cleaned.ends_with(';') || cleaned.ends_with(':')
}

fn strip_surrounding_quotes_and_parens(token: &str) -> &str {
    token
        .trim_start_matches(['"', '\'', '“', '‘', '(', '[', '«'])
        .trim_end_matches(['"', '\'', '”', '’', ')', ']', '»'])
}

fn strip_all_punct_lower(token: &str) -> String {
    let trimmed = token.trim_matches(|c: char| !c.is_alphanumeric());
    tr_to_lowercase(trimmed)
}

fn is_turkish_leading_binder(token: &str) -> bool {
    matches!(
        strip_all_punct_lower(token).as_str(),
        "o" | "bu" | "şu" | "bir" | "her" | "en" | "hiç" | "pek" | "çok"
    )
}

fn is_turkish_conjunction(token: &str) -> bool {
    matches!(
        strip_all_punct_lower(token).as_str(),
        "ve" | "ama"
            | "fakat"
            | "çünkü"
            | "veya"
            | "lakin"
            | "ancak"
            | "yoksa"
            | "hem"
            | "and"
            | "but"
            | "or"
            | "so"
            | "because"
            | "while"
    )
}

fn is_turkish_question_particle(token: &str) -> bool {
    matches!(
        strip_all_punct_lower(token).as_str(),
        "mı" | "mi"
            | "mu"
            | "mü"
            | "mıyım"
            | "miyim"
            | "muyum"
            | "müyüm"
            | "mısın"
            | "misin"
            | "musun"
            | "müsün"
            | "mıyız"
            | "miyiz"
            | "muyuz"
            | "müyüz"
            | "mısınız"
            | "misiniz"
            | "musunuz"
            | "müsünüz"
    )
}

fn is_turkish_separate_particle(token: &str) -> bool {
    matches!(strip_all_punct_lower(token).as_str(), "de" | "da" | "ki")
}

fn is_turkish_converb(token: &str) -> bool {
    let lower = strip_all_punct_lower(token);
    if lower.chars().count() < 5 {
        return false;
    }
    lower.ends_with("ıp")
        || lower.ends_with("ip")
        || lower.ends_with("up")
        || lower.ends_with("üp")
        || lower.ends_with("erek")
        || lower.ends_with("arak")
}

fn is_turkish_postposition(token: &str) -> bool {
    matches!(
        strip_all_punct_lower(token).as_str(),
        "için" | "göre" | "sonra" | "önce" | "kadar" | "karşı" | "gibi" | "üzere" | "rağmen"
    )
}

fn is_numeric_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| matches!(c, '%' | '$' | '€' | '₺' | ',' | '.'));
    !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::ContentMode;

    #[test]
    fn forced_rapid_splits_never_produce_zero_ms_cues_or_overlaps() {
        let preset = ContentMode::Video.preset();
        let overrides = TimingOverrides {
            max_words: Some(1),
            ..TimingOverrides::default()
        };
        let words = vec![
            WordRecord::from_raw(1, "hızlı".into(), Some(1.000), Some(1.040), Some(0.9)),
            WordRecord::from_raw(2, "geçiş".into(), Some(1.050), Some(1.090), Some(0.9)),
            WordRecord::from_raw(3, "aynı".into(), Some(1.090), Some(1.090), Some(0.9)),
            WordRecord::from_raw(4, "son".into(), Some(1.090), Some(1.500), Some(0.9)),
        ];

        let cues = segment_miller_2_with_overrides(&words, &preset, &overrides);
        assert_eq!(cues.len(), 4);
        let bridged =
            apply_sentence_bridge_with_min_gap(&cues, preset.sentence_bridge_ms, preset.min_gap_ms);

        for list in [&cues, &bridged] {
            for (idx, cue) in list.iter().enumerate() {
                let s = cue.start.unwrap_or(0.0);
                let e = cue.end.unwrap_or(0.0);
                assert!(
                    e > s,
                    "cue {} has non-positive duration: {s}..{e} ('{}')",
                    cue.id,
                    cue.text
                );
                if idx > 0 {
                    let prev_e = list[idx - 1].end.unwrap_or(0.0);
                    assert!(
                        s >= prev_e,
                        "cue {} overlaps previous cue: {prev_e} > {s}",
                        cue.id
                    );
                }
            }
        }
    }
}
