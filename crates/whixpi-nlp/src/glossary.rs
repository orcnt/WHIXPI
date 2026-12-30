use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use whixpi_core::{GlossaryEntry, LanguageCode};

use crate::casing::{is_apostrophe, is_word_char, tr_lower_char};
use crate::grammar::is_protected_tech_term;

/// Applies user glossary replacements using Turkish-aware case folding and
/// longest-match priority.
#[must_use]
pub fn apply_glossary(text: &str, glossary: &[GlossaryEntry]) -> String {
    apply_glossary_with_protected_ranges(text, glossary).0
}

/// Applies glossary replacements and returns the replaced char-range indices
/// (in the returned NFC string) so downstream grammar/ITN passes never overwrite
/// explicit user dictionary outputs.
#[must_use]
pub(crate) fn apply_glossary_with_protected_ranges(
    text: &str,
    glossary: &[GlossaryEntry],
) -> (String, Vec<Range<usize>>) {
    apply_glossary_with_protected_ranges_for_language(text, glossary, LanguageCode::Tr)
}

/// Language-aware glossary replacement returning replaced char-range indices.
///
/// - `LanguageCode::Tr`: Turkish case folding (`I -> ı`, `İ -> i`), NFC combining-dot
///   folding, ASCII tech-term fallback, and Turkish apostrophe suffix boundaries.
/// - `LanguageCode::En` (and non-Turkish fallback): standard Unicode NFC and
///   lowercase folding (`I -> i`, never `ı`), strict whole-word boundaries (no
///   Turkish apostrophe suffix transparency).
#[must_use]
pub(crate) fn apply_glossary_with_protected_ranges_for_language(
    text: &str,
    glossary: &[GlossaryEntry],
    language: LanguageCode,
) -> (String, Vec<Range<usize>>) {
    let is_tr = !matches!(language, LanguageCode::En);
    let source_chars: Vec<char> = normalize_chars_for_language(text, is_tr);
    if source_chars.is_empty() || glossary.is_empty() {
        return (source_chars.into_iter().collect(), Vec::new());
    }

    let mut compiled: Vec<CompiledEntry> = glossary
        .iter()
        .filter_map(|entry| {
            let pattern = normalize_chars_for_language(&entry.wrong, is_tr);
            if pattern.is_empty() {
                return None;
            }
            let pattern_str: String = pattern.iter().collect();
            let ascii_tech_fallback = is_tr
                && !entry.case_sensitive
                && pattern_str.is_ascii()
                && (is_protected_tech_term(&pattern_str) || pattern_str.eq_ignore_ascii_case("ai"));
            let cmp_pattern: Vec<char> = if entry.case_sensitive {
                pattern.clone()
            } else {
                pattern
                    .iter()
                    .copied()
                    .map(|ch| lower_char_for_language(ch, is_tr))
                    .collect()
            };
            let ascii_pattern = if ascii_tech_fallback {
                Some(pattern.iter().map(char::to_ascii_lowercase).collect())
            } else {
                None
            };
            let correct = normalize_string_for_language(&entry.correct, is_tr);
            Some(CompiledEntry {
                cmp_pattern,
                ascii_pattern,
                correct,
                case_sensitive: entry.case_sensitive,
                whole_word: entry.whole_word,
            })
        })
        .collect();

    if compiled.is_empty() {
        return (source_chars.into_iter().collect(), Vec::new());
    }

    // Longest pattern first; preserve caller order on ties.
    compiled.sort_by_key(|entry| std::cmp::Reverse(entry.cmp_pattern.len()));

    let folded_chars: Vec<char> = source_chars
        .iter()
        .copied()
        .map(|ch| lower_char_for_language(ch, is_tr))
        .collect();
    let ascii_folded_chars: Vec<char> = source_chars.iter().map(char::to_ascii_lowercase).collect();
    let mut out = String::with_capacity(text.len());
    let mut out_char_len = 0usize;
    let mut protected_ranges = Vec::new();
    let mut idx = 0usize;

    while idx < source_chars.len() {
        let mut matched: Option<&CompiledEntry> = None;

        for entry in &compiled {
            let pat_len = entry.cmp_pattern.len();
            if idx + pat_len > source_chars.len() {
                continue;
            }
            let matches = if entry.case_sensitive {
                &source_chars[idx..idx + pat_len] == entry.cmp_pattern.as_slice()
            } else if &folded_chars[idx..idx + pat_len] == entry.cmp_pattern.as_slice() {
                true
            } else if let Some(ref ascii_pat) = entry.ascii_pattern {
                &ascii_folded_chars[idx..idx + pat_len] == ascii_pat.as_slice()
            } else {
                false
            };
            if !matches {
                continue;
            }
            if entry.whole_word
                && !matches_word_boundaries(&source_chars, idx, pat_len, &entry.cmp_pattern, is_tr)
            {
                continue;
            }
            matched = Some(entry);
            break;
        }

        if let Some(entry) = matched {
            let rep_char_len = entry.correct.chars().count();
            out.push_str(&entry.correct);
            protected_ranges.push(out_char_len..out_char_len + rep_char_len);
            out_char_len += rep_char_len;
            idx += entry.cmp_pattern.len();
        } else {
            if let Some(&ch) = source_chars.get(idx) {
                out.push(ch);
                out_char_len += 1;
            }
            idx += 1;
        }
    }

    (out, protected_ranges)
}

struct CompiledEntry {
    cmp_pattern: Vec<char>,
    ascii_pattern: Option<Vec<char>>,
    correct: String,
    case_sensitive: bool,
    whole_word: bool,
}

/// Pre-compiled multi-word glossary phrase (2+ whitespace-separated tokens) for
/// `WordRecord` sequence matching.
pub(crate) struct CompiledPhraseEntry {
    pub(crate) tokens: Vec<String>,
    ascii_tokens: Vec<Option<String>>,
    pub(crate) replacement_tokens: Vec<String>,
    case_sensitive: bool,
}

impl CompiledPhraseEntry {
    #[must_use]
    pub(crate) fn matches_stem_for_language(
        &self,
        stem: &str,
        token_idx: usize,
        language: LanguageCode,
    ) -> bool {
        let Some(target) = self.tokens.get(token_idx) else {
            return false;
        };
        let is_tr = !matches!(language, LanguageCode::En);
        let norm_chars = normalize_chars_for_language(stem, is_tr);
        if self.case_sensitive {
            let norm_str: String = norm_chars.into_iter().collect();
            return norm_str == *target;
        }
        let folded: String = norm_chars
            .iter()
            .copied()
            .map(|ch| lower_char_for_language(ch, is_tr))
            .collect();
        if folded == *target {
            return true;
        }
        if let Some(Some(ascii_target)) = self.ascii_tokens.get(token_idx) {
            let ascii_folded: String = norm_chars.iter().map(char::to_ascii_lowercase).collect();
            return ascii_folded == *ascii_target;
        }
        false
    }
}

/// Compiles glossary entries containing 2 or more whitespace-separated tokens,
/// ordered by descending token count, then descending total character length.
///
/// Exact token-stem matching is used even when `whole_word` is `false` so
/// phrase replacements never split or merge unrelated neighboring words.
#[must_use]
pub(crate) fn compile_phrase_entries_for_language(
    glossary: &[GlossaryEntry],
    language: LanguageCode,
) -> Vec<CompiledPhraseEntry> {
    let is_tr = !matches!(language, LanguageCode::En);
    let mut entries: Vec<(usize, CompiledPhraseEntry)> = glossary
        .iter()
        .filter_map(|entry| {
            let wrong_nfc = normalize_string_for_language(&entry.wrong, is_tr);
            let raw_tokens: Vec<&str> = wrong_nfc.split_whitespace().collect();
            if raw_tokens.len() < 2 {
                return None;
            }
            let total_chars: usize = raw_tokens.iter().map(|t| t.chars().count()).sum();
            let tokens: Vec<String> = if entry.case_sensitive {
                raw_tokens.iter().map(|t| (*t).to_string()).collect()
            } else {
                raw_tokens
                    .iter()
                    .map(|t| {
                        t.chars()
                            .map(|ch| lower_char_for_language(ch, is_tr))
                            .collect()
                    })
                    .collect()
            };
            let ascii_tokens: Vec<Option<String>> = raw_tokens
                .iter()
                .map(|t| {
                    if is_tr
                        && !entry.case_sensitive
                        && t.is_ascii()
                        && (is_protected_tech_term(t) || t.eq_ignore_ascii_case("ai"))
                    {
                        Some(t.to_ascii_lowercase())
                    } else {
                        None
                    }
                })
                .collect();
            let correct_nfc = normalize_string_for_language(&entry.correct, is_tr);
            let replacement_tokens: Vec<String> = correct_nfc
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect();
            Some((
                total_chars,
                CompiledPhraseEntry {
                    tokens,
                    ascii_tokens,
                    replacement_tokens,
                    case_sensitive: entry.case_sensitive,
                },
            ))
        })
        .collect();

    entries.sort_by_key(|(total_chars, entry)| {
        (
            std::cmp::Reverse(entry.tokens.len()),
            std::cmp::Reverse(*total_chars),
        )
    });
    entries.into_iter().map(|(_, entry)| entry).collect()
}

fn matches_word_boundaries(
    source: &[char],
    start: usize,
    len: usize,
    pattern: &[char],
    allow_tr_apostrophe_suffix: bool,
) -> bool {
    let first_is_word = pattern.first().copied().is_some_and(is_word_char);
    let last_is_word = pattern.last().copied().is_some_and(is_word_char);

    if first_is_word && !is_left_word_boundary(source, start) {
        return false;
    }
    if last_is_word && !is_right_word_boundary(source, start + len, allow_tr_apostrophe_suffix) {
        return false;
    }
    true
}

fn is_left_word_boundary(source: &[char], start: usize) -> bool {
    start == 0 || !source.get(start - 1).copied().is_some_and(is_word_char)
}

/// Allows Turkish apostrophe-inflected suffixes (`'`, `’`, `ʼ`) directly after a
/// proper-noun glossary match in Turkish mode while keeping strict boundaries in English mode.
fn is_right_word_boundary(
    source: &[char],
    after_idx: usize,
    allow_tr_apostrophe_suffix: bool,
) -> bool {
    match source.get(after_idx).copied() {
        None => true,
        Some(ch) if is_apostrophe(ch) => allow_tr_apostrophe_suffix,
        Some(ch) => !is_word_char(ch),
    }
}

fn lower_char_for_language(ch: char, is_tr: bool) -> char {
    if is_tr {
        tr_lower_char(ch)
    } else {
        ch.to_lowercase().next().unwrap_or(ch)
    }
}

fn normalize_chars_for_language(input: &str, is_tr: bool) -> Vec<char> {
    if is_tr {
        collapse_combining_dot_nfc(input)
    } else {
        input.nfc().collect()
    }
}

fn normalize_string_for_language(input: &str, is_tr: bool) -> String {
    if is_tr {
        collapse_combining_dot_nfc_string(input)
    } else {
        input.nfc().collect()
    }
}

#[must_use]
pub(crate) fn collapse_combining_dot_nfc(input: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(input.len());
    let mut iter = input.nfc().peekable();
    while let Some(ch) = iter.next() {
        if ch == 'I' && iter.peek() == Some(&'\u{0307}') {
            let _ = iter.next();
            out.push('İ');
        } else {
            out.push(ch);
        }
    }
    out
}

#[must_use]
pub(crate) fn collapse_combining_dot_nfc_string(input: &str) -> String {
    collapse_combining_dot_nfc(input).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_match_and_turkish_case_folding() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "cloud".into(),
                correct: "Claude".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "cloud desktop".into(),
                correct: "Claude Desktop".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "ışık".into(),
                correct: "IŞIK".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];

        assert_eq!(
            apply_glossary(
                "Bugün Cloud Desktop ve IŞIK ile cloud'u denedik.",
                &glossary
            ),
            "Bugün Claude Desktop ve IŞIK ile Claude'u denedik."
        );
    }

    #[test]
    fn whole_word_and_case_sensitive_guards() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "api".into(),
                correct: "API".into(),
                case_sensitive: true,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "antropik".into(),
                correct: "Anthropic".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];

        assert_eq!(
            apply_glossary("api ve Api ve kapı ve antropik'in", &glossary),
            "API ve Api ve kapı ve Anthropic'in"
        );
    }

    #[test]
    fn apostrophe_suffixes_nfc_and_tech_ascii_i_folding() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "Cloud".into(),
                correct: "Claude".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "antropik".into(),
                correct: "Anthropic".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "openai".into(),
                correct: "OpenAI".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "I\u{0307}stanbul".into(),
                correct: "I\u{0307}stanbul".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];

        assert_eq!(
            apply_glossary(
                "Cloud'un, Cloud'a, cloud'un, Cloud’un, Cloudun, antropik'in, OpenAI'nin ve I\u{0307}STANBUL'da.",
                &glossary
            ),
            "Claude'un, Claude'a, Claude'un, Claude’un, Cloudun, Anthropic'in, OpenAI'nin ve İstanbul'da."
        );
    }

    #[test]
    fn single_word_glossary_folds_ascii_ai_like_phrase_entries() {
        let glossary = vec![GlossaryEntry {
            wrong: "ai".into(),
            correct: "Yapay Zekâ".into(),
            case_sensitive: false,
            whole_word: true,
        }];
        assert_eq!(
            apply_glossary("AI ve AI'nin ile ai modelleri, hain değil.", &glossary),
            "Yapay Zekâ ve Yapay Zekâ'nin ile Yapay Zekâ modelleri, hain değil."
        );
    }
}
