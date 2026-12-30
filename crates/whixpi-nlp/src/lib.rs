pub mod casing;
pub mod glossary;
pub mod grammar;
pub mod itn;
pub mod sentence;
pub mod sequence;

use unicode_normalization::UnicodeNormalization;
use whixpi_core::{
    ContentMode, GlossaryEntry, LanguageCode, PunctuationEngine, Result, WordRecord,
};

pub use casing::{is_word_char, tr_titlecase, tr_to_lowercase, tr_to_uppercase};
pub use glossary::apply_glossary;
pub use grammar::{apply_safe_turkish_grammar, is_protected_tech_term};
pub use itn::apply_narrow_turkish_itn;
pub use sentence::{
    is_non_terminal_english_dot, is_non_terminal_turkish_dot, split_sentences_for_language,
    split_sentences_turkish,
};
pub use sequence::{normalize_word_sequence, normalize_word_sequence_for_language};

const TURKISH_HINT_WORDS: &[&str] = &[
    "ve", "bir", "bu", "de", "da", "ile", "ama", "kadar", "olan", "olarak", "dolar", "lira",
    "herkez", "yapcam", "geliyom", "madem", "ki", "ben", "sen", "biz", "siz", "var", "yok", "ne",
    "evet", "merhaba", "bugun", "yarin", "icin", "cok",
];

const ENGLISH_HINT_WORDS: &[&str] = &[
    "the", "and", "is", "are", "was", "were", "have", "has", "that", "this", "with", "for", "not",
    "but", "from", "they", "will", "would", "could", "should", "what", "when", "where", "which",
    "their", "there", "don't", "it's", "can't", "won't", "i'm", "i've", "i'll", "you", "your",
    "we", "our", "hello", "percent", "dollars",
];

/// Deterministically classifies `text` as Turkish or English for `LanguageCode::Auto`.
///
/// Any Turkish-specific diacritic (`ç`, `ğ`, `ı`, `İ`, `ö`, `ş`, `ü`) immediately selects
/// [`LanguageCode::Tr`]. Otherwise clear English marker words select [`LanguageCode::En`]
/// only when they strictly outweigh Turkish markers.
#[must_use]
pub fn detect_text_language(text: &str) -> LanguageCode {
    if text.chars().any(is_turkish_diacritic) {
        return LanguageCode::Tr;
    }
    let mut en_hits = 0usize;
    let mut tr_hits = 0usize;
    for raw in text.split_whitespace() {
        let cleaned = raw
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
            .replace('’', "'")
            .to_ascii_lowercase();
        if cleaned.is_empty() {
            continue;
        }
        if ENGLISH_HINT_WORDS.contains(&cleaned.as_str()) {
            en_hits += 1;
        } else if TURKISH_HINT_WORDS.contains(&cleaned.as_str()) {
            tr_hits += 1;
        }
    }
    if (en_hits >= 1 && tr_hits == 0) || (en_hits >= 2 && en_hits > tr_hits) {
        LanguageCode::En
    } else {
        LanguageCode::Tr
    }
}

#[must_use]
pub(crate) fn resolve_language(language: LanguageCode, text: &str) -> LanguageCode {
    match language {
        LanguageCode::Auto => detect_text_language(text),
        other => other,
    }
}

const fn is_turkish_diacritic(ch: char) -> bool {
    matches!(
        ch,
        'ç' | 'ğ' | 'ı' | 'İ' | 'ö' | 'ş' | 'ü' | 'Ç' | 'Ğ' | 'Ö' | 'Ş' | 'Ü'
    )
}

/// Turkish-aware text normalization and sentence-splitting engine.
///
/// `akana-core` and `abece` are declared as workspace dependencies in `Cargo.toml`
/// and are isolated behind `casing` and `grammar` so their exact crate APIs can be
/// toggled in once verified against the local cargo cache without altering callers.
#[derive(Debug, Default, Clone, Copy)]
pub struct TurkishNlpEngine;

impl TurkishNlpEngine {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn apply_glossary(text: &str, glossary: &[GlossaryEntry]) -> String {
        glossary::apply_glossary(text, glossary)
    }

    #[must_use]
    pub fn normalize_turkish_text(
        text: &str,
        mode: ContentMode,
        glossary: &[GlossaryEntry],
    ) -> String {
        Self::normalize_text_for_language(text, LanguageCode::Tr, mode, glossary)
    }

    /// Language-aware text normalization.
    ///
    /// - `LanguageCode::Tr`: full Turkish glossary, safe grammar, and narrow ITN pipeline.
    /// - `LanguageCode::En`: clean NFC/spacing, standard-case user glossary without Turkish
    ///   apostrophe-suffix transparency, and conservative English casing preservation (skips
    ///   Turkish ITN, `ki` joins, and Turkish grammar/spelling fixes).
    /// - `LanguageCode::Auto`: resolves via [`detect_text_language`].
    #[must_use]
    pub fn normalize_text_for_language(
        text: &str,
        language: LanguageCode,
        mode: ContentMode,
        glossary: &[GlossaryEntry],
    ) -> String {
        let normalized = clean_whitespace_and_punct_spacing(text);
        if normalized.is_empty() {
            return String::new();
        }

        let resolved = resolve_language(language, &normalized);
        if matches!(resolved, LanguageCode::En) {
            let (with_glossary, protected_ranges) =
                glossary::apply_glossary_with_protected_ranges_for_language(
                    &normalized,
                    glossary,
                    LanguageCode::En,
                );
            let cased = apply_english_casing_preserving(&with_glossary, &protected_ranges);
            return clean_whitespace_and_punct_spacing(&cased);
        }

        let (with_glossary, protected_ranges) =
            glossary::apply_glossary_with_protected_ranges(&normalized, glossary);
        let (with_grammar, shifted_ranges) =
            grammar::apply_safe_turkish_grammar_preserving(&with_glossary, mode, &protected_ranges);
        let with_itn = itn::apply_narrow_turkish_itn_preserving(&with_grammar, &shifted_ranges);
        clean_whitespace_and_punct_spacing(&with_itn)
    }

    #[must_use]
    pub fn normalize_word_records(
        &self,
        words: &[WordRecord],
        mode: ContentMode,
        glossary: &[GlossaryEntry],
    ) -> Vec<WordRecord> {
        sequence::normalize_word_sequence_for_language(words, LanguageCode::Tr, mode, glossary)
    }

    #[must_use]
    pub fn normalize_word_records_for_language(
        &self,
        words: &[WordRecord],
        language: LanguageCode,
        mode: ContentMode,
        glossary: &[GlossaryEntry],
    ) -> Vec<WordRecord> {
        sequence::normalize_word_sequence_for_language(words, language, mode, glossary)
    }

    /// Mutates `words` in place using language-aware normalization without changing slice length.
    ///
    /// Preserves each word's `id`, `start`, `end`, `timing_status`, and `alignment_score`.
    /// Callers that want multi-word glossary merges or splits should prefer
    /// [`Self::normalize_word_records_for_language`].
    pub fn process_words_for_language(
        &self,
        words: &mut [WordRecord],
        language: LanguageCode,
        mode: ContentMode,
        glossary: &[GlossaryEntry],
    ) {
        if words.is_empty() {
            return;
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
        let (normalized, topology_changed) =
            sequence::normalize_word_sequence_for_language_tracked(words, resolved, mode, glossary);
        if !topology_changed && normalized.len() == words.len() {
            for (dst, src) in words.iter_mut().zip(normalized) {
                dst.word = src.word;
            }
        } else {
            for dst in words.iter_mut() {
                dst.word = Self::normalize_text_for_language(&dst.word, resolved, mode, glossary);
            }
        }
    }

    #[must_use]
    pub fn split_sentences_turkish(text: &str) -> Vec<String> {
        sentence::split_sentences_turkish(text)
    }

    #[must_use]
    pub fn split_sentences_for_language(text: &str, language: LanguageCode) -> Vec<String> {
        sentence::split_sentences_for_language(text, language)
    }
}

fn apply_english_casing_preserving(
    text: &str,
    protected_ranges: &[std::ops::Range<usize>],
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut char_pos = 0usize;
    let mut iter = text.char_indices().peekable();

    while let Some((b_start, ch)) = iter.next() {
        if ch.is_whitespace() {
            out.push(ch);
            char_pos += 1;
            continue;
        }
        let c_start = char_pos;
        let mut b_end = b_start + ch.len_utf8();
        char_pos += 1;
        while let Some(&(nb, nch)) = iter.peek() {
            if !nch.is_whitespace() {
                b_end = nb + nch.len_utf8();
                char_pos += 1;
                let _ = iter.next();
            } else {
                break;
            }
        }
        let token = &text[b_start..b_end];
        let is_protected = protected_ranges
            .iter()
            .any(|r| c_start < r.end && r.start < char_pos);
        if !is_protected && let Some(updated) = sequence::normalize_english_token_casing(token) {
            out.push_str(&updated);
        } else {
            out.push_str(token);
        }
    }

    out
}

impl PunctuationEngine for TurkishNlpEngine {
    fn name(&self) -> &'static str {
        "whixpi-turkish-nlp"
    }

    fn process(&self, text: &str, mode: ContentMode, glossary: &[GlossaryEntry]) -> Result<String> {
        Ok(Self::normalize_turkish_text(text, mode, glossary))
    }
}

/// NFC-normalizes input, collapses whitespace runs to single ASCII spaces,
/// and removes stray spaces placed before closing punctuation marks.
#[must_use]
pub(crate) fn clean_whitespace_and_punct_spacing(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut prev_space = false;

    for ch in text.nfc() {
        if ch.is_whitespace() {
            if !collapsed.is_empty() && !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            if prev_space && is_space_forbidden_before(ch) {
                collapsed.pop();
            }
            collapsed.push(ch);
            prev_space = false;
        }
    }

    if collapsed.ends_with(' ') {
        collapsed.pop();
    }
    collapsed
}

const fn is_space_forbidden_before(ch: char) -> bool {
    matches!(ch, '.' | ',' | '?' | '!' | ':' | ';' | '…')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_spacing_glossary_itn_and_preserves_tech_terms_and_ordinals() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "cloud desktop".into(),
                correct: "Claude Desktop".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "antropik".into(),
                correct: "Anthropic".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];

        let input = "  cloud   desktop ,  antropik  tarafından   yüzde  yirmi  ve üçüncü bölümde   GPT  Rust  API  VRAM . ";
        let out = TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Video, &glossary);

        assert_eq!(
            out,
            "Claude Desktop, Anthropic tarafından %20 ve üçüncü bölümde GPT Rust API VRAM."
        );
    }

    #[test]
    fn preserves_colloquial_forms_in_film_and_music_modes() {
        let input = "Ben bugün yapcam ve geliyom.";
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Film, &[]),
            "Ben bugün yapcam ve geliyom."
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Music, &[]),
            "Ben bugün yapcam ve geliyom."
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Video, &[]),
            "Ben bugün yapacağım ve geliyorum."
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Podcast, &[]),
            "Ben bugün yapacağım ve geliyorum."
        );
    }

    #[test]
    fn punctuation_engine_trait_matches_normalize_method()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let engine = TurkishNlpEngine::new();
        assert_eq!(engine.name(), "whixpi-turkish-nlp");
        let processed = engine.process("yüzde yirmi ,  Claude .", ContentMode::Video, &[])?;
        assert_eq!(processed, "%20, Claude.");
        Ok(())
    }

    #[test]
    fn turkish_ordinal_sentence_stays_single_sentence() {
        let text = "3. videosu olan Anthropic ve Claude Desktop çok başarılı.";
        assert_eq!(TurkishNlpEngine::split_sentences_turkish(text), vec![text]);
    }

    #[test]
    fn glossary_range_stays_protected_after_length_changing_grammar_fix() {
        let glossary = vec![GlossaryEntry {
            wrong: "yirmi dolar".into(),
            correct: "yirmi dolar".into(),
            case_sensitive: false,
            whole_word: true,
        }];
        let out = TurkishNlpEngine::normalize_turkish_text(
            "yapcam yirmi dolar ödeme",
            ContentMode::Video,
            &glossary,
        );
        assert_eq!(out, "yapacağım yirmi dolar ödeme");
    }

    #[test]
    fn english_skips_turkish_itn_and_currency_conversion() {
        let input = "yüzde yirmi ve yirmi dolar on beş lira yüzde 25";
        let out = TurkishNlpEngine::normalize_text_for_language(
            input,
            LanguageCode::En,
            ContentMode::Video,
            &[],
        );
        assert_eq!(out, input);
    }

    #[test]
    fn english_skips_turkish_grammar_colloquial_and_ki_joins() {
        let input = "herkez herşey yapcam geliyom madem ki halbu ki";
        let out = TurkishNlpEngine::normalize_text_for_language(
            input,
            LanguageCode::En,
            ContentMode::Video,
            &[],
        );
        assert_eq!(out, input);
    }

    #[test]
    fn english_skips_turkish_apostrophe_suffix_glossary_rules() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "cloud".into(),
                correct: "Claude".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "ankara".into(),
                correct: "ANKARA".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "it".into(),
                correct: "IT".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];
        let en_out = TurkishNlpEngine::normalize_text_for_language(
            "cloud'un Ankara'da Ankara'nın it's cloud.",
            LanguageCode::En,
            ContentMode::Video,
            &glossary,
        );
        assert_eq!(en_out, "cloud'un Ankara'da Ankara'nın it's Claude.");

        let tr_out = TurkishNlpEngine::normalize_text_for_language(
            "cloud'un Ankara'da",
            LanguageCode::Tr,
            ContentMode::Video,
            &glossary,
        );
        assert_eq!(tr_out, "Claude'un ANKARA'da");
    }

    #[test]
    fn english_preserves_abbreviations_versions_contractions_and_casing() {
        let input = "Dr. Smith and Mr. Lee said it's v1.0, don't break NASA or iPhone.";
        let out = TurkishNlpEngine::normalize_text_for_language(
            input,
            LanguageCode::En,
            ContentMode::Video,
            &[],
        );
        assert_eq!(out, input);
    }

    #[test]
    fn english_glossary_uses_standard_unicode_case_folding_not_turkish_i() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "ibm".into(),
                correct: "IBM Corp".into(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "iphone".into(),
                correct: "iPhone".into(),
                case_sensitive: false,
                whole_word: true,
            },
        ];
        let out = TurkishNlpEngine::normalize_text_for_language(
            "IBM and IPHONE launched together.",
            LanguageCode::En,
            ContentMode::Video,
            &glossary,
        );
        assert_eq!(out, "IBM Corp and iPhone launched together.");
    }

    #[test]
    fn english_cleans_whitespace_and_punctuation_spacing_only() {
        let out = TurkishNlpEngine::normalize_text_for_language(
            "  Dr.   Smith ,  don't  ship  v1.0  before  QA !  ",
            LanguageCode::En,
            ContentMode::Video,
            &[],
        );
        assert_eq!(out, "Dr. Smith, don't ship v1.0 before QA!");
    }

    #[test]
    fn english_promotes_standalone_pronoun_i_without_touching_i_dot_or_contractions() {
        let out = TurkishNlpEngine::normalize_text_for_language(
            "i think i'm ready, don't forget it's item i. and i've tested v1.0.",
            LanguageCode::En,
            ContentMode::Video,
            &[],
        );
        assert_eq!(
            out,
            "I think I'm ready, don't forget it's item i. and I've tested v1.0."
        );
    }

    #[test]
    fn english_word_sequence_preserves_timestamps_and_skips_turkish_rules() {
        let engine = TurkishNlpEngine::new();
        let glossary = vec![GlossaryEntry {
            wrong: "open ai".into(),
            correct: "Open AI".into(),
            case_sensitive: false,
            whole_word: true,
        }];
        let words = vec![
            WordRecord::from_raw(1, "Dr.".into(), Some(0.1), Some(0.3), Some(0.9)),
            WordRecord::from_raw(2, "Mr.".into(), Some(0.35), Some(0.55), Some(0.9)),
            WordRecord::from_raw(3, "open".into(), Some(0.6), Some(0.8), Some(0.95)),
            WordRecord::from_raw(4, "ai".into(), Some(0.85), Some(1.0), Some(0.92)),
            WordRecord::from_raw(5, "v1.0".into(), Some(1.05), Some(1.4), Some(0.99)),
            WordRecord::from_raw(6, "don't".into(), Some(1.45), Some(1.7), Some(0.9)),
            WordRecord::from_raw(7, "it's".into(), Some(1.75), Some(1.95), Some(0.9)),
            WordRecord::from_raw(8, "yüzde".into(), Some(2.0), Some(2.3), Some(0.8)),
            WordRecord::from_raw(9, "yirmi".into(), Some(2.35), Some(2.7), Some(0.8)),
            WordRecord::from_raw(10, "madem".into(), Some(2.75), Some(3.0), Some(0.8)),
            WordRecord::from_raw(11, "ki".into(), Some(3.05), Some(3.2), Some(0.8)),
        ];
        let out = engine.normalize_word_records_for_language(
            &words,
            LanguageCode::En,
            ContentMode::Video,
            &glossary,
        );
        let tokens: Vec<&str> = out.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            tokens,
            vec![
                "Dr.", "Mr.", "Open", "AI", "v1.0", "don't", "it's", "yüzde", "yirmi", "madem",
                "ki"
            ]
        );
        assert_eq!(out[2].start, Some(0.6));
        assert_eq!(out[3].end, Some(1.0));
        assert_eq!(out[10].start, Some(3.05));
    }

    #[test]
    fn process_words_for_language_mutates_in_place_preserving_ids_and_timings() {
        let engine = TurkishNlpEngine::new();
        let glossary = vec![GlossaryEntry {
            wrong: "whixpi".into(),
            correct: "WHIXPI".into(),
            case_sensitive: false,
            whole_word: true,
        }];
        let mut words = vec![
            WordRecord::from_raw(10, "i".into(), Some(0.1), Some(0.2), Some(0.9)),
            WordRecord::from_raw(11, "use".into(), Some(0.25), Some(0.45), Some(0.9)),
            WordRecord::from_raw(12, "whixpi".into(), Some(0.5), Some(0.9), Some(0.95)),
            WordRecord::from_raw(13, "don't".into(), Some(1.0), Some(1.3), Some(0.9)),
            WordRecord::from_raw(14, "v1.0".into(), Some(1.35), Some(1.7), Some(0.9)),
        ];
        engine.process_words_for_language(
            &mut words,
            LanguageCode::En,
            ContentMode::Video,
            &glossary,
        );
        let tokens: Vec<&str> = words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(tokens, vec!["I", "use", "WHIXPI", "don't", "v1.0"]);
        let ids: Vec<u32> = words.iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![10, 11, 12, 13, 14]);
        assert_eq!(words[2].start, Some(0.5));
        assert_eq!(words[2].end, Some(0.9));
    }

    #[test]
    fn process_words_for_language_never_shifts_timestamps_on_equal_length_merge_and_split() {
        let engine = TurkishNlpEngine::new();
        let mut words = vec![
            WordRecord::from_raw(1, "yüzde".into(), Some(0.0), Some(0.4), Some(0.9)),
            WordRecord::from_raw(2, "yirmi".into(), Some(0.4), Some(0.8), Some(0.9)),
            WordRecord::from_raw(3, "burada".into(), Some(0.8), Some(1.2), Some(0.9)),
            WordRecord::from_raw(4, "herşey".into(), Some(1.2), Some(2.0), Some(0.9)),
        ];
        engine.process_words_for_language(&mut words, LanguageCode::Tr, ContentMode::Video, &[]);
        // "yüzde"+"yirmi" merge (-1) and "herşey"->"her şey" split (+1) yield length 4,
        // yet topology changed so words must stay aligned to their own original timestamps.
        assert_eq!(words[0].word, "yüzde");
        assert_eq!((words[0].start, words[0].end), (Some(0.0), Some(0.4)));
        assert_eq!(words[1].word, "yirmi");
        assert_eq!((words[1].start, words[1].end), (Some(0.4), Some(0.8)));
        assert_eq!(words[2].word, "burada");
        assert_eq!((words[2].start, words[2].end), (Some(0.8), Some(1.2)));
        assert_eq!(words[3].word, "her şey");
        assert_eq!((words[3].start, words[3].end), (Some(1.2), Some(2.0)));
    }

    #[test]
    fn english_sentence_splitter_keeps_abbreviations_and_versions() {
        let text = "Dr. Smith met Mr. Brown about v1.0. It's working and don't worry! Wait, 3.14 works too.";
        assert_eq!(
            TurkishNlpEngine::split_sentences_for_language(text, LanguageCode::En),
            vec![
                "Dr. Smith met Mr. Brown about v1.0.",
                "It's working and don't worry!",
                "Wait, 3.14 works too.",
            ]
        );
    }

    #[test]
    fn turkish_behavior_is_100_percent_preserved_via_language_aware_apis() {
        let engine = TurkishNlpEngine::new();
        let glossary = vec![GlossaryEntry {
            wrong: "cloud".into(),
            correct: "Claude".into(),
            case_sensitive: false,
            whole_word: true,
        }];
        let input = "cloud'un yüzde yirmi artışı, madem ki herşey hazır ve yapcam.";
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text(input, ContentMode::Video, &glossary),
            TurkishNlpEngine::normalize_text_for_language(
                input,
                LanguageCode::Tr,
                ContentMode::Video,
                &glossary,
            )
        );
        let words = vec![
            WordRecord::from_raw(1, "cloud'un".into(), Some(0.1), Some(0.4), Some(0.9)),
            WordRecord::from_raw(2, "yüzde".into(), Some(0.5), Some(0.7), Some(0.9)),
            WordRecord::from_raw(3, "yirmi".into(), Some(0.75), Some(1.0), Some(0.9)),
            WordRecord::from_raw(4, "madem".into(), Some(1.1), Some(1.3), Some(0.9)),
            WordRecord::from_raw(5, "ki".into(), Some(1.35), Some(1.5), Some(0.9)),
            WordRecord::from_raw(6, "herşey".into(), Some(1.6), Some(1.9), Some(0.9)),
        ];
        assert_eq!(
            engine.normalize_word_records(&words, ContentMode::Video, &glossary),
            engine.normalize_word_records_for_language(
                &words,
                LanguageCode::Tr,
                ContentMode::Video,
                &glossary,
            )
        );
    }

    #[test]
    fn auto_language_resolves_english_prose_and_skips_turkish_rules() {
        let input = "This is Dr. Smith with v1.0 and don't worry, it's ready.";
        assert_eq!(detect_text_language(input), LanguageCode::En);
        assert_eq!(
            TurkishNlpEngine::normalize_text_for_language(
                "This is herkez and madem ki it's v1.0.",
                LanguageCode::Auto,
                ContentMode::Video,
                &[],
            ),
            "This is herkez and madem ki it's v1.0."
        );
    }

    #[test]
    fn auto_language_resolves_turkish_prose_and_diacritics_to_tr() {
        assert_eq!(
            detect_text_language("yüzde yirmi ve madem ki herşey hazır"),
            LanguageCode::Tr
        );
        assert_eq!(
            detect_text_language("This is İstanbul API with Claude."),
            LanguageCode::Tr
        );
        assert_eq!(
            TurkishNlpEngine::normalize_text_for_language(
                "yüzde yirmi ve madem ki herşey hazır",
                LanguageCode::Auto,
                ContentMode::Video,
                &[],
            ),
            "%20 ve mademki her şey hazır"
        );
    }
}
