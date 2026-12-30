use whixpi_core::{LanguageCode, LanguageProfile, TurkishProfile};

use crate::casing::tr_to_lowercase;
use crate::detect_text_language;

const EXTRA_TR_ABBREVIATIONS: &[&str] = &[
    "vd", "syf", "bk", "hz", "org", "alb", "yrd", "uzm", "müh", "mim", "ecz", "dt", "vet",
];

const EN_ABBREVIATIONS: &[&str] = &[
    "dr", "mr", "mrs", "ms", "prof", "jr", "sr", "st", "vs", "etc", "e.g", "i.e", "no", "vol",
    "fig", "inc", "ltd", "co", "corp", "dept", "jan", "feb", "mar", "apr", "aug", "sep", "sept",
    "oct", "nov", "dec",
];

/// Returns `true` when `token` ends with a dot that represents a Turkish ordinal
/// (`"3."`, `"1."`) or abbreviation (`"Dr."`, `"vb."`, `"vs."`, `"Doç."`, `"Ör."`)
/// and therefore MUST NOT trigger a sentence split.
#[must_use]
pub fn is_non_terminal_turkish_dot(token: &str) -> bool {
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

/// Returns `true` when `token` ends with a dot belonging to a common English
/// abbreviation (`"Dr."`, `"Mr."`, `"Mrs."`, `"Ms."`, `"vs."`, `"etc."`, `"e.g."`, `"i.e."`)
/// or numeric marker that must not trigger a sentence split.
#[must_use]
pub fn is_non_terminal_english_dot(token: &str) -> bool {
    let cleaned = strip_surrounding_quotes_and_parens(token);
    let Some(stem) = cleaned.strip_suffix('.') else {
        return false;
    };
    if !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    EN_ABBREVIATIONS.contains(&stem.to_ascii_lowercase().as_str())
}

/// Splits Turkish prose into sentences without breaking on Turkish ordinals
/// (`"3. videosu"`, `"1. bölümde"`) or abbreviations (`"Dr. Ali"`, `"vb."`, `"vs."`).
#[must_use]
pub fn split_sentences_turkish(text: &str) -> Vec<String> {
    split_sentences_inner(text, true)
}

/// Splits text into sentences according to `language`.
///
/// `LanguageCode::Auto` resolves between Turkish and English using [`detect_text_language`].
#[must_use]
pub fn split_sentences_for_language(text: &str, language: LanguageCode) -> Vec<String> {
    let resolved = match language {
        LanguageCode::Auto => detect_text_language(text),
        other => other,
    };
    split_sentences_inner(text, !matches!(resolved, LanguageCode::En))
}

fn split_sentences_inner(text: &str, is_turkish: bool) -> Vec<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }

    let mut sentences = Vec::new();
    let mut current: Vec<&str> = Vec::new();

    for token in tokens {
        current.push(token);
        if is_sentence_terminator(token, is_turkish) {
            sentences.push(current.join(" "));
            current.clear();
        }
    }

    if !current.is_empty() {
        sentences.push(current.join(" "));
    }

    sentences
}

fn is_sentence_terminator(token: &str, is_turkish: bool) -> bool {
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
        return if is_turkish {
            !is_non_terminal_turkish_dot(cleaned)
        } else {
            !is_non_terminal_english_dot(cleaned)
        };
    }
    false
}

fn strip_surrounding_quotes_and_parens(token: &str) -> &str {
    token
        .trim_start_matches(['"', '\'', '“', '‘', '(', '[', '«'])
        .trim_end_matches(['"', '\'', '”', '’', ')', ']', '»'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_splits_on_turkish_ordinals_or_abbreviations() {
        let text = "3. videosu olan Anthropic ve 1. bölümde Dr. Ali ile vb. vs. konular işlendi.";
        assert_eq!(split_sentences_turkish(text), vec![text]);
    }

    #[test]
    fn splits_real_sentences_while_keeping_abbreviations_and_quotes() {
        let text = "Dr. Ali geldi. “Ör. 3. bölüm hazır mı?” Evet, vb. konular bitti!";
        assert_eq!(
            split_sentences_turkish(text),
            vec![
                "Dr. Ali geldi.",
                "“Ör. 3. bölüm hazır mı?”",
                "Evet, vb. konular bitti!",
            ]
        );
    }

    #[test]
    fn handles_empty_and_no_terminal_punct() {
        assert!(split_sentences_turkish("   \n\t ").is_empty());
        assert_eq!(
            split_sentences_turkish("Merhaba dünya"),
            vec!["Merhaba dünya"]
        );
    }
}
