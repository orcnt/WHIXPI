use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use whixpi_core::{DmmDocument, Result, WordRecord};

use crate::paragraphs::group_prose_paragraphs;
use crate::util;

const ASS_SILENCE_SPLIT_SECS: f64 = 0.7;
const ASS_FALLBACK_MAX_WORDS: usize = 8;

/// Writes sentence-level SRT (`<stem>_cumle.srt`, 1-based, UTF-8 without BOM).
pub(crate) fn write_sentence_srt(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, "_cumle.srt");
    let mut out = String::new();
    let mut idx = 1usize;

    for sentence in &doc.sentences {
        let Some((start, end)) = util::valid_span(sentence.start, sentence.end) else {
            continue;
        };
        let Some((start_ms, end_ms)) = util::nonzero_ms_span(start, end) else {
            continue;
        };
        let start_ts = util::format_srt_ts_ms(start_ms);
        let end_ts = util::format_srt_ts_ms(end_ms);
        let text = sanitize_cue_multiline(&sentence.text);
        if text.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{idx}\n{start_ts} --> {end_ts}\n{text}\n");
        idx += 1;
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes word-level SRT (`<stem>_kelime.srt`, `Timed` words only, 1-based).
pub(crate) fn write_word_srt_words(words: &[WordRecord], output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, "_kelime.srt");
    let mut out = String::new();
    let mut idx = 1usize;

    for word in words {
        let Some((start, end)) = util::timed_word_span(word) else {
            continue;
        };
        let Some((start_ms, end_ms)) = util::nonzero_ms_span(start, end) else {
            continue;
        };
        let start_ts = util::format_srt_ts_ms(start_ms);
        let end_ts = util::format_srt_ts_ms(end_ms);
        let text = sanitize_cue_multiline(&word.word);
        if text.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{idx}\n{start_ts} --> {end_ts}\n{text}\n");
        idx += 1;
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes readable plain transcript text (`<stem>_duz_metin.txt`, UTF-8 without BOM)
/// grouped into natural, sentence-complete paragraphs separated by blank lines.
pub(crate) fn write_plain_txt(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, "_duz_metin.txt");
    let paragraphs = group_prose_paragraphs(doc, false);

    let mut out = String::new();
    for (idx, para) in paragraphs.iter().enumerate() {
        if idx > 0 {
            out.push_str("\n\n");
        }
        out.push_str(&para.text);
    }
    if !out.is_empty() {
        out.push('\n');
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes timed plain text (`<stem>_zamanli.txt`, v1 format: `[HH:MM:SS,mmm] metin [HH:MM:SS,mmm]`).
pub(crate) fn write_timed_txt(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, "_zamanli.txt");
    let mut out = String::new();

    for sentence in &doc.sentences {
        let start_str = sentence
            .start
            .and_then(util::format_srt_ts)
            .unwrap_or_else(|| "--:--:--,---".to_string());
        let end_str = sentence
            .end
            .and_then(util::format_srt_ts)
            .unwrap_or_else(|| "--:--:--,---".to_string());
        let text = util::sanitize_single_line(&sentence.text);
        let _ = writeln!(out, "[{start_str}] {text} [{end_str}]");
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes WebVTT subtitles (`<stem>.vtt`, `WEBVTT` header + `HH:MM:SS.mmm --> HH:MM:SS.mmm`).
pub(crate) fn write_vtt(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".vtt");
    let mut out = String::from("WEBVTT\n\n");
    let mut idx = 1usize;

    for sentence in &doc.sentences {
        let Some((start, end)) = util::valid_span(sentence.start, sentence.end) else {
            continue;
        };
        let Some((start_ms, end_ms)) = util::nonzero_ms_span(start, end) else {
            continue;
        };
        let start_ts = util::format_vtt_ts_ms(start_ms);
        let end_ts = util::format_vtt_ts_ms(end_ms);
        let raw_text = sanitize_cue_multiline(&sentence.text);
        if raw_text.is_empty() {
            continue;
        }
        let escaped_text = escape_vtt_text(&raw_text);
        let cue_text = match sentence.speaker.as_deref().map(util::sanitize_single_line) {
            Some(ref speaker) if !speaker.is_empty() => {
                let safe_speaker = escape_vtt_text(&speaker.replace(['<', '>'], ""));
                if safe_speaker.is_empty() {
                    escaped_text
                } else {
                    format!("<v {safe_speaker}>{escaped_text}")
                }
            }
            _ => escaped_text,
        };
        let _ = writeln!(out, "{idx}\n{start_ts} --> {end_ts}\n{cue_text}\n");
        idx += 1;
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes Advanced SubStation Alpha karaoke script (`<stem>.ass`, `{\kf<cs>}` word timing).
pub(crate) fn write_ass_karaoke(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".ass");
    let title = util::document_title(doc);

    let mut out = String::new();
    let _ = write!(
        out,
        "[Script Info]\n\
         ; Script generated by WHIXPI\n\
         Title: {title}\n\
         ScriptType: v4.00+\n\
         WrapStyle: 0\n\
         ScaledBorderAndShadow: yes\n\
         PlayResX: 1920\n\
         PlayResY: 1080\n\
         YCbCr Matrix: TV.709\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,56,&H00FFFFFF,&H0000A5FF,&H00101010,&H80000000,-1,0,0,0,100,100,0,0,1,3,1,2,60,60,48,1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );

    let timed_words: Vec<(&WordRecord, f64, f64)> = doc
        .words
        .iter()
        .filter_map(|w| util::timed_word_span(w).map(|(s, e)| (w, s, e)))
        .collect();
    let untimed_tokens: Vec<&str> = doc
        .words
        .iter()
        .filter(|w| util::timed_word_span(w).is_none())
        .flat_map(|w| w.word.split_whitespace())
        .collect();

    if !doc.sentences.is_empty() {
        let (bucketed, orphan_words, matched_sequentially) = if let Some(seq_all) =
            partition_all_words_sequentially(&doc.sentences, &doc.words)
        {
            (seq_all, Vec::new(), true)
        } else if let Some(seq_timed) = partition_words_sequentially(&doc.sentences, &timed_words) {
            let converted: Vec<Vec<MaybeTimedWordRef<'_>>> = seq_timed
                .into_iter()
                .map(|b| b.into_iter().map(|(w, s, e)| (w, Some((s, e)))).collect())
                .collect();
            (converted, Vec::new(), true)
        } else {
            let mut buckets: Vec<Vec<MaybeTimedWordRef<'_>>> =
                vec![Vec::new(); doc.sentences.len()];
            let mut orphans: Vec<(&WordRecord, f64, f64)> = Vec::new();
            for &(word, ws, we) in &timed_words {
                let mid = (ws + we) * 0.5;
                let matched = doc.sentences.iter().position(|sent| {
                    util::valid_span(sent.start, sent.end)
                        .is_some_and(|(ss, se)| mid >= ss - 0.05 && mid <= se + 0.05)
                });
                if let Some(sent_idx) = matched
                    && let Some(bucket) = buckets.get_mut(sent_idx)
                {
                    bucket.push((word, Some((ws, we))));
                } else {
                    orphans.push((word, ws, we));
                }
            }
            (buckets, orphans, false)
        };

        for (sent_idx, sentence) in doc.sentences.iter().enumerate() {
            let Some((ss, se)) = util::valid_span(sentence.start, sentence.end) else {
                continue;
            };
            let speaker = sentence
                .speaker
                .as_deref()
                .map(|s| sanitize_ass_text(s).replace(',', ";"))
                .unwrap_or_default();

            let words_in_sentence = bucketed.get(sent_idx).map(Vec::as_slice).unwrap_or(&[]);
            // In midpoint fallback, if `sentence.text` contains an untimed word from `doc.words`
            // that is missing from the timed-only bucket, emit the full sentence text so no word
            // is silently dropped.
            let missing_untimed_tokens = !matched_sequentially
                && !untimed_tokens.is_empty()
                && !words_in_sentence.is_empty()
                && sentence.text.split_whitespace().any(|tok| {
                    untimed_tokens.contains(&tok)
                        && !words_in_sentence
                            .iter()
                            .flat_map(|(w, _)| w.word.split_whitespace())
                            .any(|bt| bt == tok)
                });

            if !words_in_sentence.is_empty() && !missing_untimed_tokens {
                // Always preserve the sentence's own validated span `(ss, se)` so ASS dialogues
                // stay strictly aligned with SRT/VTT and never overlap adjacent sentences.
                let (Some(start_ts), Some(end_ts)) =
                    (util::format_ass_ts(ss), util::format_ass_ts(se))
                else {
                    continue;
                };
                let karaoke = build_karaoke_text_mixed(words_in_sentence, ss, se);
                let _ = writeln!(
                    out,
                    "Dialogue: 0,{start_ts},{end_ts},Default,{speaker},0,0,0,,{karaoke}"
                );
            } else {
                let (Some(start_ts), Some(end_ts)) =
                    (util::format_ass_ts(ss), util::format_ass_ts(se))
                else {
                    continue;
                };
                let dur_cs = util::secs_to_centis(se)
                    .unwrap_or(0)
                    .saturating_sub(util::secs_to_centis(ss).unwrap_or(0));
                let text = sanitize_ass_text(&sentence.text);
                let _ = writeln!(
                    out,
                    "Dialogue: 0,{start_ts},{end_ts},Default,{speaker},0,0,0,,{{\\kf{dur_cs}}}{text}"
                );
            }
        }

        append_grouped_word_karaoke(&mut out, &orphan_words);
    } else {
        append_grouped_word_karaoke(&mut out, &timed_words);
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes LRC lyrics (`<stem>.lrc`, `[MM:SS.xx]` timestamps).
pub(crate) fn write_lrc(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".lrc");
    let title = util::document_title(doc);
    let lang = util::sanitize_single_line(&doc.source.language);

    let mut out = String::new();
    let _ = writeln!(out, "[ti:{title}]");
    let _ = writeln!(out, "[la:{lang}]");
    let _ = writeln!(out, "[by:WHIXPI]");

    let mut timed_sentences: Vec<(u64, String, String)> = doc
        .sentences
        .iter()
        .filter_map(|sentence| {
            let (start, _end) = util::valid_span(sentence.start, sentence.end)?;
            let start_cs = util::secs_to_centis(start)?;
            let ts = util::format_lrc_ts(start)?;
            let text = util::sanitize_single_line(&sentence.text);
            if text.is_empty() {
                return None;
            }
            Some((start_cs, ts, text))
        })
        .collect();
    timed_sentences.sort_by_key(|(start_cs, _, _)| *start_cs);

    let mut wrote_any_sentence = false;
    for (_start_cs, ts, text) in timed_sentences {
        let _ = writeln!(out, "[{ts}] {text}");
        wrote_any_sentence = true;
    }

    if !wrote_any_sentence {
        let timed_words: Vec<(&WordRecord, f64, f64)> = doc
            .words
            .iter()
            .filter_map(|w| util::timed_word_span(w).map(|(s, e)| (w, s, e)))
            .collect();
        for group in group_words(&timed_words) {
            let Some((_, first_start, _)) = group.first().copied() else {
                continue;
            };
            let Some(ts) = util::format_lrc_ts(first_start) else {
                continue;
            };
            let line = group
                .iter()
                .map(|(w, _, _)| util::sanitize_single_line(&w.word))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !line.is_empty() {
                let _ = writeln!(out, "[{ts}] {line}");
            }
        }
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

/// Writes Obsidian / 2nd-Brain compatible Markdown (`<stem>.md`) with YAML frontmatter.
pub(crate) fn write_markdown(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".md");
    let title = util::document_title(doc);
    let source = util::safe_file_name(&doc.source.file_name);
    let language = util::sanitize_single_line(&doc.source.language);
    let mode = util::sanitize_single_line(&doc.processing.content_mode);
    let model = util::sanitize_single_line(&doc.processing.model_name);
    let duration_yaml = match doc.source.duration_seconds {
        Some(d) if d.is_finite() => format!("{}", util::normalize_zero(d)),
        _ => "null".to_string(),
    };

    let mut out = String::new();
    let _ = writeln!(out, "---");
    let _ = writeln!(out, "title: {}", yaml_quote(&title));
    let _ = writeln!(out, "source: {}", yaml_quote(&source));
    let _ = writeln!(out, "language: {}", yaml_quote(&language));
    let _ = writeln!(out, "mode: {}", yaml_quote(&mode));
    let _ = writeln!(out, "model: {}", yaml_quote(&model));
    let _ = writeln!(out, "duration_seconds: {duration_yaml}");
    let _ = writeln!(out, "word_count: {}", doc.validation.total_words);
    let _ = writeln!(out, "schema: {}", yaml_quote(&doc.schema_version));
    let _ = writeln!(out, "---\n");
    let _ = writeln!(out, "# {title}\n");

    let paragraphs = group_prose_paragraphs(doc, true);
    for para in paragraphs {
        let ts_label = para
            .start
            .and_then(util::format_mm_ss)
            .unwrap_or_else(|| "--:--".to_string());
        if let Some(speaker) = para.speaker.as_deref()
            && !speaker.is_empty()
        {
            let _ = writeln!(out, "**[{ts_label}] {speaker}:** {}\n", para.text);
        } else {
            let _ = writeln!(out, "**[{ts_label}]** {}\n", para.text);
        }
    }

    util::write_utf8_no_bom(&path, &out)?;
    Ok(path)
}

fn sanitize_cue_multiline(text: &str) -> String {
    let normalized = util::normalize_newlines(text);
    normalized
        .lines()
        .map(|line| {
            let mut clean = String::with_capacity(line.len());
            for ch in line.chars() {
                if ch == '\t' {
                    clean.push(' ');
                } else if !ch.is_control() {
                    clean.push(ch);
                }
            }
            let mut trimmed = clean.trim().to_string();
            while trimmed.contains("-->") {
                trimmed = trimmed.replace("-->", "->");
            }
            trimmed
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_vtt_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Neutralizes ASS override braces (`{`, `}`), backslash line/space escapes (`\N`, `\n`, `\h`), and control newlines.
fn sanitize_ass_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => out.push('('),
            '}' => out.push(')'),
            '\\' if matches!(chars.peek(), Some('N' | 'n' | 'h')) => {
                let _ = chars.next();
                out.push(' ');
            }
            '\r' | '\n' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    util::sanitize_single_line(&out)
}

fn centis_duration(start: f64, end: f64) -> u64 {
    let start_cs = util::secs_to_centis(start).unwrap_or(0);
    let end_cs = util::secs_to_centis(end).unwrap_or(start_cs);
    let diff = end_cs.saturating_sub(start_cs);
    if diff == 0 && end > start { 1 } else { diff }
}

fn build_karaoke_text_mixed(
    words: &[MaybeTimedWordRef<'_>],
    line_start: f64,
    line_end: f64,
) -> String {
    let mut out = String::new();
    let line_start_cs = util::secs_to_centis(line_start).unwrap_or(0);
    let line_end_cs = util::secs_to_centis(line_end)
        .unwrap_or(line_start_cs)
        .max(line_start_cs);
    let mut cursor_cs = line_start_cs;

    for (idx, &(word, span_opt)) in words.iter().enumerate() {
        let safe_word = sanitize_ass_text(&word.word);
        if let Some((ws, we)) = span_opt {
            let remaining_cs = line_end_cs.saturating_sub(cursor_cs);
            let start_cs = util::secs_to_centis(ws).unwrap_or(cursor_cs);
            let gap_cs = start_cs.saturating_sub(cursor_cs).min(remaining_cs);
            if gap_cs > 0 {
                let _ = write!(out, "{{\\k{gap_cs}}}");
                cursor_cs = cursor_cs.saturating_add(gap_cs);
            }

            let remaining_after_gap = line_end_cs.saturating_sub(cursor_cs);
            let dur_cs = if start_cs < cursor_cs {
                let word_end_cs = util::secs_to_centis(we).unwrap_or(cursor_cs);
                word_end_cs
                    .saturating_sub(cursor_cs)
                    .min(remaining_after_gap)
            } else {
                centis_duration(ws, we).min(remaining_after_gap)
            };
            if idx > 0 {
                out.push(' ');
            }
            let _ = write!(out, "{{\\kf{dur_cs}}}{safe_word}");
            cursor_cs = cursor_cs.saturating_add(dur_cs);
        } else {
            // Untimed word: keep text verbatim with 0 cs karaoke sweep without fabricating timing.
            if idx > 0 {
                out.push(' ');
            }
            let _ = write!(out, "{{\\kf0}}{safe_word}");
        }
    }

    out
}

fn build_karaoke_text(words: &[(&WordRecord, f64, f64)], line_start: f64, line_end: f64) -> String {
    let mixed: Vec<MaybeTimedWordRef<'_>> =
        words.iter().map(|&(w, s, e)| (w, Some((s, e)))).collect();
    build_karaoke_text_mixed(&mixed, line_start, line_end)
}

fn group_words<'a>(words: &[(&'a WordRecord, f64, f64)]) -> Vec<Vec<(&'a WordRecord, f64, f64)>> {
    let mut groups: Vec<Vec<(&WordRecord, f64, f64)>> = Vec::new();
    let mut current: Vec<(&WordRecord, f64, f64)> = Vec::new();

    for &(word, ws, we) in words {
        if let Some(&(_, _, prev_end)) = current.last()
            && (ws - prev_end >= ASS_SILENCE_SPLIT_SECS || current.len() >= ASS_FALLBACK_MAX_WORDS)
        {
            groups.push(current);
            current = Vec::new();
        }
        current.push((word, ws, we));
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

fn append_grouped_word_karaoke(out: &mut String, words: &[(&WordRecord, f64, f64)]) {
    for group in group_words(words) {
        let (Some(&(_, first_start, _)), Some(&(_, _, last_end))) = (group.first(), group.last())
        else {
            continue;
        };
        let (Some(start_ts), Some(end_ts)) = (
            util::format_ass_ts(first_start),
            util::format_ass_ts(last_end),
        ) else {
            continue;
        };
        let karaoke = build_karaoke_text(&group, first_start, last_end);
        let _ = writeln!(
            out,
            "Dialogue: 0,{start_ts},{end_ts},Default,,0,0,0,,{karaoke}"
        );
    }
}

type TimedWordRef<'a> = (&'a WordRecord, f64, f64);
type MaybeTimedWordRef<'a> = (&'a WordRecord, Option<(f64, f64)>);

/// Maps all `doc.words` (including untimed words) strictly in document order onto `sentences`.
fn partition_all_words_sequentially<'a>(
    sentences: &[whixpi_core::SentenceRecord],
    all_words: &'a [WordRecord],
) -> Option<Vec<Vec<MaybeTimedWordRef<'a>>>> {
    if all_words.is_empty() {
        return None;
    }
    let mut buckets: Vec<Vec<MaybeTimedWordRef<'a>>> = vec![Vec::new(); sentences.len()];
    let mut word_cursor = 0usize;

    for (sent_idx, sentence) in sentences.iter().enumerate() {
        if util::valid_span(sentence.start, sentence.end).is_none() {
            continue;
        }
        let sent_tokens: Vec<&str> = sentence.text.split_whitespace().collect();
        if sent_tokens.is_empty() {
            continue;
        }

        let mut tok_pos = 0usize;
        let bucket = &mut buckets[sent_idx];
        while tok_pos < sent_tokens.len() {
            let word = all_words.get(word_cursor)?;
            let word_tokens: Vec<&str> = word.word.split_whitespace().collect();
            if word_tokens.is_empty()
                || tok_pos + word_tokens.len() > sent_tokens.len()
                || sent_tokens[tok_pos..tok_pos + word_tokens.len()] != word_tokens[..]
            {
                return None;
            }
            bucket.push((word, util::timed_word_span(word)));
            tok_pos += word_tokens.len();
            word_cursor += 1;
        }
    }

    (word_cursor == all_words.len()).then_some(buckets)
}

/// Maps `timed_words` strictly in document order onto `sentences` by matching whitespace-delimited
/// tokens (including multi-word glossary `WordRecord`s and multiline cue text). Returns `Some` only
/// when every timed word is consumed cleanly in exact order; otherwise callers fall back to midpoint
/// bucketing for synthetic documents whose sentence text intentionally diverges from `doc.words`.
fn partition_words_sequentially<'a>(
    sentences: &[whixpi_core::SentenceRecord],
    timed_words: &[TimedWordRef<'a>],
) -> Option<Vec<Vec<TimedWordRef<'a>>>> {
    if timed_words.is_empty() {
        return None;
    }
    let mut buckets: Vec<Vec<(&'a WordRecord, f64, f64)>> = vec![Vec::new(); sentences.len()];
    let mut word_cursor = 0usize;

    for (sent_idx, sentence) in sentences.iter().enumerate() {
        if util::valid_span(sentence.start, sentence.end).is_none() {
            continue;
        }
        let sent_tokens: Vec<&str> = sentence.text.split_whitespace().collect();
        if sent_tokens.is_empty() {
            continue;
        }

        let mut tok_pos = 0usize;
        let bucket = &mut buckets[sent_idx];
        while tok_pos < sent_tokens.len() {
            let &(word, ws, we) = timed_words.get(word_cursor)?;
            let word_tokens: Vec<&str> = word.word.split_whitespace().collect();
            if word_tokens.is_empty()
                || tok_pos + word_tokens.len() > sent_tokens.len()
                || sent_tokens[tok_pos..tok_pos + word_tokens.len()] != word_tokens[..]
            {
                return None;
            }
            bucket.push((word, ws, we));
            tok_pos += word_tokens.len();
            word_cursor += 1;
        }
    }

    (word_cursor == timed_words.len()).then_some(buckets)
}

/// Formats a string as a safe YAML 1.2 double-quoted scalar (matching JSON escaping).
fn yaml_quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tempfile::tempdir;
    use whixpi_core::{ProcessingMetadata, SentenceRecord, SourceMetadata, ValidationSummary};

    fn minimal_doc(sentences: Vec<SentenceRecord>, words: Vec<WordRecord>) -> DmmDocument {
        DmmDocument {
            schema_version: "1.0".to_string(),
            source: SourceMetadata {
                file_name: "ornek.mp4".to_string(),
                language: "tr".to_string(),
                duration_seconds: Some(5.0),
            },
            status: "success".to_string(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".to_string(),
                model_name: "test".to_string(),
                content_mode: "video".to_string(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".to_string(),
                max_words: "0".to_string(),
                base_limit: 75,
                alignment_engine: "none".to_string(),
                device: "cpu".to_string(),
                cuda_available: false,
                ffmpeg_source: "symphonia_native".to_string(),
                ffmpeg_executable: "symphonia_native".to_string(),
                gpu_name: None,
                compute_type: None,
            },
            sentences,
            words,
            validation: ValidationSummary::default(),
        }
    }

    #[test]
    fn f3_ass_single_untimed_word_never_drops_text_or_overlaps_dialogues()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let stem = dir.path().join("untimed_ass");
        let doc = minimal_doc(
            vec![
                SentenceRecord {
                    id: 1,
                    text: "Merhaba sevgili dünya".to_string(),
                    start: Some(0.0),
                    end: Some(2.0),
                    speaker: None,
                },
                SentenceRecord {
                    id: 2,
                    text: "İkinci satır".to_string(),
                    start: Some(2.1),
                    end: Some(3.5),
                    speaker: None,
                },
            ],
            vec![
                WordRecord::from_raw(1, "Merhaba".into(), Some(0.0), Some(0.6), Some(0.9)),
                WordRecord::from_raw(2, "sevgili".into(), None, None, None),
                WordRecord::from_raw(3, "dünya".into(), Some(1.2), Some(2.0), Some(0.9)),
                // Deliberate backward jitter < 2.1s that must NOT pull Dialogue 2 before 2.10s.
                WordRecord::from_raw(4, "İkinci".into(), Some(1.95), Some(2.6), Some(0.8)),
                WordRecord::from_raw(5, "satır".into(), Some(2.7), Some(3.5), Some(0.9)),
            ],
        );

        let path = write_ass_karaoke(&doc, &stem)?;
        let raw = std::fs::read_to_string(path)?;
        let dialogues: Vec<&str> = raw
            .lines()
            .filter_map(|l| l.strip_prefix("Dialogue: "))
            .collect();
        assert_eq!(dialogues.len(), 2);
        assert!(dialogues[0].contains("Merhaba"));
        assert!(dialogues[0].contains("sevgili"));
        assert!(dialogues[0].contains("dünya"));
        assert!(dialogues[0].starts_with("0,0:00:00.00,0:00:02.00,"));
        assert!(dialogues[1].starts_with("0,0:00:02.10,0:00:03.50,"));
        Ok(())
    }

    #[test]
    fn f3_srt_neutralizes_arrow_control_chars_empty_words_zero_ms_and_99h_centis()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let stem = dir.path().join("srt_hardening");
        let doc = minimal_doc(
            vec![SentenceRecord {
                id: 1,
                text: "a --> b ---> c\u{0007}".to_string(),
                start: Some(1.0),
                end: Some(1.0),
                speaker: None,
            }],
            vec![
                WordRecord::from_raw(1, "   \u{0007}  ".into(), Some(0.1), Some(0.2), Some(0.9)),
                WordRecord::from_raw(2, "x-->y".into(), Some(2.0), Some(2.0), Some(0.9)),
            ],
        );

        let s_path = write_sentence_srt(&doc, &stem)?;
        let s_raw = std::fs::read_to_string(s_path)?;
        assert!(s_raw.contains("00:00:01,000 --> 00:00:01,001\n"));
        assert!(s_raw.contains("a -> b -> c\n"));
        assert!(!s_raw.contains('\u{0007}'));
        assert_eq!(s_raw.matches("-->").count(), 1);

        let w_path = write_word_srt_words(&doc.words, &stem)?;
        let w_raw = std::fs::read_to_string(w_path)?;
        assert!(w_raw.starts_with("1\n00:00:02,000 --> 00:00:02,001\nx->y\n"));
        assert_eq!(w_raw.matches("-->").count(), 1);

        assert_eq!(util::secs_to_centis(359_999.999), Some(35_999_999));
        assert_eq!(
            util::format_ass_ts(359_999.999).as_deref(),
            Some("99:59:59.99")
        );
        Ok(())
    }
}
