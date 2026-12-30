use unicode_normalization::UnicodeNormalization;
use whixpi_core::{ContentMode, GlossaryEntry, LanguageCode, WordRecord};

use crate::casing::{is_apostrophe, is_word_char, match_initial_case, tr_to_lowercase};
use crate::glossary::{
    CompiledPhraseEntry, apply_glossary_with_protected_ranges,
    apply_glossary_with_protected_ranges_for_language, collapse_combining_dot_nfc_string,
    compile_phrase_entries_for_language,
};
use crate::grammar::{
    colloquial_fix, is_protected_tech_term, lexicalized_ki_pair, safe_spelling_fix,
};
use crate::itn::{
    ItnToken, is_currency_unit, parse_number_run_itn, parse_word_number_value_itn, peel_punct,
};
use crate::resolve_language;

/// Maximum lookahead window passed into `itn.rs` (covers `"yüzde"` + up to 4-word
/// cardinal numbers `0..=999`, plus a following token for ordinal-dot disambiguation).
const ITN_LOOKAHEAD: usize = 7;

/// Normalizes a sequence of timed `WordRecord`s for live transcription pipelines
/// without losing word-level timestamps or leaking whitespace into any `WordRecord.word`.
///
/// Rules applied in priority order at each position:
/// 1. Multi-word glossary phrases (2+ consecutive words, longest match first).
///    - Same token count preserves each word's exact original timestamp.
///    - `N -> 1` merges `start = first.start`, `end = last.end`, `alignment_score = min(scores)`.
///    - `N -> M` (`M > 1`, `M != N`) distributes the merged span proportionally by word length.
/// 2. Single-word glossary entries (including Turkish apostrophe suffixes, NFC, and `whole_word: false`).
/// 3. Unambiguous lexicalized `ki` pairs (`"madem", "ki"` -> `"mademki"`).
/// 4. Narrow Turkish ITN (`"yüzde", "yirmi"` -> `"%20"`, `"yirmi", "dolar"` -> `["20", "dolar"]`,
///    `"on", "beş", "lira"` -> `["15", "lira"]` keeping currency timestamps intact).
/// 5. Safe Turkish spelling fixes (all modes) and colloquial fixes (`Video`/`Podcast` modes).
///    Multi-word splits (`"herşey"` -> `["her", "şey"]`) split valid time spans proportionally
///    by character length and leave missing/invalid timings unfabricated.
///
/// Returned records are re-indexed sequentially starting at `1`, contain no empty words,
/// and never contain whitespace inside `word`.
#[must_use]
pub fn normalize_word_sequence(
    words: &[WordRecord],
    mode: ContentMode,
    glossary: &[GlossaryEntry],
) -> Vec<WordRecord> {
    normalize_word_sequence_for_language(words, LanguageCode::Tr, mode, glossary)
}

/// Language-aware sequence normalization preserving word timestamps strictly.
///
/// - `LanguageCode::Tr`: full Turkish pipeline (phrase/single glossary with Turkish
///   apostrophe suffixes, lexicalized `ki` join, narrow Turkish ITN, safe spelling &
///   mode-aware colloquial fixes).
/// - `LanguageCode::En`: clean NFC/spacing, user glossary with standard Unicode
///   (non-Turkish) case folding and strict whole-word boundaries (no Turkish apostrophe
///   suffix transparency), and conservative English capitalization preservation.
///   Skips all Turkish ITN, Turkish `ki` joins, and Turkish grammar/spelling rules.
/// - `LanguageCode::Auto`: resolves between `Tr` and `En` from the joined token text.
#[must_use]
pub fn normalize_word_sequence_for_language(
    words: &[WordRecord],
    language: LanguageCode,
    mode: ContentMode,
    glossary: &[GlossaryEntry],
) -> Vec<WordRecord> {
    normalize_word_sequence_for_language_tracked(words, language, mode, glossary).0
}

/// Same as [`normalize_word_sequence_for_language`], plus a boolean indicating whether any
/// word merge, split, or drop changed the 1-to-1 token topology (even when merges and splits
/// cancel out to yield the same output length).
#[must_use]
pub(crate) fn normalize_word_sequence_for_language_tracked(
    words: &[WordRecord],
    language: LanguageCode,
    mode: ContentMode,
    glossary: &[GlossaryEntry],
) -> (Vec<WordRecord>, bool) {
    if words.is_empty() {
        return (Vec::new(), false);
    }

    let resolved = match language {
        LanguageCode::Auto => {
            let joined = words
                .iter()
                .map(|w| w.word.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            resolve_language(LanguageCode::Auto, &joined)
        }
        other => other,
    };
    let is_tr = !matches!(resolved, LanguageCode::En);

    let (expanded, mut topology_changed) = pre_split_and_nfc_for_language(words, is_tr);
    if expanded.is_empty() {
        return (Vec::new(), true);
    }

    let phrase_entries = compile_phrase_entries_for_language(glossary, resolved);
    let preserve_colloquial = mode.preset().colloquial_preserve;
    let mut out: Vec<WordRecord> = Vec::with_capacity(expanded.len());
    let mut idx = 0usize;

    while idx < expanded.len() {
        // 1. Multi-word glossary match (2+ consecutive tokens, longest first).
        if let Some((consumed, replacements)) =
            try_match_phrase_glossary(&expanded, idx, &phrase_entries, resolved)
        {
            if replacements.len() != consumed {
                topology_changed = true;
            }
            if !replacements.is_empty() {
                emit_span_replacement(&expanded[idx..idx + consumed], replacements, &mut out);
            }
            idx += consumed;
            continue;
        }

        // 2. Single-word glossary match.
        let (gloss_text, protected_ranges) = apply_glossary_with_protected_ranges_for_language(
            &expanded[idx].word,
            glossary,
            resolved,
        );
        if !protected_ranges.is_empty() {
            let parts: Vec<String> = gloss_text
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect();
            if parts.len() != 1 {
                topology_changed = true;
            }
            emit_single_replacement(&expanded[idx], parts, &mut out);
            idx += 1;
            continue;
        }

        if is_tr {
            // 3. Unambiguous lexicalized two-token `ki` joins ("madem", "ki" -> "mademki").
            if let Some(joined_record) = try_merge_lexicalized_ki(&expanded, idx, glossary) {
                topology_changed = true;
                out.push(joined_record);
                idx += 2;
                continue;
            }

            // 4. Multi-word narrow Turkish ITN (reusing `itn.rs` number parsers).
            let before_len = out.len();
            if let Some(consumed) = try_apply_sequence_itn(&expanded, idx, glossary, &mut out) {
                if out.len().saturating_sub(before_len) != consumed {
                    topology_changed = true;
                }
                idx += consumed;
                continue;
            }

            // 5. Single-word conservative spelling / mode-aware colloquial normalization.
            if let Some(parts) = try_single_word_grammar(&expanded[idx].word, preserve_colloquial) {
                if parts.len() != 1 {
                    topology_changed = true;
                }
                emit_single_replacement(&expanded[idx], parts, &mut out);
                idx += 1;
                continue;
            }
        } else if let Some(en_word) = normalize_english_token_casing(&expanded[idx].word) {
            let mut rec = expanded[idx].clone();
            rec.word = en_word;
            out.push(rec);
            idx += 1;
            continue;
        }

        out.push(expanded[idx].clone());
        idx += 1;
    }

    for (pos, record) in out.iter_mut().enumerate() {
        record.id = u32::try_from(pos + 1).unwrap_or(u32::MAX);
    }

    (out, topology_changed)
}

/// Applies conservative English casing preservation to a single token:
/// only promotes standalone lowercase pronoun `"i"` (not `"i."`) and standard
/// contractions (`"i'm"`, `"i've"`, `"i'll"`, `"i'd"`), keeping `"Dr."`, `"Mr."`,
/// `"v1.0"`, `"don't"`, `"it's"`, acronyms, and mixed-case names untouched.
#[must_use]
pub(crate) fn normalize_english_token_casing(token: &str) -> Option<String> {
    let lead_len = token
        .char_indices()
        .find(|(_, c)| is_word_char(*c))
        .map_or(token.len(), |(i, _)| i);
    let after_lead = &token[lead_len..];
    let core_end = after_lead
        .char_indices()
        .rev()
        .find(|(_, c)| is_word_char(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let core = &after_lead[..core_end];
    let trail = &after_lead[core_end..];
    let lead = &token[..lead_len];

    // Do not touch abbreviation-like "i." (e.g., roman numeral or broken "i.e.").
    if core == "i" && trail.starts_with('.') {
        return None;
    }

    let replacement = match core {
        "i" => "I",
        "i'm" => "I'm",
        "i've" => "I've",
        "i'll" => "I'll",
        "i'd" => "I'd",
        "i’m" => "I’m",
        "i’ve" => "I’ve",
        "i’ll" => "I’ll",
        "i’d" => "I’d",
        _ => return None,
    };
    Some(format!("{lead}{replacement}{trail}"))
}

fn pre_split_and_nfc_for_language(words: &[WordRecord], is_tr: bool) -> (Vec<WordRecord>, bool) {
    let mut expanded = Vec::with_capacity(words.len());
    let mut topology_changed = false;
    for word in words {
        let normalized = if is_tr {
            collapse_combining_dot_nfc_string(&word.word)
        } else {
            word.word.nfc().collect()
        };
        let parts: Vec<String> = normalized
            .split_whitespace()
            .map(ToOwned::to_owned)
            .collect();
        match parts.len() {
            0 => {
                topology_changed = true;
            }
            1 => {
                let mut cloned = word.clone();
                if let Some(single) = parts.into_iter().next() {
                    cloned.word = single;
                }
                expanded.push(cloned);
            }
            _ => {
                topology_changed = true;
                split_record_proportionally(word, &parts, &mut expanded);
            }
        }
    }
    (expanded, topology_changed)
}

fn try_match_phrase_glossary(
    words: &[WordRecord],
    start: usize,
    entries: &[CompiledPhraseEntry],
    language: LanguageCode,
) -> Option<(usize, Vec<String>)> {
    let allow_tr_apostrophe = !matches!(language, LanguageCode::En);
    for entry in entries {
        let pat_len = entry.tokens.len();
        if start + pat_len > words.len() {
            continue;
        }
        let mut first_lead = "";
        let mut last_suffix = "";
        let mut last_trail = "";
        let mut all_match = true;

        for offset in 0..pat_len {
            let parts =
                peel_word_parts_for_language(&words[start + offset].word, allow_tr_apostrophe);
            if parts.stem.is_empty() {
                all_match = false;
                break;
            }
            let is_first = offset == 0;
            let is_last = offset + 1 == pat_len;
            if (!is_first && !parts.lead.is_empty())
                || (!is_last && (!parts.suffix.is_empty() || !parts.trail.is_empty()))
            {
                all_match = false;
                break;
            }
            if !entry.matches_stem_for_language(parts.stem, offset, language) {
                all_match = false;
                break;
            }
            if is_first {
                first_lead = parts.lead;
            }
            if is_last {
                last_suffix = parts.suffix;
                last_trail = parts.trail;
            }
        }

        if !all_match {
            continue;
        }

        let mut replacements = entry.replacement_tokens.clone();
        if let Some(first_rep) = replacements.first_mut()
            && !first_lead.is_empty()
        {
            first_rep.insert_str(0, first_lead);
        }
        if let Some(last_rep) = replacements.last_mut() {
            if !last_suffix.is_empty() {
                last_rep.push_str(last_suffix);
            }
            if !last_trail.is_empty() {
                last_rep.push_str(last_trail);
            }
        }
        return Some((pat_len, replacements));
    }
    None
}

fn try_merge_lexicalized_ki(
    words: &[WordRecord],
    idx: usize,
    glossary: &[GlossaryEntry],
) -> Option<WordRecord> {
    let first = words.get(idx)?;
    let second = words.get(idx + 1)?;
    let p0 = peel_word_parts(&first.word);
    let p1 = peel_word_parts(&second.word);

    if p0.stem.is_empty()
        || p1.stem.is_empty()
        || !p0.suffix.is_empty()
        || !p0.trail.is_empty()
        || !p1.lead.is_empty()
        || !p1.suffix.is_empty()
    {
        return None;
    }
    if is_protected_tech_term(p0.stem)
        || is_protected_tech_term(p1.stem)
        || token_matches_glossary(&second.word, glossary)
    {
        return None;
    }

    let first_lower = tr_to_lowercase(p0.stem);
    let next_lower = tr_to_lowercase(p1.stem);
    let joined = lexicalized_ki_pair(&first_lower, &next_lower)?;
    let cased = match_initial_case(p0.stem, joined);
    let text = format!("{}{cased}{}", p0.lead, p1.trail);
    Some(merge_word_records(&words[idx..idx + 2], text))
}

fn try_apply_sequence_itn(
    words: &[WordRecord],
    idx: usize,
    glossary: &[GlossaryEntry],
    out: &mut Vec<WordRecord>,
) -> Option<usize> {
    let end = (idx + ITN_LOOKAHEAD).min(words.len());
    let itn_tokens: Vec<ItnToken<'_>> = words[idx..end]
        .iter()
        .enumerate()
        .map(|(offset, w)| ItnToken {
            slice: &w.word,
            protected: offset > 0 && token_matches_glossary(&w.word, glossary),
        })
        .collect();

    let first_tok = itn_tokens.first()?;
    let (lead, core, trail) = peel_punct(first_tok.slice);
    if !lead.is_empty() {
        return None;
    }
    let core_lower = tr_to_lowercase(core);

    // Pattern 1: "yüzde" + cardinal number words/digits -> single merged "%<N>" record.
    if trail.is_empty()
        && core_lower == "yüzde"
        && itn_tokens.len() > 1
        && let Some((digits, consumed, tail_punct)) = parse_number_run_itn(&itn_tokens, 1)
    {
        let total = 1 + consumed;
        let text = format!("%{digits}{tail_punct}");
        out.push(merge_word_records(&words[idx..idx + total], text));
        return Some(total);
    }

    // Pattern 2: cardinal number words >= 10 + currency unit -> ["<N>", "<currency>"].
    // Number words merge into one record; the currency word keeps its own exact timestamp.
    if let Some((value, consumed, trail_after_num)) = parse_word_number_value_itn(&itn_tokens, 0)
        && value >= 10
        && trail_after_num.is_empty()
        && let Some(unit_tok) = itn_tokens.get(consumed)
        && !unit_tok.protected
    {
        let (u_lead, u_core, u_trail) = peel_punct(unit_tok.slice);
        let u_lower = tr_to_lowercase(u_core);
        if u_lead.is_empty() && is_currency_unit(&u_lower) {
            let num_text = value.to_string();
            if consumed == 1 {
                let mut num_rec = words[idx].clone();
                num_rec.word = num_text;
                out.push(num_rec);
            } else {
                out.push(merge_word_records(&words[idx..idx + consumed], num_text));
            }
            let mut unit_rec = words[idx + consumed].clone();
            unit_rec.word = format!("{u_core}{u_trail}");
            out.push(unit_rec);
            return Some(consumed + 1);
        }
    }

    None
}

fn try_single_word_grammar(word: &str, preserve_colloquial: bool) -> Option<Vec<String>> {
    let parts = peel_word_parts(word);
    if parts.stem.is_empty() || is_protected_tech_term(parts.stem) {
        return None;
    }
    let lower = tr_to_lowercase(parts.stem);
    let replacement = safe_spelling_fix(&lower).or_else(|| {
        if preserve_colloquial {
            None
        } else {
            colloquial_fix(&lower)
        }
    })?;
    let cased = match_initial_case(parts.stem, replacement);
    let mut tokens: Vec<String> = cased.split_whitespace().map(ToOwned::to_owned).collect();
    if let Some(first_tok) = tokens.first_mut()
        && !parts.lead.is_empty()
    {
        first_tok.insert_str(0, parts.lead);
    }
    if let Some(last_tok) = tokens.last_mut() {
        if !parts.suffix.is_empty() {
            last_tok.push_str(parts.suffix);
        }
        if !parts.trail.is_empty() {
            last_tok.push_str(parts.trail);
        }
    }
    Some(tokens)
}

fn token_matches_glossary(word: &str, glossary: &[GlossaryEntry]) -> bool {
    if glossary.is_empty() {
        return false;
    }
    !apply_glossary_with_protected_ranges(word, glossary)
        .1
        .is_empty()
}

fn emit_single_replacement(orig: &WordRecord, parts: Vec<String>, out: &mut Vec<WordRecord>) {
    match parts.len() {
        0 => {}
        1 => {
            let mut rec = orig.clone();
            if let Some(single) = parts.into_iter().next() {
                rec.word = single;
            }
            out.push(rec);
        }
        _ => split_record_proportionally(orig, &parts, out),
    }
}

fn emit_span_replacement(
    slice: &[WordRecord],
    replacements: Vec<String>,
    out: &mut Vec<WordRecord>,
) {
    if replacements.is_empty() {
        return;
    }
    if replacements.len() == slice.len() {
        for (orig, rep) in slice.iter().zip(replacements) {
            let mut rec = orig.clone();
            rec.word = rep;
            out.push(rec);
        }
        return;
    }
    if replacements.len() == 1 {
        if let Some(single) = replacements.into_iter().next() {
            out.push(merge_word_records(slice, single));
        }
        return;
    }
    let envelope = merge_word_records(slice, String::new());
    split_record_proportionally(&envelope, &replacements, out);
}

fn merge_word_records(slice: &[WordRecord], text: String) -> WordRecord {
    let start = slice.first().and_then(|w| w.start);
    let end = slice.last().and_then(|w| w.end);
    let score = merged_score(slice);
    WordRecord::from_raw(0, text, start, end, score)
}

fn merged_score(slice: &[WordRecord]) -> Option<f64> {
    let mut min_score: Option<f64> = None;
    for w in slice {
        let s = w.alignment_score?;
        if !s.is_finite() {
            return None;
        }
        min_score = Some(match min_score {
            Some(cur) => cur.min(s),
            None => s,
        });
    }
    min_score
}

fn split_record_proportionally(orig: &WordRecord, parts: &[String], out: &mut Vec<WordRecord>) {
    if parts.is_empty() {
        return;
    }
    if parts.len() == 1 {
        let mut rec = orig.clone();
        rec.word = parts[0].clone();
        out.push(rec);
        return;
    }

    match (orig.start, orig.end) {
        (Some(s), Some(e)) if s.is_finite() && e.is_finite() && s >= 0.0 && e >= s => {
            let weights: Vec<usize> = parts.iter().map(|p| token_weight(p)).collect();
            let total_weight: usize = weights.iter().sum::<usize>().max(1);
            let start_r = round3(s);
            let end_r = round3(e);
            let mut prev = start_r;
            let mut cum = 0usize;

            for (i, (part, weight)) in parts.iter().zip(weights).enumerate() {
                cum += weight;
                let next = if i + 1 == parts.len() {
                    end_r
                } else {
                    let frac = cum as f64 / total_weight as f64;
                    round3(s + (e - s) * frac).clamp(prev, end_r)
                };
                out.push(WordRecord::from_raw(
                    0,
                    part.clone(),
                    Some(prev),
                    Some(next),
                    orig.alignment_score,
                ));
                prev = next;
            }
        }
        (Some(s), None) => {
            for (i, part) in parts.iter().enumerate() {
                let start = if i == 0 { Some(s) } else { None };
                out.push(WordRecord::from_raw(
                    0,
                    part.clone(),
                    start,
                    None,
                    orig.alignment_score,
                ));
            }
        }
        (None, Some(e)) => {
            let last_idx = parts.len() - 1;
            for (i, part) in parts.iter().enumerate() {
                let end = if i == last_idx { Some(e) } else { None };
                out.push(WordRecord::from_raw(
                    0,
                    part.clone(),
                    None,
                    end,
                    orig.alignment_score,
                ));
            }
        }
        _ => {
            for (i, part) in parts.iter().enumerate() {
                if i == 0 {
                    let mut first = orig.clone();
                    first.word = part.clone();
                    out.push(first);
                } else {
                    out.push(WordRecord::from_raw(
                        0,
                        part.clone(),
                        None,
                        None,
                        orig.alignment_score,
                    ));
                }
            }
        }
    }
}

fn token_weight(token: &str) -> usize {
    let word_chars = token.chars().filter(|c| is_word_char(*c)).count();
    if word_chars > 0 {
        word_chars
    } else {
        token.chars().count().max(1)
    }
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

struct WordParts<'a> {
    lead: &'a str,
    stem: &'a str,
    suffix: &'a str,
    trail: &'a str,
}

fn peel_word_parts(token: &str) -> WordParts<'_> {
    peel_word_parts_for_language(token, true)
}

fn peel_word_parts_for_language(token: &str, peel_apostrophe_suffix: bool) -> WordParts<'_> {
    let lead_len = token
        .char_indices()
        .find(|(_, c)| is_word_char(*c))
        .map_or(token.len(), |(i, _)| i);
    let after_lead = &token[lead_len..];
    let core_end = after_lead
        .char_indices()
        .rev()
        .find(|(_, c)| is_word_char(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let core = &after_lead[..core_end];
    let trail = &after_lead[core_end..];

    let apostrophe_pos = if peel_apostrophe_suffix {
        core.char_indices().rev().find_map(|(pos, ch)| {
            if !is_apostrophe(ch) {
                return None;
            }
            let before = &core[..pos];
            let after = &core[pos + ch.len_utf8()..];
            if before.chars().any(is_word_char) && after.chars().next().is_some_and(is_word_char) {
                Some(pos)
            } else {
                None
            }
        })
    } else {
        None
    };

    let (stem, suffix) = match apostrophe_pos {
        Some(pos) => (&core[..pos], &core[pos..]),
        None => (core, ""),
    };

    WordParts {
        lead: &token[..lead_len],
        stem,
        suffix,
        trail,
    }
}
