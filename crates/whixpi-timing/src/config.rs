use whixpi_core::{ContentMode, LanguageProfile, ModePreset, TimingOverrides, TurkishProfile};

/// Unified timing & segmentation configuration derived from a [`ModePreset`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingPipelineConfig {
    pub max_cps: f32,
    pub max_cpl: usize,
    /// `0` denotes unlimited lines (RAW); positive values cap wrapped lines per cue.
    pub max_lines: usize,
    pub min_duration_ms: u64,
    pub max_duration_ms: u64,
    pub min_gap_ms: u64,
    pub sentence_bridge_ms: u64,
    pub word_bridge_ms: u64,
    pub base_char_limit: usize,
    pub dialogue_dash_prefix: &'static str,
}

impl TimingPipelineConfig {
    /// Derives a [`TimingPipelineConfig`] by applying [`TimingOverrides`] over `preset`.
    #[must_use]
    pub fn from_preset_with_overrides(preset: &ModePreset, overrides: &TimingOverrides) -> Self {
        Self::from(preset.with_overrides(overrides))
    }
}

impl From<ModePreset> for TimingPipelineConfig {
    fn from(preset: ModePreset) -> Self {
        Self::from(&preset)
    }
}

impl From<&ModePreset> for TimingPipelineConfig {
    fn from(preset: &ModePreset) -> Self {
        let tr_policy = TurkishProfile.subtitle_policy();
        Self {
            max_cps: if preset.subtitle_max_cps > 0.0 && preset.subtitle_max_cps.is_finite() {
                preset.subtitle_max_cps
            } else {
                tr_policy.max_cps
            },
            max_cpl: if preset.subtitle_max_cpl > 0 {
                preset.subtitle_max_cpl
            } else {
                tr_policy.max_cpl
            },
            // Preserve `0` as unlimited lines (RAW); built-in presets all supply `2`.
            max_lines: preset.subtitle_max_lines,
            min_duration_ms: preset.min_duration_ms,
            max_duration_ms: preset.max_duration_ms.max(preset.min_duration_ms),
            min_gap_ms: preset.min_gap_ms,
            sentence_bridge_ms: preset.sentence_bridge_ms,
            word_bridge_ms: preset.word_bridge_ms,
            base_char_limit: preset.base_char_limit,
            dialogue_dash_prefix: tr_policy.dialogue_dash_prefix,
        }
    }
}

impl Default for TimingPipelineConfig {
    fn default() -> Self {
        Self::from(ContentMode::Video.preset())
    }
}
