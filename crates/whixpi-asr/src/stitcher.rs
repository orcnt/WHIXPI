use unicode_normalization::UnicodeNormalization;
use whixpi_core::{LanguageCode, TimingStatus, WordRecord};

pub(crate) const OVERLAP_TIME_GUARD_SEC: f64 = 0.75;
const DISJOINT_CHUNK_GAP_SEC: f64 = 1.0;
const SINGLE_WORD_DEDUP_MAX_DIFF_SEC: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverlapMatch {
    trim_tail: usize,
    drop_head: usize,
    /// Optional 0-based matched pair `(tail_idx, head_idx)` anchor for Smith-Waterman matches.
    anchor_pair: Option<(usize, usize)>,
}

impl OverlapMatch {
    const fn none() -> Self {
        Self {
            trim_tail: 0,
            drop_head: 0,
            anchor_pair: None,
        }
    }
}

fn has_turkish_diacritic(word: &str) -> bool {
    word.chars().any(|ch| {
        matches!(
            ch,
            'ç' | 'ğ' | 'ı' | 'İ' | 'ö' | 'ş' | 'ü' | 'Ç' | 'Ğ' | 'Ö' | 'Ş' | 'Ü'
        )
    })
}

fn use_turkish_i_folding(
    language: LanguageCode,
    left: &[WordRecord],
    right: &[WordRecord],
) -> bool {
    match language {
        LanguageCode::Tr => true,
        LanguageCode::En => false,
        LanguageCode::Auto => {
            left.iter().any(|w| has_turkish_diacritic(&w.word))
                || right.iter().any(|w| has_turkish_diacritic(&w.word))
        }
    }
}

fn finite_word_end(w: &WordRecord) -> Option<f64> {
    w.end.or(w.start).filter(|t| t.is_finite())
}

fn finite_word_start(w: &WordRecord) -> Option<f64> {
    w.start.or(w.end).filter(|t| t.is_finite())
}

fn single_word_time_diff(a: &WordRecord, b: &WordRecord) -> Option<f64> {
    let a_mid = match (a.start, a.end) {
        (Some(s), Some(e)) if s.is_finite() && e.is_finite() => 0.5 * (s + e),
        (Some(s), None) if s.is_finite() => s,
        (None, Some(e)) if e.is_finite() => e,
        _ => return None,
    };
    let b_mid = match (b.start, b.end) {
        (Some(s), Some(e)) if s.is_finite() && e.is_finite() => 0.5 * (s + e),
        (Some(s), None) if s.is_finite() => s,
        (None, Some(e)) if e.is_finite() => e,
        _ => return None,
    };
    Some((a_mid - b_mid).abs())
}

/// A decoded chunk with its absolute start offset in seconds.
#[derive(Debug, Clone)]
pub struct ChunkWords {
    pub chunk_start_sec: f64,
    pub words: Vec<WordRecord>,
}

/// Stitches an overlapping pair `(left, right)` while restricting overlap-match candidates
/// strictly to `[ov_start_sec - OVERLAP_TIME_GUARD_SEC, ov_end_sec + OVERLAP_TIME_GUARD_SEC]`
/// so repeated phrases outside the actual overlap region can never drop real speech.
#[must_use]
pub(crate) fn stitch_pair_in_time_window(
    left: &[WordRecord],
    right: &[WordRecord],
    ov_start_sec: f64,
    ov_end_sec: f64,
    max_overlap_words: usize,
    language: LanguageCode,
) -> Vec<WordRecord> {
    let mut merged = left.to_vec();
    if right.is_empty() {
        finalize_stitched_words(&mut merged);
        return merged;
    }
    if merged.is_empty() {
        merged.extend(right.iter().cloned());
        finalize_stitched_words(&mut merged);
        return merged;
    }

    let max_window = max_overlap_words.max(1);
    let win_start = ov_start_sec - OVERLAP_TIME_GUARD_SEC;
    let win_end = ov_end_sec + OVERLAP_TIME_GUARD_SEC;

    let tail_count = merged
        .iter()
        .rev()
        .take(max_window)
        .take_while(|w| word_in_time_window(w, win_start, win_end))
        .count();
    let head_count = right
        .iter()
        .take(max_window)
        .take_while(|w| word_in_time_window(w, win_start, win_end))
        .count();

    let ov = if tail_count == 0 || head_count == 0 {
        OverlapMatch::none()
    } else {
        let tail = &merged[merged.len() - tail_count..];
        let head = &right[..head_count];
        let turkish_i = use_turkish_i_folding(language, tail, head);
        let candidate = find_best_overlap(tail, head, turkish_i);
        if is_overlap_temporally_proximate(tail, head, candidate) {
            candidate
        } else {
            OverlapMatch::none()
        }
    };

    if ov.trim_tail > 0 {
        let new_len = merged.len().saturating_sub(ov.trim_tail);
        merged.truncate(new_len);
    }
    if ov.drop_head < right.len() {
        merged.extend(right[ov.drop_head..].iter().cloned());
    }
    finalize_stitched_words(&mut merged);
    merged
}

fn word_in_time_window(w: &WordRecord, win_start: f64, win_end: f64) -> bool {
    match (w.start, w.end) {
        (Some(s), Some(e)) => s.is_finite() && e.is_finite() && e >= win_start && s <= win_end,
        (Some(s), None) => s.is_finite() && s >= win_start && s <= win_end,
        (None, Some(e)) => e.is_finite() && e >= win_start && e <= win_end,
        (None, None) => false,
    }
}

fn finalize_stitched_words(merged: &mut [WordRecord]) {
    // Re-index 1-based deterministically and ensure monotonic non-negative ordering where timed.
    for (idx, w) in merged.iter_mut().enumerate() {
        if let Ok(id) = u32::try_from(idx + 1) {
            w.id = id;
        }
        if w.timing_status == TimingStatus::Timed
            && let (Some(s), Some(e)) = (w.start, w.end)
            && e < s
        {
            w.timing_status = TimingStatus::InvalidTiming;
        }
    }
}

/// Stitches overlapping ASR chunks (e.g., 30s window with 5s overlap) using
/// local sequence alignment (Smith-Waterman style suffix/prefix word match)
/// so duplicate words at chunk boundaries are merged cleanly without losing speech.
///
/// Defaults to Turkish case folding (`LanguageCode::Tr`). For English or Auto
/// transcripts, prefer [`stitch_overlapping_chunks_for_language`].
#[must_use]
pub fn stitch_overlapping_chunks(
    chunks: &[ChunkWords],
    max_overlap_words: usize,
) -> Vec<WordRecord> {
    stitch_overlapping_chunks_for_language(chunks, max_overlap_words, LanguageCode::Tr)
}

/// Language-aware variant of [`stitch_overlapping_chunks`].
///
/// - Applies `'I' -> 'ı'` folding only when `language` is Turkish (or `Auto` with Turkish
///   diacritics present), preventing English `"In"` vs `"in"` mismatches.
/// - Enforces time-proximity checks on all `k >= 1` boundary matches so repeated phrases
///   outside the temporal overlap window are never dropped.
#[must_use]
pub fn stitch_overlapping_chunks_for_language(
    chunks: &[ChunkWords],
    max_overlap_words: usize,
    language: LanguageCode,
) -> Vec<WordRecord> {
    let mut merged: Vec<WordRecord> = Vec::new();
    let max_window = max_overlap_words.max(1);
    let mut prev_chunk_start_sec: Option<f64> = None;

    for chunk in chunks {
        if chunk.words.is_empty() {
            continue;
        }
        if merged.is_empty() {
            merged.extend(chunk.words.iter().cloned());
            prev_chunk_start_sec = Some(chunk.chunk_start_sec);
            continue;
        }

        let tail_len = merged.len().min(max_window);
        let head_len = chunk.words.len().min(max_window);
        let tail = &merged[merged.len() - tail_len..];
        let head = &chunk.words[..head_len];
        let turkish_i = use_turkish_i_folding(language, tail, head);

        let ov = match (
            merged.last().and_then(finite_word_end),
            chunk.words.first().and_then(finite_word_start),
        ) {
            (Some(prev_end), Some(next_start))
                if prev_end + DISJOINT_CHUNK_GAP_SEC < next_start =>
            {
                OverlapMatch::none()
            }
            _ => {
                let candidate = find_best_overlap(tail, head, turkish_i);
                if candidate.drop_head > 0 && is_overlap_temporally_proximate(tail, head, candidate)
                {
                    candidate
                } else {
                    OverlapMatch::none()
                }
            }
        };

        if ov.trim_tail > 0 {
            let new_len = merged.len().saturating_sub(ov.trim_tail);
            merged.truncate(new_len);
        }

        // Fallback when the previous chunk's cutoff tail missed a brief prefix recovered by the
        // next chunk (e.g. tail `[..., "Çek", "çabuk!"]` past `next_start` while head starts with
        // `["Bu", "para", "mı?", "Çek", "çabuk!"]`): drop the redundant backward-overlapping tail
        // words from `merged` instead of duplicating them and causing a backward timestamp jump.
        if ov.drop_head == 0
            && ov.trim_tail == 0
            && prev_chunk_start_sec.is_some_and(|prev_cs| chunk.chunk_start_sec > prev_cs)
            && let Some(next_first_start) = chunk.words.first().and_then(finite_word_start)
        {
            let trim_tail = find_redundant_overlapping_tail(
                &merged,
                &chunk.words[..head_len],
                next_first_start,
                turkish_i,
            );
            if trim_tail > 0 {
                let new_len = merged.len().saturating_sub(trim_tail);
                merged.truncate(new_len);
            }
        }

        if ov.drop_head < chunk.words.len() {
            merged.extend(chunk.words[ov.drop_head..].iter().cloned());
        }
        prev_chunk_start_sec = Some(chunk.chunk_start_sec);
    }

    finalize_stitched_words(&mut merged);
    merged
}

/// Checks whether matched overlap words fall within `SINGLE_WORD_DEDUP_MAX_DIFF_SEC` of each other
/// when timestamps are present (untimed overlaps remain allowed).
fn is_overlap_temporally_proximate(
    tail: &[WordRecord],
    head: &[WordRecord],
    ov: OverlapMatch,
) -> bool {
    if ov.drop_head == 0 {
        return false;
    }
    if let Some((ti, hi)) = ov.anchor_pair {
        if let (Some(tw), Some(hw)) = (tail.get(ti), head.get(hi))
            && let Some(diff) = single_word_time_diff(tw, hw)
        {
            return diff <= SINGLE_WORD_DEDUP_MAX_DIFF_SEC;
        }
        return true;
    }

    let k = ov.drop_head.saturating_add(ov.trim_tail);
    if k == 0 || k > tail.len() || ov.drop_head > head.len() {
        return false;
    }
    let tail_start = tail.len() - k;
    let mut saw_finite = false;
    for i in 0..ov.drop_head {
        if let Some(diff) = single_word_time_diff(&tail[tail_start + i], &head[i]) {
            saw_finite = true;
            if diff > SINGLE_WORD_DEDUP_MAX_DIFF_SEC {
                return false;
            }
        }
    }
    if !saw_finite
        && ov.trim_tail > 0
        && let (Some(tw), Some(hw)) = (tail.last(), head.get(ov.drop_head))
        && let Some(diff) = single_word_time_diff(tw, hw)
    {
        return diff <= SINGLE_WORD_DEDUP_MAX_DIFF_SEC;
    }
    true
}

/// Detects `1..=4` trailing words of `merged` whose start time already falls at or past
/// `next_first_start` and whose exact normalized token sequence reappears cleanly inside `head`
/// within `SINGLE_WORD_DEDUP_MAX_DIFF_SEC` of their original timestamps.
fn find_redundant_overlapping_tail(
    merged: &[WordRecord],
    head: &[WordRecord],
    next_first_start: f64,
    turkish_i: bool,
) -> usize {
    const MAX_TAIL_TRIM: usize = 4;
    let max_k = merged.len().min(head.len()).min(MAX_TAIL_TRIM);
    if max_k == 0 {
        return 0;
    }

    let head_norm: Vec<String> = head
        .iter()
        .map(|w| norm_token_with_folding(&w.word, turkish_i))
        .collect();
    for k in (1..=max_k).rev() {
        let tail_slice = &merged[merged.len() - k..];
        if !tail_slice
            .iter()
            .all(|w| finite_word_start(w).is_some_and(|s| s >= next_first_start))
        {
            continue;
        }
        let tail_norm: Vec<String> = tail_slice
            .iter()
            .map(|w| norm_token_with_folding(&w.word, turkish_i))
            .collect();
        if tail_norm.iter().any(String::is_empty) {
            continue;
        }
        // Only match after `head[0]` (when `head[0..k]` matched, `find_best_overlap` already ran).
        for pos in 1..=head.len().saturating_sub(k) {
            if head_norm[pos..pos + k] != tail_norm[..] {
                continue;
            }
            let all_near = tail_slice.iter().zip(&head[pos..pos + k]).all(|(tw, hw)| {
                single_word_time_diff(tw, hw)
                    .is_some_and(|diff| diff <= SINGLE_WORD_DEDUP_MAX_DIFF_SEC)
            });
            if all_near {
                return k;
            }
        }
    }
    0
}

#[cfg(test)]
#[must_use]
fn norm_token(s: &str) -> String {
    norm_token_with_folding(s, true)
}

#[must_use]
fn norm_token_with_folding(s: &str, turkish_i: bool) -> String {
    // Normalize to NFC first so decomposed Turkish sequences like `I\u{0307}` compose to `İ`
    // before case-folding and non-alphanumeric filtering; also guard any stray `\u{0307}`
    // following `I` or `i`.
    let nfc_chars: Vec<char> = s.nfc().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0_usize;
    while i < nfc_chars.len() {
        let ch = nfc_chars[i];
        let next = nfc_chars.get(i + 1).copied();
        if ch == 'I' && next == Some('\u{0307}') {
            out.push('i');
            i += 2;
            continue;
        }
        if ch == 'i' && next == Some('\u{0307}') {
            out.push('i');
            i += 2;
            continue;
        }
        if ch == '\u{0307}' {
            i += 1;
            continue;
        }
        if ch.is_alphanumeric() {
            match ch {
                'İ' => out.push('i'),
                'I' if turkish_i => out.push('ı'),
                'I' => out.push('i'),
                other => {
                    for lc in other.to_lowercase() {
                        if lc != '\u{0307}' {
                            out.push(lc);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    out
}

/// Finds the strongest matching overlap between suffix of `tail` and prefix of `head`.
/// Uses a bounded local-alignment score matrix so minor punctuation or single-word jitter
/// in the overlap region still aligns cleanly.
#[must_use]
fn find_best_overlap(tail: &[WordRecord], head: &[WordRecord], turkish_i: bool) -> OverlapMatch {
    let n = tail.len();
    let m = head.len();
    if n == 0 || m == 0 {
        return OverlapMatch::none();
    }

    let tail_norm: Vec<String> = tail
        .iter()
        .map(|w| norm_token_with_folding(&w.word, turkish_i))
        .collect();
    let head_norm: Vec<String> = head
        .iter()
        .map(|w| norm_token_with_folding(&w.word, turkish_i))
        .collect();

    // First check exact suffix/prefix overlap lengths (highest precision).
    let max_k = n.min(m);
    for k in (1..=max_k).rev() {
        let mut matches = 0usize;
        for i in 0..k {
            if !tail_norm[n - k + i].is_empty() && tail_norm[n - k + i] == head_norm[i] {
                matches += 1;
            }
        }
        if k <= 2 && matches == k {
            return OverlapMatch {
                trim_tail: 0,
                drop_head: k,
                anchor_pair: None,
            };
        }
        if k >= 3 && matches * 5 >= k * 4 {
            let tail_last = &tail_norm[n - 1];
            let head_last = &head_norm[k - 1];
            let right_exact = !tail_last.is_empty() && tail_last == head_last;
            if right_exact {
                return OverlapMatch {
                    trim_tail: 0,
                    drop_head: k,
                    anchor_pair: None,
                };
            }
            // Right-anchor guard for chunk-edge clipped words:
            // - If `tail` ended on a clipped prefix of `head[k-1]` (e.g. "kel" vs "kelime"),
            //   trim the clipped tail word and keep the complete word from `head`.
            // - If `head[k-1]` is a clipped prefix of `tail_last`, keep `tail_last`.
            // - Otherwise reject the right-mismatched 80% candidate so distinct words are not dropped.
            if !tail_last.is_empty() && !head_last.is_empty() {
                if head_last.starts_with(tail_last.as_str()) {
                    return OverlapMatch {
                        trim_tail: 1,
                        drop_head: k - 1,
                        anchor_pair: None,
                    };
                }
                if tail_last.starts_with(head_last.as_str()) {
                    return OverlapMatch {
                        trim_tail: 0,
                        drop_head: k,
                        anchor_pair: None,
                    };
                }
            }
        }
    }

    // Smith-Waterman local alignment fallback when a single spurious word sits at the boundary.
    // Track the 1-based starting column in `head` so alignments must anchor at `head[0]` or
    // `head[1]` and can never jump far into `head` to match repeated later phrases.
    let mut dp = vec![vec![0i32; m + 1]; n + 1];
    let mut start_col = vec![vec![0usize; m + 1]; n + 1];
    let mut best_score = 0i32;
    let mut best_i = 0usize;
    let mut best_j = 0usize;

    for i in 1..=n {
        for j in 1..=m {
            let sub = if !tail_norm[i - 1].is_empty() && tail_norm[i - 1] == head_norm[j - 1] {
                3
            } else {
                -2
            };
            let diag = dp[i - 1][j - 1] + sub;
            let up = dp[i - 1][j] - 2;
            let left = dp[i][j - 1] - 2;
            let (cell, origin) = if diag >= up && diag >= left && diag > 0 {
                let orig = if dp[i - 1][j - 1] == 0 {
                    j
                } else {
                    start_col[i - 1][j - 1]
                };
                (diag, orig)
            } else if up >= left && up > 0 {
                (up, start_col[i - 1][j])
            } else if left > 0 {
                (left, start_col[i][j - 1])
            } else {
                (0, 0)
            };
            dp[i][j] = cell;
            start_col[i][j] = origin;
            // Prefer alignments reaching near the end of `tail` and starting at the head boundary.
            if i >= n.saturating_sub(2) && origin > 0 && origin <= 2 && cell > best_score {
                best_score = cell;
                best_i = i;
                best_j = j;
            }
        }
    }

    if best_score >= 6 && best_i > 0 && best_j > 0 {
        OverlapMatch {
            trim_tail: 0,
            drop_head: best_j,
            anchor_pair: Some((best_i - 1, best_j - 1)),
        }
    } else {
        OverlapMatch::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_word(id: u32, w: &str, s: f64, e: f64) -> WordRecord {
        WordRecord::from_raw(id, w.to_string(), Some(s), Some(e), Some(0.9))
    }

    #[test]
    fn stitches_exact_turkish_overlap_without_duplication() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "Bugün", 0.0, 0.4),
                mk_word(2, "İstanbul", 0.5, 1.0),
                mk_word(3, "hakkında", 1.1, 1.6),
                mk_word(4, "konuşacağız.", 1.7, 2.3),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 1.0,
            words: vec![
                mk_word(1, "hakkında", 1.1, 1.6),
                mk_word(2, "konuşacağız", 1.7, 2.3),
                mk_word(3, "ve", 2.4, 2.6),
                mk_word(4, "örnekler", 2.7, 3.3),
            ],
        };

        let merged = stitch_overlapping_chunks(&[c1, c2], 12);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Bugün",
                "İstanbul",
                "hakkında",
                "konuşacağız.",
                "ve",
                "örnekler"
            ]
        );
        assert_eq!(merged[0].id, 1);
        assert_eq!(merged[5].id, 6);
    }

    #[test]
    fn preserves_non_overlapping_chunks_intact() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "Birinci", 0.0, 0.5),
                mk_word(2, "bölüm", 0.6, 1.0),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 1.5,
            words: vec![
                mk_word(1, "İkinci", 1.5, 2.0),
                mk_word(2, "bölüm", 2.1, 2.6),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 8);
        assert_eq!(merged.len(), 4);
    }

    #[test]
    fn norm_token_handles_nfd_and_combining_dot_turkish_sequences() {
        assert_eq!(norm_token("I\u{0307}stanbul"), "istanbul");
        assert_eq!(norm_token("i\u{0307}stanbul"), "istanbul");
        assert_eq!(norm_token("İSTANBUL"), "istanbul");
        assert_eq!(norm_token("ISTANBUL"), "ıstanbul");
        assert_eq!(norm_token("o\u{0308}zel"), "özel");
        assert_eq!(norm_token("c\u{0327}ag\u{0306}rı"), "çağrı");
        assert_eq!(norm_token("s\u{0327}is\u{0327}li"), "şişli");

        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "Bugün", 0.0, 0.4),
                mk_word(2, "I\u{0307}stanbul", 0.5, 1.0),
                mk_word(3, "c\u{0327}ag\u{0306}rı", 1.1, 1.6),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 0.4,
            words: vec![
                mk_word(1, "İstanbul", 0.5, 1.0),
                mk_word(2, "çağrı", 1.1, 1.6),
                mk_word(3, "merkezi", 1.7, 2.2),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 8);
        assert_eq!(merged.len(), 4);
        assert_eq!(merged[3].word, "merkezi");
    }

    #[test]
    fn smith_waterman_rejects_match_starting_far_into_head() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "giriş", 27.0, 27.4),
                mk_word(2, "ve", 28.0, 28.2),
                mk_word(3, "bu", 28.3, 28.5),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![
                mk_word(1, "tamamen", 28.1, 28.5),
                mk_word(2, "yeni", 28.6, 28.9),
                mk_word(3, "gerçek", 29.0, 29.4),
                mk_word(4, "sözler", 29.5, 30.0),
                mk_word(5, "ve", 35.0, 35.2),
                mk_word(6, "bu", 35.3, 35.5),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 12);
        assert_eq!(merged.len(), 9);
        assert_eq!(merged[3].word, "tamamen");
    }

    #[test]
    fn stitch_pair_in_time_window_ignores_words_outside_overlap_guard() {
        let left = vec![mk_word(1, "evet", 26.0, 26.5)];
        let right = vec![
            mk_word(1, "evet", 31.0, 31.5),
            mk_word(2, "başlıyoruz", 31.6, 32.2),
        ];
        let merged = stitch_pair_in_time_window(&left, &right, 28.0, 30.0, 24, LanguageCode::Tr);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["evet", "evet", "başlıyoruz"]);
    }

    #[test]
    fn disjoint_chunks_after_silence_never_deduplicate_identical_words() {
        // Gap > 4.0s (e.g., skipped silent chunk between speaking chunks).
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "şimdi", 10.0, 10.4),
                mk_word(2, "tamam", 10.5, 10.9),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 238.0,
            words: vec![
                mk_word(1, "tamam", 240.0, 240.4),
                mk_word(2, "devam", 240.5, 240.9),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 24);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["şimdi", "tamam", "tamam", "devam"]);

        // Gap slightly over 1.0s must also preserve repeated boundary phrase.
        let c3 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "evet", 10.0, 10.4),
                mk_word(2, "olur", 10.5, 10.9),
            ],
        };
        let c4 = ChunkWords {
            chunk_start_sec: 12.1,
            words: vec![
                mk_word(1, "evet", 12.1, 12.5),
                mk_word(2, "olur", 12.6, 13.0),
                mk_word(3, "gidelim", 13.1, 13.6),
            ],
        };
        let merged_gap = stitch_overlapping_chunks(&[c3, c4], 24);
        let gap_texts: Vec<&str> = merged_gap.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(gap_texts, vec!["evet", "olur", "evet", "olur", "gidelim"]);
    }

    #[test]
    fn single_word_overlap_requires_1_5s_time_proximity() {
        // Inside prev_last_end + 1.0 >= next_first_start, yet word midpoints differ by 1.8s (> 1.5s).
        let far_c1 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![mk_word(1, "evet", 29.8, 30.2)],
        };
        let far_c2 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![
                mk_word(1, "evet", 28.0, 28.4),
                mk_word(2, "başlıyoruz", 28.5, 29.0),
            ],
        };
        let merged_far = stitch_overlapping_chunks(&[far_c1, far_c2], 24);
        let far_texts: Vec<&str> = merged_far.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(far_texts, vec!["evet", "evet", "başlıyoruz"]);

        // Same word within 1.5s still deduplicates cleanly.
        let near_c1 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![mk_word(1, "evet", 29.0, 29.5)],
        };
        let near_c2 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![
                mk_word(1, "evet", 28.1, 28.5),
                mk_word(2, "başlıyoruz", 28.6, 29.1),
            ],
        };
        let merged_near = stitch_overlapping_chunks(&[near_c1, near_c2], 24);
        let near_texts: Vec<&str> = merged_near.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(near_texts, vec!["evet", "başlıyoruz"]);
    }

    #[test]
    fn trims_backward_overlapping_tail_when_next_chunk_recovers_missing_prefix() {
        let c1 = ChunkWords {
            chunk_start_sec: 360.0,
            words: vec![
                mk_word(1, "yapacaksın?", 547.910, 548.170),
                WordRecord::from_raw(2, "Çek".into(), Some(548.360), Some(548.643), Some(0.0)),
                WordRecord::from_raw(
                    3,
                    "çabuk!".into(),
                    Some(548.664),
                    Some(549.534),
                    Some(0.001),
                ),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 540.0,
            words: vec![
                mk_word(1, "Bu", 548.060, 548.220),
                mk_word(2, "para", 548.260, 548.380),
                mk_word(3, "mı?", 548.400, 548.440),
                mk_word(4, "Çek", 548.520, 548.640),
                mk_word(5, "çabuk!", 548.680, 548.921),
                mk_word(6, "Çok", 549.081, 549.241),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 24);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(
            texts,
            vec!["yapacaksın?", "Bu", "para", "mı?", "Çek", "çabuk!", "Çok"]
        );
        // Strictly monotonic start times across the stitched boundary.
        for pair in merged.windows(2) {
            assert!(pair[0].start.is_some() && pair[1].start.is_some());
            if let (Some(prev_s), Some(next_s)) = (pair[0].start, pair[1].start) {
                assert!(
                    next_s >= prev_s,
                    "backward start jump between {:?} and {:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn english_stitching_folds_capital_i_to_dotted_i_without_duplication() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "we", 0.0, 0.2),
                mk_word(2, "are", 0.25, 0.45),
                mk_word(3, "in", 0.5, 0.7),
                mk_word(4, "the", 0.75, 0.95),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 0.45,
            words: vec![
                mk_word(1, "In", 0.5, 0.7),
                mk_word(2, "the", 0.75, 0.95),
                mk_word(3, "studio.", 1.0, 1.5),
            ],
        };
        let merged = stitch_overlapping_chunks_for_language(&[c1, c2], 12, LanguageCode::En);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["we", "are", "in", "the", "studio."]);
    }

    #[test]
    fn right_anchor_guard_keeps_complete_word_over_clipped_boundary_prefix() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "a", 1.0, 1.2),
                mk_word(2, "b", 1.25, 1.45),
                mk_word(3, "c", 1.5, 1.7),
                mk_word(4, "d", 1.75, 1.95),
                mk_word(5, "kel", 2.0, 2.2),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 0.9,
            words: vec![
                mk_word(1, "a", 1.0, 1.2),
                mk_word(2, "b", 1.25, 1.45),
                mk_word(3, "c", 1.5, 1.7),
                mk_word(4, "d", 1.75, 1.95),
                mk_word(5, "kelime", 2.0, 2.45),
                mk_word(6, "devam", 2.5, 2.9),
            ],
        };
        let merged = stitch_overlapping_chunks(&[c1, c2], 12);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["a", "b", "c", "d", "kelime", "devam"]);
    }

    #[test]
    fn multi_word_overlap_enforces_time_proximity_guard() {
        let c1 = ChunkWords {
            chunk_start_sec: 0.0,
            words: vec![
                mk_word(1, "evet", 27.0, 27.3),
                mk_word(2, "olur", 27.4, 29.5),
            ],
        };
        let c2 = ChunkWords {
            chunk_start_sec: 28.0,
            words: vec![
                mk_word(1, "evet", 29.2, 29.6),
                mk_word(2, "olur", 29.7, 30.1),
                mk_word(3, "tamam", 30.2, 30.6),
            ],
        };
        // Midpoints of "evet" differ by 2.25s (> 1.5s), so repeated phrase must not collapse.
        let merged = stitch_overlapping_chunks(&[c1, c2], 12);
        let texts: Vec<&str> = merged.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["evet", "olur", "evet", "olur", "tamam"]);
    }
}
