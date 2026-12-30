use unicode_normalization::UnicodeNormalization;

/// Turkish-aware lowercase conversion (`İ -> i`, `I -> ı`).
///
/// Prevents the standard Rust/Unicode bug where `'I'` becomes `'i'` and `'İ'`
/// expands into `'i' + U+0307`.
#[must_use]
pub fn tr_to_lowercase(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut iter = input.nfc().peekable();

    while let Some(ch) = iter.next() {
        match ch {
            'İ' => out.push('i'),
            'I' => {
                // If an 'I' is followed by combining dot above (U+0307), treat as Turkish 'İ' -> 'i'.
                if iter.peek() == Some(&'\u{0307}') {
                    let _ = iter.next();
                    out.push('i');
                } else {
                    out.push('ı');
                }
            }
            other => {
                for lower in other.to_lowercase() {
                    out.push(lower);
                }
            }
        }
    }

    out
}

/// Turkish-aware uppercase conversion (`i -> İ`, `ı -> I`).
#[must_use]
pub fn tr_to_uppercase(input: &str) -> String {
    let mut out = String::with_capacity(input.len());

    for ch in input.nfc() {
        match ch {
            'i' => out.push('İ'),
            'ı' => out.push('I'),
            other => {
                for upper in other.to_uppercase() {
                    out.push(upper);
                }
            }
        }
    }

    out
}

/// Turkish-aware titlecase for a single token or space-separated phrase.
#[must_use]
pub fn tr_titlecase(input: &str) -> String {
    let lowered = tr_to_lowercase(input);
    let mut out = String::with_capacity(lowered.len());
    let mut start_of_word = true;

    for ch in lowered.chars() {
        if is_word_char(ch) {
            if start_of_word {
                push_tr_upper_char(&mut out, ch);
                start_of_word = false;
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
            start_of_word = true;
        }
    }

    out
}

/// Uppercases the first character of `replacement` if `template` started uppercase,
/// using Turkish `i -> İ` / `ı -> I` rules.
#[must_use]
pub(crate) fn match_initial_case(template: &str, replacement: &str) -> String {
    let Some(first_tmpl) = template.chars().next() else {
        return replacement.to_string();
    };
    if !first_tmpl.is_uppercase() {
        return replacement.to_string();
    }
    let mut chars = replacement.chars();
    let Some(first_rep) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(replacement.len());
    push_tr_upper_char(&mut out, first_rep);
    out.push_str(chars.as_str());
    out
}

/// Single-char Turkish lowercase mapping for 1-to-1 NFC char indexing.
#[must_use]
pub(crate) fn tr_lower_char(ch: char) -> char {
    match ch {
        'İ' => 'i',
        'I' => 'ı',
        'Ç' => 'ç',
        'Ğ' => 'ğ',
        'Ö' => 'ö',
        'Ş' => 'ş',
        'Ü' => 'ü',
        'Â' => 'â',
        'Î' => 'î',
        'Û' => 'û',
        other => other.to_lowercase().next().unwrap_or(other),
    }
}

/// Returns true for Unicode alphanumeric characters and underscore.
#[must_use]
pub fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Returns true for apostrophe characters commonly used before Turkish proper-noun suffixes.
#[must_use]
pub(crate) fn is_apostrophe(ch: char) -> bool {
    matches!(ch, '\'' | '’' | 'ʼ')
}

fn push_tr_upper_char(out: &mut String, ch: char) {
    match ch {
        'i' => out.push('İ'),
        'ı' => out.push('I'),
        other => {
            for upper in other.to_uppercase() {
                out.push(upper);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_turkish_dotted_and_dotless_i() {
        assert_eq!(tr_to_lowercase("IŞIK İSTANBUL"), "ışık istanbul");
        assert_eq!(tr_to_lowercase("I\u{0307}STANBUL"), "istanbul");
        assert_eq!(tr_to_uppercase("ışık istanbul"), "IŞIK İSTANBUL");
        assert_eq!(tr_to_uppercase("iyi ıslak"), "İYİ ISLAK");
        assert_eq!(tr_titlecase("İSTANBUL IŞIĞI"), "İstanbul Işığı");
        assert_eq!(tr_titlecase("ispanya ırmakları"), "İspanya Irmakları");
    }

    #[test]
    fn preserves_turkish_diacritics() {
        assert_eq!(tr_to_lowercase("ÇĞÖŞÜ"), "çğöşü");
        assert_eq!(tr_to_uppercase("çğöşü"), "ÇĞÖŞÜ");
    }
}
