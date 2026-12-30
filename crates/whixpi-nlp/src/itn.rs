use std::ops::Range;

use crate::casing::tr_to_lowercase;

/// Narrow, safe Turkish inverse text normalization (ITN).
///
/// Converts unambiguous spoken patterns such as `"yüzde yirmi"` -> `"%20"` and
/// `"yirmi dolar"` -> `"20 dolar"` (>= 10 per Netflix TR I.13) while strictly
/// preserving ordinals (`"üçüncü"`, `"3."`, `"1."`), small standalone numbers,
/// and English technical terms.
#[must_use]
pub fn apply_narrow_turkish_itn(text: &str) -> String {
    apply_narrow_turkish_itn_preserving(text, &[])
}

pub(crate) struct ItnToken<'a> {
    pub(crate) slice: &'a str,
    pub(crate) protected: bool,
}

#[must_use]
pub(crate) fn apply_narrow_turkish_itn_preserving(
    text: &str,
    protected_ranges: &[Range<usize>],
) -> String {
    let ws_tokens = split_ws_tokens(text);
    if ws_tokens.is_empty() {
        return text.to_string();
    }
    let tokens: Vec<ItnToken<'_>> = ws_tokens
        .iter()
        .map(|tok| ItnToken {
            slice: tok.slice,
            protected: overlaps_any(&tok.char_range, protected_ranges),
        })
        .collect();

    let mut out = String::with_capacity(text.len());
    let mut idx = 0usize;

    while idx < tokens.len() {
        if !out.is_empty() {
            out.push(' ');
        }

        let tok = &tokens[idx];

        if !tok.protected {
            let (lead, core, trail) = peel_punct(tok.slice);
            let core_lower = tr_to_lowercase(core);

            // Pattern 1: "yüzde <number words | digits>" -> "%<N>"
            if lead.is_empty()
                && trail.is_empty()
                && core_lower == "yüzde"
                && idx + 1 < tokens.len()
                && let Some((digits, consumed, tail_punct)) = parse_number_run_itn(&tokens, idx + 1)
            {
                out.push('%');
                out.push_str(&digits);
                out.push_str(tail_punct);
                idx += 1 + consumed;
                continue;
            }

            // Pattern 2: "<number words >= 10> <currency>" -> "<N> <currency>" (Netflix TR I.13)
            if lead.is_empty()
                && let Some((value, consumed, trail_after_num)) =
                    parse_word_number_value_itn(&tokens, idx)
                && value >= 10
                && trail_after_num.is_empty()
                && let Some(unit_tok) = tokens.get(idx + consumed)
                && !unit_tok.protected
            {
                let (u_lead, u_core, u_trail) = peel_punct(unit_tok.slice);
                let u_lower = tr_to_lowercase(u_core);
                if u_lead.is_empty() && is_currency_unit(&u_lower) {
                    out.push_str(&value.to_string());
                    out.push(' ');
                    out.push_str(u_core);
                    out.push_str(u_trail);
                    idx += consumed + 1;
                    continue;
                }
            }
        }

        out.push_str(tok.slice);
        idx += 1;
    }

    out
}

pub(crate) fn is_currency_unit(lower: &str) -> bool {
    matches!(lower, "dolar" | "euro" | "lira" | "tl")
}

pub(crate) fn parse_number_run_itn<'a>(
    tokens: &'a [ItnToken<'a>],
    start: usize,
) -> Option<(String, usize, &'a str)> {
    let first = tokens.get(start)?;
    if first.protected {
        return None;
    }
    let (lead, core, trail) = peel_punct(first.slice);
    if !lead.is_empty() {
        return None;
    }
    // Reject ordinals like "3." or "1." right after "yüzde".
    if trail == "." && core.chars().all(|c| c.is_ascii_digit()) && start + 1 < tokens.len() {
        return None;
    }
    if !core.is_empty() && core.chars().all(|c| c.is_ascii_digit()) {
        return Some((core.to_string(), 1, trail));
    }

    parse_word_number_value_itn(tokens, start)
        .map(|(val, count, tail)| (val.to_string(), count, tail))
}

/// Parses a Turkish cardinal number phrase in `0..=999` (strictly rejecting ordinals
/// like `"üçüncü"`, `"birinci"`, and inflected suffixes like `"ellisi"`).
pub(crate) fn parse_word_number_value_itn<'a>(
    tokens: &'a [ItnToken<'a>],
    start: usize,
) -> Option<(u32, usize, &'a str)> {
    let mut idx = start;
    let mut total = 0u32;
    let mut current = 0u32;
    let mut matched_any = false;
    let mut saw_zero = false;
    // Rank guard: 3 = start, 2 = hundreds emitted, 1 = tens emitted, 0 = units emitted.
    let mut rank = 3u8;
    let mut last_trail: &'a str = "";

    while idx < tokens.len() {
        let tok = &tokens[idx];
        if tok.protected {
            break;
        }
        let (lead, core, trail) = peel_punct(tok.slice);
        if !lead.is_empty() {
            break;
        }
        let lower = tr_to_lowercase(core);
        let consumed = match lower.as_str() {
            "sıfır" if !matched_any => {
                saw_zero = true;
                matched_any = true;
                rank = 0;
                true
            }
            "bir" | "iki" | "üç" | "dört" | "beş" | "altı" | "yedi" | "sekiz" | "dokuz" => {
                if saw_zero || rank == 0 {
                    break;
                }
                let val = unit_value(&lower)?;
                current += val;
                matched_any = true;
                // Keep rank > 0 only if this single digit could still multiply "yüz".
                rank = 0;
                true
            }
            "on" | "yirmi" | "otuz" | "kırk" | "elli" | "altmış" | "yetmiş" | "seksen"
            | "doksan" => {
                if saw_zero || rank <= 1 {
                    break;
                }
                let val = tens_value(&lower)?;
                current += val;
                matched_any = true;
                rank = 1;
                true
            }
            "yüz" => {
                if saw_zero || total > 0 || current >= 10 {
                    break;
                }
                let mult = if current == 0 { 1 } else { current };
                total += mult * 100;
                current = 0;
                matched_any = true;
                rank = 2;
                true
            }
            _ => false,
        };

        if !consumed {
            break;
        }

        last_trail = trail;
        idx += 1;

        if !trail.is_empty() || saw_zero {
            break;
        }
    }

    if !matched_any {
        return None;
    }
    let count = idx - start;
    let value = total + current;
    Some((value, count, last_trail))
}

fn unit_value(word: &str) -> Option<u32> {
    match word {
        "bir" => Some(1),
        "iki" => Some(2),
        "üç" => Some(3),
        "dört" => Some(4),
        "beş" => Some(5),
        "altı" => Some(6),
        "yedi" => Some(7),
        "sekiz" => Some(8),
        "dokuz" => Some(9),
        _ => None,
    }
}

fn tens_value(word: &str) -> Option<u32> {
    match word {
        "on" => Some(10),
        "yirmi" => Some(20),
        "otuz" => Some(30),
        "kırk" => Some(40),
        "elli" => Some(50),
        "altmış" => Some(60),
        "yetmiş" => Some(70),
        "seksen" => Some(80),
        "doksan" => Some(90),
        _ => None,
    }
}

pub(crate) fn peel_punct(token: &str) -> (&str, &str, &str) {
    let lead_len = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(token.len(), |(i, _)| i);
    let after_lead = &token[lead_len..];
    let trail_start = after_lead
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(0, |(i, c)| i + c.len_utf8());
    (
        &token[..lead_len],
        &after_lead[..trail_start],
        &after_lead[trail_start..],
    )
}

struct WsToken<'a> {
    slice: &'a str,
    char_range: Range<usize>,
}

fn split_ws_tokens(text: &str) -> Vec<WsToken<'_>> {
    let mut out = Vec::new();
    let mut char_pos = 0usize;
    let mut iter = text.char_indices().peekable();

    while let Some((b_start, ch)) = iter.next() {
        if ch.is_whitespace() {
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
        out.push(WsToken {
            slice: &text[b_start..b_end],
            char_range: c_start..char_pos,
        });
    }

    out
}

fn overlaps_any(range: &Range<usize>, protected: &[Range<usize>]) -> bool {
    protected
        .iter()
        .any(|p| range.start < p.end && p.start < range.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_percent_and_currency_safely() {
        assert_eq!(apply_narrow_turkish_itn("yüzde yirmi"), "%20");
        assert_eq!(apply_narrow_turkish_itn("Yüzde elli sekiz."), "%58.");
        assert_eq!(apply_narrow_turkish_itn("yüzde yüz artış"), "%100 artış");
        assert_eq!(apply_narrow_turkish_itn("yüzde iki yüz elli"), "%250");
        assert_eq!(apply_narrow_turkish_itn("yüzde beş on"), "%5 on");
        assert_eq!(apply_narrow_turkish_itn("yüzde sıfır hata"), "%0 hata");
        assert_eq!(apply_narrow_turkish_itn("yüzde 25 indirim"), "%25 indirim");
        assert_eq!(
            apply_narrow_turkish_itn("yirmi dolar ve beş dolar"),
            "20 dolar ve beş dolar"
        );
    }

    #[test]
    fn preserves_ordinals_inflected_words_and_standalone_percent() {
        let sample = "üçüncü video, yüzde kaç, yüzde üçüncü, bir gün ve 3. bölüm";
        assert_eq!(apply_narrow_turkish_itn(sample), sample);
    }
}
