use whixpi_core::DmmDocument;

use crate::util;

/// Minimum silence gap (seconds) that triggers a new paragraph after a finished sentence.
const PARAGRAPH_GAP_SENTENCE_END_SECS: f64 = 1.5;
/// Minimum silence gap (seconds) that triggers a new paragraph even without terminal punctuation.
const PARAGRAPH_GAP_HARD_SECS: f64 = 2.5;
/// Target completed sentences per readable paragraph before breaking at the next sentence boundary.
const PARAGRAPH_TARGET_SENTENCES: usize = 4;
/// Soft character budget for a readable paragraph (breaks cleanly at sentence end once exceeded).
const PARAGRAPH_SOFT_MAX_CHARS: usize = 420;
/// Hard safety ceiling when the transcript has long unpunctuated stretches.
const PARAGRAPH_HARD_MAX_CHARS: usize = 720;

/// Common Turkish and general abbreviations that end with `.` but do not terminate a sentence.
const NON_TERMINAL_ABBREVS: &[&str] = &[
    "vb", "vs", "ör", "örn", "dr", "prof", "doç", "yrd", "sn", "bkz", "sy", "sf", "st", "no",
    "cad", "sok", "mah", "apt", "tel", "dk", "sn", "yy", "m.ö", "m.s", "mr", "mrs", "ms", "jr",
    "sr", "etc", "e.g", "i.e",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProseParagraph {
    pub start: Option<f64>,
    pub speaker: Option<String>,
    pub text: String,
}

/// Groups subtitle-sized `doc.sentences` (or falls back to `doc.words`) into natural,
/// human-readable prose paragraphs without splitting mid-sentence.
#[must_use]
pub(crate) fn group_prose_paragraphs(
    doc: &DmmDocument,
    split_on_speaker_change: bool,
) -> Vec<ProseParagraph> {
    group_prose_paragraphs_with_options(doc, split_on_speaker_change, false)
}

#[must_use]
pub(crate) fn group_prose_paragraphs_preserve_tabs(
    doc: &DmmDocument,
    split_on_speaker_change: bool,
) -> Vec<ProseParagraph> {
    group_prose_paragraphs_with_options(doc, split_on_speaker_change, true)
}

fn group_prose_paragraphs_with_options(
    doc: &DmmDocument,
    split_on_speaker_change: bool,
    preserve_tabs: bool,
) -> Vec<ProseParagraph> {
    if !doc.sentences.is_empty() {
        return group_sentences(doc, split_on_speaker_change, preserve_tabs);
    }
    if !doc.words.is_empty() {
        return group_words_fallback(doc, preserve_tabs);
    }
    Vec::new()
}

fn sanitize_prose_piece(input: &str, preserve_tabs: bool) -> String {
    if !preserve_tabs {
        return util::sanitize_single_line(input);
    }
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        let mapped = if ch == '\r' || ch == '\n' {
            ' '
        } else if ch == '\t' {
            '\t'
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn group_sentences(
    doc: &DmmDocument,
    split_on_speaker_change: bool,
    preserve_tabs: bool,
) -> Vec<ProseParagraph> {
    let mut paragraphs: Vec<ProseParagraph> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut para_start: Option<f64> = None;
    let mut para_speaker: Option<String> = None;
    let mut prev_end: Option<f64> = None;
    let mut para_chars = 0usize;
    let mut completed_sentences = 0usize;
    let mut last_ended_sentence = false;

    let flush = |paragraphs: &mut Vec<ProseParagraph>,
                 parts: &mut Vec<String>,
                 start: &mut Option<f64>,
                 speaker: &mut Option<String>,
                 chars: &mut usize,
                 completed: &mut usize,
                 last_ended: &mut bool| {
        if parts.is_empty() {
            return;
        }
        paragraphs.push(ProseParagraph {
            start: *start,
            speaker: speaker.take(),
            text: parts.join(" "),
        });
        parts.clear();
        *start = None;
        *chars = 0;
        *completed = 0;
        *last_ended = false;
    };

    for sentence in &doc.sentences {
        let text = sanitize_prose_piece(&sentence.text, preserve_tabs);
        if text.is_empty() {
            continue;
        }
        let text_chars = text.chars().count();
        let speaker = sentence
            .speaker
            .as_deref()
            .map(util::sanitize_single_line)
            .filter(|s| !s.is_empty());

        if !parts.is_empty() {
            let speaker_changed = split_on_speaker_change && speaker != para_speaker;
            let gap_secs = match (prev_end, sentence.start) {
                (Some(pe), Some(cs)) if cs.is_finite() && pe.is_finite() => Some(cs - pe),
                _ => None,
            };
            let gap_split = gap_secs.is_some_and(|gap| {
                (last_ended_sentence && gap >= PARAGRAPH_GAP_SENTENCE_END_SECS)
                    || gap >= PARAGRAPH_GAP_HARD_SECS
            });
            let next_chars = para_chars.saturating_add(1).saturating_add(text_chars);
            let natural_size_split = last_ended_sentence
                && (completed_sentences >= PARAGRAPH_TARGET_SENTENCES
                    || next_chars > PARAGRAPH_SOFT_MAX_CHARS);
            let hard_cap_split = next_chars > PARAGRAPH_HARD_MAX_CHARS;

            if speaker_changed || gap_split || natural_size_split || hard_cap_split {
                flush(
                    &mut paragraphs,
                    &mut parts,
                    &mut para_start,
                    &mut para_speaker,
                    &mut para_chars,
                    &mut completed_sentences,
                    &mut last_ended_sentence,
                );
            }
        }

        if parts.is_empty() {
            para_start = sentence.start.filter(|v| v.is_finite() && *v >= 0.0);
            para_speaker = speaker;
            para_chars = text_chars;
        } else {
            para_chars = para_chars.saturating_add(1).saturating_add(text_chars);
        }

        completed_sentences = completed_sentences.saturating_add(count_sentence_endings(&text));
        last_ended_sentence = ends_sentence(&text);
        parts.push(text);

        if let Some(e) = sentence.end.filter(|v| v.is_finite() && *v >= 0.0) {
            prev_end = Some(e);
        }
    }

    flush(
        &mut paragraphs,
        &mut parts,
        &mut para_start,
        &mut para_speaker,
        &mut para_chars,
        &mut completed_sentences,
        &mut last_ended_sentence,
    );

    paragraphs
}

fn group_words_fallback(doc: &DmmDocument, preserve_tabs: bool) -> Vec<ProseParagraph> {
    let mut paragraphs: Vec<ProseParagraph> = Vec::new();
    let mut words_buf: Vec<String> = Vec::new();
    let mut para_start: Option<f64> = None;
    let mut prev_end: Option<f64> = None;
    let mut para_chars = 0usize;
    let mut completed_sentences = 0usize;
    let mut last_ended_sentence = false;

    for w in &doc.words {
        let token = sanitize_prose_piece(&w.word, preserve_tabs);
        if token.is_empty() {
            continue;
        }
        let tok_chars = token.chars().count();
        let span = util::timed_word_span(w);

        if !words_buf.is_empty() {
            let gap_secs = match (prev_end, span.map(|(s, _)| s)) {
                (Some(pe), Some(cs)) => Some(cs - pe),
                _ => None,
            };
            let gap_split = gap_secs.is_some_and(|gap| {
                (last_ended_sentence && gap >= PARAGRAPH_GAP_SENTENCE_END_SECS)
                    || gap >= PARAGRAPH_GAP_HARD_SECS
            });
            let next_chars = para_chars.saturating_add(1).saturating_add(tok_chars);
            let natural_size_split = last_ended_sentence
                && (completed_sentences >= PARAGRAPH_TARGET_SENTENCES
                    || next_chars > PARAGRAPH_SOFT_MAX_CHARS);
            let hard_cap_split = next_chars > PARAGRAPH_HARD_MAX_CHARS;

            if gap_split || natural_size_split || hard_cap_split {
                paragraphs.push(ProseParagraph {
                    start: para_start,
                    speaker: None,
                    text: words_buf.join(" "),
                });
                words_buf.clear();
                para_start = None;
                para_chars = 0;
                completed_sentences = 0;
            }
        }

        if words_buf.is_empty() {
            para_start = span.map(|(s, _)| s);
            para_chars = tok_chars;
        } else {
            para_chars = para_chars.saturating_add(1).saturating_add(tok_chars);
        }

        let ended = ends_sentence(&token);
        if ended {
            completed_sentences = completed_sentences.saturating_add(1);
        }
        last_ended_sentence = ended;
        words_buf.push(token);

        if let Some((_, e)) = span {
            prev_end = Some(e);
        }
    }

    if !words_buf.is_empty() {
        paragraphs.push(ProseParagraph {
            start: para_start,
            speaker: None,
            text: words_buf.join(" "),
        });
    }

    paragraphs
}

/// Returns true if `token` ends a sentence (ignoring Turkish ordinals like `3.` and common abbreviations).
#[must_use]
pub(crate) fn ends_sentence(text: &str) -> bool {
    let trimmed = strip_closing_delimiters(text.trim());
    if trimmed.is_empty() {
        return false;
    }
    let Some(last_ch) = trimmed.chars().next_back() else {
        return false;
    };
    match last_ch {
        '?' | '!' | '…' => true,
        '.' => {
            if trimmed.ends_with("...") {
                return true;
            }
            let last_word = trimmed
                .split_whitespace()
                .next_back()
                .unwrap_or(trimmed)
                .trim_start_matches(['(', '[', '"', '\'', '“', '‘', '«']);
            let stem = last_word.strip_suffix('.').unwrap_or(last_word);
            if stem.is_empty() {
                return false;
            }
            // Turkish ordinals ("3.", "20.") do not end a sentence.
            if stem.chars().all(|c| c.is_ascii_digit()) {
                return false;
            }
            let lower = tr_lower(stem);
            !NON_TERMINAL_ABBREVS.contains(&lower.as_str())
        }
        _ => false,
    }
}

fn count_sentence_endings(text: &str) -> usize {
    text.split_whitespace().filter(|w| ends_sentence(w)).count()
}

fn strip_closing_delimiters(s: &str) -> &str {
    s.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»'])
}

fn tr_lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}
