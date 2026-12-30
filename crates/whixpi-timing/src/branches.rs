use whixpi_core::{ModePreset, SentenceRecord, TimingOverrides, WordRecord};

use crate::chronos::{apply_word_bridge, refine_chronos_2};
use crate::miller::{
    apply_sentence_bridge_with_min_gap, segment_miller_2, segment_miller_2_with_overrides,
};

/// Fully isolated timing branch outputs (mirroring v1.0 `timing_branches.py`).
///
/// None of the three outputs share mutable state or contaminate one another:
/// - `dmm_words`: untouched raw aligned words for DMM JSON/CSV schema 1.0.
/// - `word_srt_words`: independent Chronos 2 + Word Bridge branch for Word SRT.
/// - `sentences`: independent Miller 2 DP + Sentence Bridge branch for Sentence SRT.
#[derive(Debug, Clone, PartialEq)]
pub struct TimingBranchesResult {
    pub dmm_words: Vec<WordRecord>,
    pub word_srt_words: Vec<WordRecord>,
    pub sentences: Vec<SentenceRecord>,
}

/// Builds all three isolated timing branches from raw aligned words without cross-mutation.
#[must_use]
pub fn build_isolated_branches(
    aligned_words: &[WordRecord],
    samples_16k: &[f32],
    preset: &ModePreset,
) -> TimingBranchesResult {
    let dmm_words = aligned_words.to_vec();

    let chronos_words = refine_chronos_2(aligned_words, samples_16k);
    let word_srt_words = apply_word_bridge(&chronos_words, preset.word_bridge_ms);

    let miller_sentences = segment_miller_2(aligned_words, preset);
    let sentences = apply_sentence_bridge_with_min_gap(
        &miller_sentences,
        preset.sentence_bridge_ms,
        preset.min_gap_ms,
    );

    TimingBranchesResult {
        dmm_words,
        word_srt_words,
        sentences,
    }
}

/// Builds all three isolated timing branches while applying explicit [`TimingOverrides`]
/// to the Word Bridge, Miller 2 segmentation, and Sentence Bridge stages.
#[must_use]
pub fn build_isolated_branches_with_overrides(
    aligned_words: &[WordRecord],
    samples_16k: &[f32],
    preset: &ModePreset,
    overrides: &TimingOverrides,
) -> TimingBranchesResult {
    let effective_preset = preset.with_overrides(overrides);
    let dmm_words = aligned_words.to_vec();

    let chronos_words = refine_chronos_2(aligned_words, samples_16k);
    let word_srt_words = apply_word_bridge(&chronos_words, effective_preset.word_bridge_ms);

    let miller_sentences = segment_miller_2_with_overrides(aligned_words, preset, overrides);
    let sentences = apply_sentence_bridge_with_min_gap(
        &miller_sentences,
        effective_preset.sentence_bridge_ms,
        effective_preset.min_gap_ms,
    );

    TimingBranchesResult {
        dmm_words,
        word_srt_words,
        sentences,
    }
}
