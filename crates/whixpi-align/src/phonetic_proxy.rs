use unicode_normalization::UnicodeNormalization;

/// Display-Preserving phonetic proxy for CTC forced alignment.
/// Keeps the original display spelling (e.g. "GPT-4o", "Claude'un", "%20'si", "2026'da", "12.")
/// untouched while producing a clean lowercase phonetic token sequence for OmniASR / Turkish CTC
/// alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayProxyWord {
    pub display_word: String,
    pub proxy_text: String,
}

#[must_use]
pub fn build_turkish_phonetic_proxies(display_words: &[String]) -> Vec<DisplayProxyWord> {
    display_words
        .iter()
        .map(|w| DisplayProxyWord {
            display_word: w.clone(),
            proxy_text: to_turkish_phonetic_proxy(w),
        })
        .collect()
}

#[must_use]
pub fn to_turkish_phonetic_proxy(word: &str) -> String {
    // Normalize to NFC before trimming punctuation so NFD combining marks
    // (e.g. "ALI\u{0307}", "HOS\u{0327},", "3GU\u{0308}C\u{0327}") compose to
    // alphanumeric precomposed Turkish letters instead of being stripped.
    let nfc_word: String = word.nfc().collect();
    let trimmed = nfc_word
        .trim_start_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '%' | '$' | '€' | '₺'))
        .trim_end_matches(|c: char| {
            !c.is_alphanumeric() && !matches!(c, '%' | '.' | '$' | '€' | '₺')
        });
    if trimmed.is_empty() {
        return String::new();
    }

    // Handle Turkish apostrophe suffixes while preserving compound/numeric/tech bases:
    // "Claude'un" -> "kladun", "%20'si" -> "yüzde yirmisi", "2026'da" -> "iki bin yirmi altıda".
    if let Some((base, suffix)) = split_last_apostrophe(trimmed)
        && !base.is_empty()
    {
        let base_proxy = to_turkish_phonetic_proxy(base);
        let suffix_proxy: String = turkish_lowercase(suffix)
            .chars()
            .filter(|c| c.is_alphabetic())
            .collect();
        return format!("{base_proxy}{suffix_proxy}");
    }

    // Handle hyphenated mixed forms like "GPT-4o" -> "cipiti dört o".
    if trimmed.contains('-') {
        let parts: Vec<String> = trimmed
            .split('-')
            .map(to_turkish_phonetic_proxy)
            .filter(|p| !p.is_empty())
            .collect();
        return parts.join(" ");
    }

    // Handle common English AI/tech terms spoken in Turkish YouTube & developer content.
    let ascii_key = trimmed.trim_end_matches('.').to_ascii_lowercase();
    if let Some(mapped) = lookup_known_tech_term(&ascii_key) {
        return mapped.to_string();
    }

    let trimmed_no_dot = trimmed.trim_end_matches('.');

    // Percentage prefix or suffix: "%20" / "20%" -> "yüzde yirmi", "%20,5" -> "yüzde yirmi virgül beş".
    if let Some(rest) = trimmed_no_dot
        .strip_prefix('%')
        .or_else(|| trimmed_no_dot.strip_suffix('%'))
        && let Some(num_words) = parse_turkish_number_or_decimal(rest)
    {
        return format!("yüzde {num_words}");
    }

    // Currency prefix or suffix: "$100" -> "yüz dolar", "€50" -> "elli euro", "₺100" -> "yüz lira".
    for (symbol, unit) in [('$', "dolar"), ('€', "euro"), ('₺', "lira")] {
        if let Some(rest) = trimmed_no_dot
            .strip_prefix(symbol)
            .or_else(|| trimmed_no_dot.strip_suffix(symbol))
            && let Some(num_words) = parse_turkish_number_or_decimal(rest)
        {
            return format!("{num_words} {unit}");
        }
    }

    // Ordinal number: "3." -> "üçüncü", "12." -> "on ikinci", "100." -> "yüzüncü"
    if let Some(stem) = trimmed.strip_suffix('.')
        && !stem.is_empty()
        && let Some(num) = parse_turkish_uint(stem)
    {
        return ordinal_to_turkish_word(num);
    }

    // Pure cardinal integer (supports Turkish thousands dots like "1.000.000") or decimal
    // ("3,14" -> "üç virgül on dört", "3.5" -> "üç nokta beş").
    if let Some(num_words) = parse_turkish_number_or_decimal(trimmed_no_dot) {
        return num_words;
    }

    // Mixed alphanumeric token without hyphen/apostrophe: "4o" -> "dört o", "5G" -> "beş g".
    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
    let has_alpha = trimmed.chars().any(char::is_alphabetic);
    if has_digit && has_alpha {
        return proxy_mixed_alnum(trimmed);
    }

    // Default: NFC + Turkish-aware lowercase keeping letters and spaces.
    turkish_lowercase(trimmed)
        .chars()
        .filter(|c| c.is_alphabetic() || *c == ' ')
        .collect()
}

fn split_last_apostrophe(s: &str) -> Option<(&str, &str)> {
    s.rsplit_once(['\'', '\u{2019}', '\u{2018}', '\u{02bc}'])
}

fn lookup_known_tech_term(ascii_lower: &str) -> Option<&'static str> {
    match ascii_lower {
        "claude" => Some("klad"),
        "anthropic" => Some("antropik"),
        "gpt" => Some("cipiti"),
        "openai" => Some("opıneyay"),
        "ai" => Some("eyay"),
        "api" => Some("eypiay"),
        "mcp" => Some("emsipi"),
        "cli" => Some("sielay"),
        "gpu" => Some("cipiyu"),
        "cpu" => Some("sipiyu"),
        "vram" => Some("virem"),
        "rust" => Some("rast"),
        "tauri" => Some("tauri"),
        "github" => Some("githab"),
        "youtube" => Some("yutub"),
        "google" => Some("gugıl"),
        "gemini" => Some("ceminay"),
        "opus" => Some("opus"),
        "sonnet" => Some("sonet"),
        "haiku" => Some("hayku"),
        "whixpi" => Some("vikspi"),
        _ => None,
    }
}

fn parse_turkish_uint(s: &str) -> Option<u64> {
    if s.is_empty() {
        return None;
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return s.parse::<u64>().ok();
    }
    // Support Turkish thousands separator: "1.000", "2.500.000".
    let mut parts = s.split('.');
    let first = parts.next()?;
    if first.is_empty() || first.len() > 3 || !first.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut digits = String::from(first);
    let mut saw_group = false;
    for part in parts {
        if part.len() != 3 || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        saw_group = true;
        digits.push_str(part);
    }
    if saw_group {
        digits.parse::<u64>().ok()
    } else {
        None
    }
}

fn parse_turkish_number_or_decimal(s: &str) -> Option<String> {
    if let Some(num) = parse_turkish_uint(s) {
        return Some(number_to_turkish_words(num));
    }

    let (int_part, frac_part, sep_word) = if let Some((l, r)) = s.split_once(',') {
        if r.contains(',') {
            return None;
        }
        (l, r, "virgül")
    } else if let Some((l, r)) = s.split_once('.') {
        if r.contains('.') {
            return None;
        }
        (l, r, "nokta")
    } else {
        return None;
    };

    if frac_part.is_empty() || !frac_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let int_num = parse_turkish_uint(int_part)?;
    let frac_words = format_fractional_digits(frac_part);
    Some(format!(
        "{} {sep_word} {frac_words}",
        number_to_turkish_words(int_num)
    ))
}

fn format_fractional_digits(frac: &str) -> String {
    let leading_zeros = frac.bytes().take_while(|&b| b == b'0').count();
    let rest = &frac[leading_zeros..];
    let mut parts: Vec<String> = Vec::new();
    for _ in 0..leading_zeros {
        parts.push("sıfır".to_string());
    }
    if !rest.is_empty() {
        if rest.len() <= 3
            && let Ok(num) = rest.parse::<u64>()
        {
            parts.push(number_to_turkish_words(num));
        } else {
            for ch in rest.chars() {
                if let Some(d) = ch.to_digit(10) {
                    parts.push(number_to_turkish_words(u64::from(d)));
                }
            }
        }
    }
    parts.join(" ")
}

fn proxy_mixed_alnum(s: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_is_digit: Option<bool> = None;

    let flush = |parts: &mut Vec<String>, cur: &mut String, is_digit: bool| {
        if cur.is_empty() {
            return;
        }
        let seg = std::mem::take(cur);
        if is_digit {
            if let Ok(num) = seg.parse::<u64>() {
                parts.push(number_to_turkish_words(num));
            } else {
                let spelled: Vec<String> = seg
                    .chars()
                    .filter_map(|d| d.to_digit(10))
                    .map(|d| number_to_turkish_words(u64::from(d)))
                    .collect();
                parts.push(spelled.join(" "));
            }
        } else {
            let lower_ascii = seg.to_ascii_lowercase();
            if let Some(mapped) = lookup_known_tech_term(&lower_ascii) {
                parts.push(mapped.to_string());
            } else {
                let cleaned: String = turkish_lowercase(&seg)
                    .chars()
                    .filter(|c| c.is_alphabetic())
                    .collect();
                if !cleaned.is_empty() {
                    parts.push(cleaned);
                }
            }
        }
    };

    for ch in s.chars() {
        let kind = if ch.is_ascii_digit() {
            Some(true)
        } else if ch.is_alphabetic() || ch == '\u{0307}' {
            Some(false)
        } else {
            None
        };
        match kind {
            Some(is_digit) => {
                if let Some(prev_kind) = cur_is_digit
                    && prev_kind != is_digit
                {
                    flush(&mut parts, &mut cur, prev_kind);
                }
                cur.push(ch);
                cur_is_digit = Some(is_digit);
            }
            None => {
                if let Some(prev_kind) = cur_is_digit.take() {
                    flush(&mut parts, &mut cur, prev_kind);
                }
            }
        }
    }
    if let Some(prev_kind) = cur_is_digit {
        flush(&mut parts, &mut cur, prev_kind);
    }

    parts.join(" ")
}

#[must_use]
fn turkish_lowercase(s: &str) -> String {
    // Normalize to NFC before case-folding so `I\u{0307}` composes to `İ` -> `i` instead of `ı`.
    let nfc_chars: Vec<char> = s.nfc().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0_usize;
    while i < nfc_chars.len() {
        let c = nfc_chars[i];
        let next = nfc_chars.get(i + 1).copied();
        if (c == 'I' || c == 'i') && next == Some('\u{0307}') {
            out.push('i');
            i += 2;
            continue;
        }
        if c == '\u{0307}' {
            i += 1;
            continue;
        }
        match c {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            other => {
                for lc in other.to_lowercase() {
                    if lc != '\u{0307}' {
                        out.push(lc);
                    }
                }
            }
        }
        i += 1;
    }
    out
}

#[must_use]
fn ordinal_to_turkish_word(n: u64) -> String {
    let cardinal = number_to_turkish_words(n);
    let (prefix, last_word) = match cardinal.rsplit_once(' ') {
        Some((p, last)) => (Some(p), last),
        None => (None, cardinal.as_str()),
    };

    let ord_last = match last_word {
        "sıfır" => "sıfırıncı",
        "bir" => "birinci",
        "iki" => "ikinci",
        "üç" => "üçüncü",
        "dört" => "dördüncü",
        "beş" => "beşinci",
        "altı" => "altıncı",
        "yedi" => "yedinci",
        "sekiz" => "sekizinci",
        "dokuz" => "dokuzuncu",
        "on" => "onuncu",
        "yirmi" => "yirminci",
        "otuz" => "otuzuncu",
        "kırk" => "kırkıncı",
        "elli" => "ellinci",
        "altmış" => "altmışıncı",
        "yetmiş" => "yetmişinci",
        "seksen" => "sekseninci",
        "doksan" => "doksanıncı",
        "yüz" => "yüzüncü",
        "bin" => "bininci",
        "milyon" => "milyonuncu",
        "milyar" => "milyarıncı",
        "trilyon" => "trilyonuncu",
        "katrilyon" => "katrilyonuncu",
        "kentilyon" => "kentilyonuncu",
        _ => last_word,
    };

    match prefix {
        Some(p) => format!("{p} {ord_last}"),
        None => ord_last.to_string(),
    }
}

fn push_under_1000(parts: &mut Vec<String>, rem: u64) {
    const ONES: [&str; 10] = [
        "", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz",
    ];
    const TENS: [&str; 10] = [
        "", "on", "yirmi", "otuz", "kırk", "elli", "altmış", "yetmiş", "seksen", "doksan",
    ];

    let hundreds = (rem / 100) as usize;
    let ten = ((rem % 100) / 10) as usize;
    let one = (rem % 10) as usize;
    if hundreds == 1 {
        parts.push("yüz".to_string());
    } else if hundreds > 1 {
        parts.push(format!("{} yüz", ONES[hundreds]));
    }
    if ten > 0 {
        parts.push(TENS[ten].to_string());
    }
    if one > 0 {
        parts.push(ONES[one].to_string());
    }
}

#[must_use]
fn number_to_turkish_words(n: u64) -> String {
    if n == 0 {
        return "sıfır".to_string();
    }

    const SCALES: [(u64, &str); 5] = [
        (1_000_000_000_000_000_000, "kentilyon"),
        (1_000_000_000_000_000, "katrilyon"),
        (1_000_000_000_000, "trilyon"),
        (1_000_000_000, "milyar"),
        (1_000_000, "milyon"),
    ];

    let mut rem = n;
    let mut parts: Vec<String> = Vec::new();

    for (divisor, label) in SCALES {
        if rem >= divisor {
            let group = rem / divisor;
            rem %= divisor;
            push_under_1000(&mut parts, group);
            parts.push(label.to_string());
        }
    }

    if rem >= 1_000 {
        let thousands = rem / 1_000;
        rem %= 1_000;
        if thousands == 1 {
            parts.push("bin".to_string());
        } else {
            push_under_1000(&mut parts, thousands);
            parts.push("bin".to_string());
        }
    }

    if rem > 0 {
        push_under_1000(&mut parts, rem);
    }

    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_display_text_while_generating_turkish_phonetic_proxies() {
        let input = vec![
            "Claude".to_string(),
            "3.".to_string(),
            "%20".to_string(),
            "İstanbul".to_string(),
        ];
        let proxies = build_turkish_phonetic_proxies(&input);
        assert_eq!(proxies[0].display_word, "Claude");
        assert_eq!(proxies[0].proxy_text, "klad");
        assert_eq!(proxies[1].display_word, "3.");
        assert_eq!(proxies[1].proxy_text, "üçüncü");
        assert_eq!(proxies[2].display_word, "%20");
        assert_eq!(proxies[2].proxy_text, "yüzde yirmi");
        assert_eq!(proxies[3].proxy_text, "istanbul");
    }

    #[test]
    fn converts_turkish_ordinals_above_ten_accurately() {
        let cases = [
            ("11.", "on birinci"),
            ("12.", "on ikinci"),
            ("14.", "on dördüncü"),
            ("20.", "yirminci"),
            ("30.", "otuzuncu"),
            ("40.", "kırkıncı"),
            ("50.", "ellinci"),
            ("60.", "altmışıncı"),
            ("70.", "yetmişinci"),
            ("80.", "sekseninci"),
            ("90.", "doksanıncı"),
            ("100.", "yüzüncü"),
            ("1000.", "bininci"),
            ("1000000.", "bir milyonuncu"),
            ("1000000000.", "bir milyarıncı"),
        ];
        for (input, expected) in cases {
            assert_eq!(to_turkish_phonetic_proxy(input), expected, "input={input}");
        }
    }

    #[test]
    fn supports_million_and_billion_numbers_and_dotted_thousands() {
        assert_eq!(to_turkish_phonetic_proxy("1000000"), "bir milyon");
        assert_eq!(to_turkish_phonetic_proxy("1.000.000"), "bir milyon");
        assert_eq!(
            to_turkish_phonetic_proxy("2500000"),
            "iki milyon beş yüz bin"
        );
        assert_eq!(to_turkish_phonetic_proxy("1000000000"), "bir milyar");
        assert_eq!(
            to_turkish_phonetic_proxy("3040005006"),
            "üç milyar kırk milyon beş bin altı"
        );
    }

    #[test]
    fn handles_mixed_forms_and_apostrophe_suffixes_preserving_display() {
        let inputs = vec![
            "Claude'un".to_string(),
            "GPT-4o".to_string(),
            "%20'si".to_string(),
            "2026'da".to_string(),
            "OpenAI\u{2019}nin".to_string(),
            "3.'ye".to_string(),
            "4K".to_string(),
            "I\u{0307}stanbul'da".to_string(),
            "i\u{0307}stanbul".to_string(),
            "ISIK".to_string(),
        ];
        let proxies = build_turkish_phonetic_proxies(&inputs);
        let expected = [
            "kladun",
            "cipiti dört o",
            "yüzde yirmisi",
            "iki bin yirmi altıda",
            "opıneyaynin",
            "üçüncüye",
            "dört k",
            "istanbulda",
            "istanbul",
            "ısık",
        ];
        for (idx, exp) in expected.iter().enumerate() {
            assert_eq!(proxies[idx].display_word, inputs[idx]);
            assert_eq!(proxies[idx].proxy_text, *exp, "display={}", inputs[idx]);
        }
    }

    #[test]
    fn converts_decimals_suffix_percentages_and_currencies() {
        let cases = [
            ("3,14", "üç virgül on dört"),
            ("3.5", "üç nokta beş"),
            ("3,05", "üç virgül sıfır beş"),
            ("%20,5", "yüzde yirmi virgül beş"),
            ("20%", "yüzde yirmi"),
            ("20,5%", "yüzde yirmi virgül beş"),
            ("20%.", "yüzde yirmi"),
            ("$100", "yüz dolar"),
            ("$10,50", "on virgül elli dolar"),
            ("100$", "yüz dolar"),
            ("€50", "elli euro"),
            ("₺100", "yüz lira"),
            ("₺1.000,50", "bin virgül elli lira"),
        ];
        for (input, expected) in cases {
            assert_eq!(to_turkish_phonetic_proxy(input), expected, "input={input}");
        }
    }

    #[test]
    fn normalizes_nfd_combining_marks_before_trimming_or_splitting() {
        let nfd_ali = "ALI\u{0307}";
        let nfd_hos_comma = "HOS\u{0327},";
        let nfd_3guc = "3GU\u{0308}C\u{0327}";

        assert_eq!(to_turkish_phonetic_proxy(nfd_ali), "ali");
        assert_eq!(to_turkish_phonetic_proxy(nfd_hos_comma), "hoş");
        assert_eq!(to_turkish_phonetic_proxy(nfd_3guc), "üç güç");
    }
}
