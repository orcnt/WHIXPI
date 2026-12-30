use std::collections::HashMap;

use whixpi_core::{Result, WhixpiError, WordRecord};

use crate::phonetic_proxy::build_turkish_phonetic_proxies;

/// Upper bound on `num_frames * num_states` backpointer matrix cells (~256 MiB as `u32`).
pub const MAX_VITERBI_CELLS: usize = 64_000_000;

fn check_viterbi_cell_cap(num_frames: usize, num_states: usize) -> Result<usize> {
    let total_cells = num_frames.checked_mul(num_states).ok_or_else(|| {
        WhixpiError::InvalidInput(format!(
            "CTC Viterbi matrix dimensions overflow ({num_frames} frames x {num_states} states)"
        ))
    })?;
    if total_cells > MAX_VITERBI_CELLS {
        return Err(WhixpiError::InvalidInput(format!(
            "CTC Viterbi matrix exceeds safety cap ({total_cells} > {MAX_VITERBI_CELLS} cells; {num_frames} frames x {num_states} states)"
        )));
    }
    Ok(total_cells)
}

#[derive(Debug, Clone, Copy)]
pub struct CtcAlignConfig {
    /// Blank token index in the CTC emission matrix (typically 0).
    pub blank_id: usize,
    /// Duration of one CTC frame in seconds (e.g., 0.020s for 50 Hz OmniASR / Wav2Vec2).
    pub frame_duration_sec: f64,
    /// Absolute offset of frame 0 in seconds.
    pub chunk_start_sec: f64,
}

impl Default for CtcAlignConfig {
    fn default() -> Self {
        Self {
            blank_id: 0,
            frame_duration_sec: 0.020,
            chunk_start_sec: 0.0,
        }
    }
}

/// Column-pruned CTC Viterbi forced aligner (`edges` optimization for huge multilingual vocabularies
/// like OmniASR-300m 10,288-token vocab!).
///
/// Instead of scanning all `V` columns per frame, pre-indexes ONLY the token IDs actually present
/// in the target transcript (~30-80 unique IDs) and runs O(T * S) Viterbi decoding in pure Rust.
/// Never fabricates timestamps for words with empty phonetic proxies or impossible alignment.
pub fn align_ctc_viterbi_pruned(
    log_probs: &[Vec<f32>],
    vocab: &HashMap<char, usize>,
    display_words: &[String],
    config: CtcAlignConfig,
) -> Result<Vec<WordRecord>> {
    align_ctc_viterbi_with_lookup(log_probs.len(), vocab, display_words, config, |t, tid| {
        log_probs
            .get(t)
            .and_then(|row| row.get(tid))
            .copied()
            .unwrap_or(-30.0)
    })
}

/// Compact column-pruned CTC Viterbi forced aligner operating on `[T][K]` log-probabilities where
/// `K` is only the unique target tokens plus blank (e.g. ~35 columns instead of 10,288).
///
/// `token_to_col` maps vocabulary token IDs to column indices within each `pruned_log_probs[t]` row.
/// Never fabricates timestamps for words with empty phonetic proxies or impossible alignment.
pub fn align_ctc_viterbi_compact(
    pruned_log_probs: &[Vec<f32>],
    token_to_col: &HashMap<usize, usize>,
    vocab: &HashMap<char, usize>,
    display_words: &[String],
    config: CtcAlignConfig,
) -> Result<Vec<WordRecord>> {
    align_ctc_viterbi_with_lookup(
        pruned_log_probs.len(),
        vocab,
        display_words,
        config,
        |t, tid| {
            token_to_col
                .get(&tid)
                .and_then(|&col| pruned_log_probs.get(t).and_then(|row| row.get(col)))
                .copied()
                .unwrap_or(-30.0)
        },
    )
}

fn align_ctc_viterbi_with_lookup<F>(
    num_frames: usize,
    vocab: &HashMap<char, usize>,
    display_words: &[String],
    config: CtcAlignConfig,
    lookup_log_prob: F,
) -> Result<Vec<WordRecord>>
where
    F: Fn(usize, usize) -> f32,
{
    if display_words.is_empty() {
        return Ok(Vec::new());
    }
    if num_frames == 0 {
        return Ok(display_words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                WordRecord::from_raw(
                    u32::try_from(i + 1).unwrap_or(u32::MAX),
                    w.clone(),
                    None,
                    None,
                    None,
                )
            })
            .collect());
    }

    let proxies = build_turkish_phonetic_proxies(display_words);

    // Build flat target token sequence + word span map (start_tok_idx..end_tok_idx)
    let mut target_tokens: Vec<usize> = Vec::new();
    let mut word_spans: Vec<Option<(usize, usize)>> = Vec::with_capacity(proxies.len());

    for p in &proxies {
        let span_start = target_tokens.len();
        for ch in p.proxy_text.chars() {
            if let Some(&tid) = vocab.get(&ch) {
                target_tokens.push(tid);
            }
        }
        let span_end = target_tokens.len();
        if span_end > span_start {
            word_spans.push(Some((span_start, span_end)));
        } else {
            word_spans.push(None);
        }
    }

    if target_tokens.is_empty() {
        return Ok(display_words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                WordRecord::from_raw(
                    u32::try_from(i + 1).unwrap_or(u32::MAX),
                    w.clone(),
                    None,
                    None,
                    None,
                )
            })
            .collect());
    }

    // Expanded CTC state sequence: [blank, tok_0, blank, tok_1, ..., blank]
    let num_states = target_tokens
        .len()
        .checked_mul(2)
        .and_then(|v| v.checked_add(1))
        .ok_or_else(|| WhixpiError::InvalidInput("CTC target state count overflow".to_string()))?;
    if num_frames < target_tokens.len() {
        return Err(WhixpiError::TimingContractViolation(format!(
            "CTC frame count ({num_frames}) is smaller than target token count ({})",
            target_tokens.len()
        )));
    }

    let total_cells = check_viterbi_cell_cap(num_frames, num_states)?;

    let state_token = |s: usize| -> usize {
        if s % 2 == 0 {
            config.blank_id
        } else {
            target_tokens[s / 2]
        }
    };

    // Column-pruned emission lookup helper
    let emission = |t: usize, s: usize| -> f32 { lookup_log_prob(t, state_token(s)) };

    let neg_inf = f32::NEG_INFINITY;
    let mut prev = vec![neg_inf; num_states];
    let mut curr = vec![neg_inf; num_states];
    let mut backptr = vec![0u32; total_cells];

    prev[0] = emission(0, 0);
    if num_states > 1 {
        prev[1] = emission(0, 1);
    }

    for (t, backptr_row) in backptr
        .chunks_exact_mut(num_states)
        .enumerate()
        .take(num_frames)
        .skip(1)
    {
        curr.fill(neg_inf);
        for s in 0..num_states {
            let mut best_score = prev[s];
            let mut best_prev = s;

            if s >= 1 && prev[s - 1] > best_score {
                best_score = prev[s - 1];
                best_prev = s - 1;
            }
            if s >= 2
                && s % 2 == 1
                && state_token(s) != state_token(s - 2)
                && prev[s - 2] > best_score
            {
                best_score = prev[s - 2];
                best_prev = s - 2;
            }

            if best_score.is_finite() {
                curr[s] = best_score + emission(t, s);
                backptr_row[s] = u32::try_from(best_prev).unwrap_or(0);
            }
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    // Backtrack from best valid terminal state (last token or trailing blank)
    let end_state = if num_states >= 2 && prev[num_states - 2] > prev[num_states - 1] {
        num_states - 2
    } else {
        num_states - 1
    };

    if !prev[end_state].is_finite() {
        return Ok(display_words
            .iter()
            .enumerate()
            .map(|(i, w)| {
                WordRecord::from_raw(
                    u32::try_from(i + 1).unwrap_or(u32::MAX),
                    w.clone(),
                    None,
                    None,
                    None,
                )
            })
            .collect());
    }

    let mut path = vec![0usize; num_frames];
    let mut cur_s = end_state;
    for t in (0..num_frames).rev() {
        path[t] = cur_s;
        if t > 0 {
            cur_s = backptr[t * num_states + cur_s] as usize;
        }
    }

    // Extract per-token frame spans and scores
    let mut tok_first: Vec<Option<usize>> = vec![None; target_tokens.len()];
    let mut tok_last: Vec<Option<usize>> = vec![None; target_tokens.len()];
    let mut tok_prob_sum: Vec<f64> = vec![0.0; target_tokens.len()];
    let mut tok_frame_cnt: Vec<usize> = vec![0; target_tokens.len()];

    for (t, &s) in path.iter().enumerate() {
        if s % 2 == 1 {
            let tok_idx = s / 2;
            if tok_first[tok_idx].is_none() {
                tok_first[tok_idx] = Some(t);
            }
            tok_last[tok_idx] = Some(t);
            tok_prob_sum[tok_idx] += f64::from(emission(t, s)).exp().clamp(0.0, 1.0);
            tok_frame_cnt[tok_idx] += 1;
        }
    }

    let mut results = Vec::with_capacity(display_words.len());
    for (idx, word) in display_words.iter().enumerate() {
        let id = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let Some((s_tok, e_tok)) = word_spans[idx] else {
            results.push(WordRecord::from_raw(id, word.clone(), None, None, None));
            continue;
        };

        let first_f = (s_tok..e_tok).filter_map(|k| tok_first[k]).min();
        let last_f = (s_tok..e_tok).filter_map(|k| tok_last[k]).max();
        let total_frames: usize = (s_tok..e_tok).map(|k| tok_frame_cnt[k]).sum();
        let total_prob: f64 = (s_tok..e_tok).map(|k| tok_prob_sum[k]).sum();

        let start =
            first_f.map(|f| config.chunk_start_sec + (f as f64) * config.frame_duration_sec);
        let end =
            last_f.map(|f| config.chunk_start_sec + ((f + 1) as f64) * config.frame_duration_sec);
        let score = if total_frames > 0 {
            Some(total_prob / (total_frames as f64))
        } else {
            None
        };

        results.push(WordRecord::from_raw(id, word.clone(), start, end, score));
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::TimingStatus;

    #[test]
    fn aligns_synthetic_ctc_emissions_accurately_and_preserves_display()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Vocab: 0=blank, 1='a', 2='l', 3='i', 4='k', 5='o', 6='d'
        let mut vocab = HashMap::new();
        vocab.insert('a', 1);
        vocab.insert('l', 2);
        vocab.insert('i', 3);
        vocab.insert('k', 4);
        vocab.insert('o', 5);
        vocab.insert('d', 6);

        // 12 frames (0..240 ms): blank, a, l, i, blank, blank, k, l, a, d, blank, blank
        let seq = [0, 1, 2, 3, 0, 0, 4, 2, 1, 6, 0, 0];
        let mut log_probs = vec![vec![-10.0f32; 7]; seq.len()];
        for (t, &target) in seq.iter().enumerate() {
            log_probs[t][target] = -0.05;
        }

        let words = vec!["Ali".to_string(), "Claude".to_string()];
        let aligned =
            align_ctc_viterbi_pruned(&log_probs, &vocab, &words, CtcAlignConfig::default())?;
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].word, "Ali");
        assert_eq!(aligned[0].timing_status, TimingStatus::Timed);
        assert_eq!(aligned[0].start, Some(0.02));
        assert_eq!(aligned[0].end, Some(0.08));

        assert_eq!(aligned[1].word, "Claude");
        assert_eq!(aligned[1].timing_status, TimingStatus::Timed);
        assert_eq!(aligned[1].start, Some(0.12));
        assert_eq!(aligned[1].end, Some(0.20));

        // Verify compact column-pruned alignment matches full matrix identically.
        let selected = [0_usize, 1, 2, 3, 4, 5, 6];
        let mut token_to_col = HashMap::new();
        for (col, &tid) in selected.iter().enumerate() {
            token_to_col.insert(tid, col);
        }
        let compact: Vec<Vec<f32>> = log_probs
            .iter()
            .map(|row| selected.iter().map(|&tid| row[tid]).collect())
            .collect();
        let aligned_compact = align_ctc_viterbi_compact(
            &compact,
            &token_to_col,
            &vocab,
            &words,
            CtcAlignConfig::default(),
        )?;
        assert_eq!(aligned_compact, aligned);
        Ok(())
    }

    #[test]
    fn rejects_viterbi_matrix_exceeding_oom_cap_without_panic() {
        assert_eq!(check_viterbi_cell_cap(64_000_000, 1).ok(), Some(64_000_000));
        assert!(matches!(
            check_viterbi_cell_cap(64_000_001, 1),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            check_viterbi_cell_cap(usize::MAX, 2),
            Err(WhixpiError::InvalidInput(_))
        ));

        // End-to-end guard via public entrypoint using empty inner rows (~2.4 MB test allocation).
        let mut vocab = HashMap::new();
        vocab.insert('a', 1);
        let token_to_col = HashMap::new();
        let compact = vec![Vec::<f32>::new(); 100_000];
        let words = vec!["a".repeat(325)]; // 651 states -> 65,100,000 > 64,000,000 cells
        let err = align_ctc_viterbi_compact(
            &compact,
            &token_to_col,
            &vocab,
            &words,
            CtcAlignConfig::default(),
        );
        assert!(matches!(err, Err(WhixpiError::InvalidInput(_))));
    }
}
