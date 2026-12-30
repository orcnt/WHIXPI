use std::ops::Range;

use whixpi_core::ContentMode;

use crate::casing::{is_word_char, match_initial_case, tr_to_lowercase};

const PROTECTED_TECH_TERMS: &[&str] = &[
    "claude",
    "anthropic",
    "openai",
    "gpt",
    "rust",
    "api",
    "vram",
    "onnx",
    "gguf",
    "cuda",
    "directml",
    "http",
    "https",
    "sql",
    "cli",
    "mcp",
    "gui",
    "cpu",
    "gpu",
    "ram",
    "llm",
    "asr",
    "vad",
    "ctc",
    "srt",
    "vtt",
    "ass",
    "lrc",
    "json",
    "csv",
    "toml",
    "utf",
    "ffmpeg",
    "whisper",
    "tauri",
    "svelte",
    "tailwind",
    "github",
    "macos",
    "iphone",
    "pytorch",
    "typescript",
    "javascript",
    "fastapi",
    "windows",
    "linux",
    "stdio",
    "simd",
];

/// Returns true if `token` (ignoring surrounding punctuation) is a known English
/// or technical term that Turkish normalization must never alter.
#[must_use]
pub fn is_protected_tech_term(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| !is_word_char(c));
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.len() >= 2 && trimmed.chars().all(|c| c.is_ascii_uppercase()) {
        return true;
    }
    let lower = tr_to_lowercase(trimmed);
    PROTECTED_TECH_TERMS.contains(&lower.as_str())
        || PROTECTED_TECH_TERMS.contains(&trimmed.to_ascii_lowercase().as_str())
}

/// Applies strictly unambiguous, zero-false-positive Turkish orthography rules.
///
/// Colloquial spoken forms (`yapcam`, `geliyom`, etc.) are preserved when
/// `mode.preset().colloquial_preserve` is `true` (`Film` and `Music` modes).
#[must_use]
pub fn apply_safe_turkish_grammar(text: &str, mode: ContentMode) -> String {
    apply_safe_turkish_grammar_preserving(text, mode, &[]).0
}

#[must_use]
pub(crate) fn apply_safe_turkish_grammar_preserving(
    text: &str,
    mode: ContentMode,
    protected_ranges: &[Range<usize>],
) -> (String, Vec<Range<usize>>) {
    let preserve_colloquial = mode.preset().colloquial_preserve;
    let tokens = tokenize_with_char_ranges(text);
    if tokens.is_empty() {
        return (text.to_string(), protected_ranges.to_vec());
    }

    let mut out = String::with_capacity(text.len());
    let mut prev_byte_end = 0usize;
    let mut idx = 0usize;
    let mut delta_isize = 0isize;
    let mut shifted_ranges: Vec<Range<usize>> = protected_ranges.to_vec();
    let mut range_cursor = 0usize;

    while idx < tokens.len() {
        let tok = &tokens[idx];
        out.push_str(&text[prev_byte_end..tok.byte_range.start]);

        // Advance any protected ranges that ended at or before this token with the accumulated delta.
        while range_cursor < shifted_ranges.len()
            && protected_ranges[range_cursor].start < tok.char_range.start
        {
            let r = protected_ranges[range_cursor].clone();
            shifted_ranges[range_cursor] = shift_range(r, delta_isize);
            range_cursor += 1;
        }

        let is_protected =
            overlaps_any(&tok.char_range, protected_ranges) || is_protected_tech_term(tok.slice);

        // Two-token unambiguous lexicalized `ki` split fixes ("halbu ki" -> "halbuki").
        if !is_protected && idx + 1 < tokens.len() {
            let next = &tokens[idx + 1];
            let between = &text[tok.byte_range.end..next.byte_range.start];
            let next_protected = overlaps_any(&next.char_range, protected_ranges)
                || is_protected_tech_term(next.slice);
            if !next_protected && between == " " {
                let first_lower = tr_to_lowercase(tok.slice);
                let next_lower = tr_to_lowercase(next.slice);
                if let Some(joined) = lexicalized_ki_pair(&first_lower, &next_lower) {
                    let rep = match_initial_case(tok.slice, joined);
                    let old_chars = next.char_range.end - tok.char_range.start;
                    let new_chars = rep.chars().count();
                    delta_isize += (new_chars as isize) - (old_chars as isize);
                    out.push_str(&rep);
                    prev_byte_end = next.byte_range.end;
                    idx += 2;
                    continue;
                }
            }
        }

        if is_protected {
            out.push_str(tok.slice);
        } else {
            let lower = tr_to_lowercase(tok.slice);
            let replacement = safe_spelling_fix(&lower).or_else(|| {
                if preserve_colloquial {
                    None
                } else {
                    colloquial_fix(&lower)
                }
            });
            if let Some(rep) = replacement {
                let cased = match_initial_case(tok.slice, rep);
                let old_chars = tok.char_range.end - tok.char_range.start;
                let new_chars = cased.chars().count();
                delta_isize += (new_chars as isize) - (old_chars as isize);
                out.push_str(&cased);
            } else {
                out.push_str(tok.slice);
            }
        }

        prev_byte_end = tok.byte_range.end;
        idx += 1;
    }

    while range_cursor < shifted_ranges.len() {
        let r = protected_ranges[range_cursor].clone();
        shifted_ranges[range_cursor] = shift_range(r, delta_isize);
        range_cursor += 1;
    }

    out.push_str(&text[prev_byte_end..]);
    (out, shifted_ranges)
}

fn shift_range(range: Range<usize>, delta: isize) -> Range<usize> {
    let start = (range.start as isize).saturating_add(delta).max(0) as usize;
    let end = (range.end as isize)
        .saturating_add(delta)
        .max(start as isize) as usize;
    start..end
}

pub(crate) fn safe_spelling_fix(lower: &str) -> Option<&'static str> {
    match lower {
        "herkez" => Some("herkes"),
        "yalnış" => Some("yanlış"),
        "yanlız" => Some("yalnız"),
        "şöför" => Some("şoför"),
        "egzos" => Some("egzoz"),
        "orjinal" => Some("orijinal"),
        "döküman" => Some("doküman"),
        "kiprik" => Some("kirpik"),
        "herşey" => Some("her şey"),
        "birşey" => Some("bir şey"),
        "hiçbirşey" => Some("hiçbir şey"),
        _ => None,
    }
}

pub(crate) fn colloquial_fix(lower: &str) -> Option<&'static str> {
    match lower {
        "yapcam" | "yapıcam" => Some("yapacağım"),
        "geliyom" => Some("geliyorum"),
        "gidiyom" => Some("gidiyorum"),
        "biliyom" => Some("biliyorum"),
        "istiyom" => Some("istiyorum"),
        "bişey" => Some("bir şey"),
        "noldu" => Some("ne oldu"),
        _ => None,
    }
}

pub(crate) fn lexicalized_ki_pair(first_lower: &str, next_lower: &str) -> Option<&'static str> {
    if next_lower != "ki" {
        return None;
    }
    match first_lower {
        "halbu" => Some("halbuki"),
        "çün" => Some("çünkü"),
        "madem" => Some("mademki"),
        "oysa" => Some("oysaki"),
        "meğer" => Some("meğerki"),
        "bel" => Some("belki"),
        "san" => Some("sanki"),
        _ => None,
    }
}

struct WordToken<'a> {
    slice: &'a str,
    byte_range: Range<usize>,
    char_range: Range<usize>,
}

fn tokenize_with_char_ranges(text: &str) -> Vec<WordToken<'_>> {
    let mut tokens = Vec::new();
    let mut char_idx = 0usize;
    let mut iter = text.char_indices().peekable();

    while let Some((b_start, ch)) = iter.next() {
        if !is_word_char(ch) {
            char_idx += 1;
            continue;
        }
        let c_start = char_idx;
        let mut b_end = b_start + ch.len_utf8();
        char_idx += 1;

        while let Some(&(nb, nch)) = iter.peek() {
            if is_word_char(nch) {
                b_end = nb + nch.len_utf8();
                char_idx += 1;
                let _ = iter.next();
            } else {
                break;
            }
        }

        tokens.push(WordToken {
            slice: &text[b_start..b_end],
            byte_range: b_start..b_end,
            char_range: c_start..char_idx,
        });
    }

    tokens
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
    fn protects_english_technical_terms_and_acronyms() {
        for term in [
            "Claude",
            "OpenAI",
            "FastAPI",
            "Windows",
            "Linux",
            "JavaScript",
            "TypeScript",
            "GPT",
            "Rust",
            "API",
            "VRAM",
            "ONNX",
            "GitHub",
            "macOS",
        ] {
            assert!(
                is_protected_tech_term(term),
                "expected {term} to be protected"
            );
        }
        assert!(!is_protected_tech_term("İstanbul"));
        let sample = "Claude GPT Rust API VRAM için yapcam.";
        assert_eq!(
            apply_safe_turkish_grammar(sample, ContentMode::Video),
            "Claude GPT Rust API VRAM için yapacağım."
        );
    }

    #[test]
    fn fixes_lexicalized_ki_and_unambiguous_spelling_only() {
        assert_eq!(
            apply_safe_turkish_grammar(
                "Madem ki herkes burada, herkez şöför değil.",
                ContentMode::Video
            ),
            "Mademki herkes burada, herkes şoför değil."
        );
        // Must never corrupt ambiguous Turkish endings like `ismi`, `yirmi`, `bölümü`.
        let clean = "İsmi Ali, yirmi yaşında ve 3. bölümü izledi.";
        assert_eq!(apply_safe_turkish_grammar(clean, ContentMode::Video), clean);
    }
}
