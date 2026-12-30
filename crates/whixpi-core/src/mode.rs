use std::fmt;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::WhixpiError;

/// The four user-facing content modes replacing complex technical profile walls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContentMode {
    #[default]
    Video,
    Film,
    Music,
    Podcast,
}

impl ContentMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Film => "film",
            Self::Music => "music",
            Self::Podcast => "podcast",
        }
    }

    #[must_use]
    pub const fn preset(self) -> ModePreset {
        match self {
            Self::Video => ModePreset {
                mode: Self::Video,
                vad_threshold: 0.45,
                min_silence_ms: 350,
                min_speech_ms: 150,
                enable_vocal_separation: false,
                prefer_center_channel_5_1: false,
                subtitle_max_cps: 17.0,
                subtitle_max_cpl: 42,
                subtitle_max_lines: 2,
                min_duration_ms: 833,
                max_duration_ms: 7000,
                min_gap_ms: 84,
                sentence_bridge_ms: 100,
                word_bridge_ms: 50,
                base_char_limit: 75,
                colloquial_preserve: false,
                keep_singing_fragments: false,
            },
            Self::Film => ModePreset {
                mode: Self::Film,
                vad_threshold: 0.40,
                min_silence_ms: 400,
                min_speech_ms: 140,
                enable_vocal_separation: false,
                prefer_center_channel_5_1: true,
                subtitle_max_cps: 17.0,
                subtitle_max_cpl: 42,
                subtitle_max_lines: 2,
                min_duration_ms: 833,
                max_duration_ms: 7000,
                min_gap_ms: 84,
                sentence_bridge_ms: 80,
                word_bridge_ms: 40,
                base_char_limit: 84,
                colloquial_preserve: true,
                keep_singing_fragments: false,
            },
            Self::Music => ModePreset {
                mode: Self::Music,
                vad_threshold: 0.25,
                min_silence_ms: 250,
                min_speech_ms: 100,
                enable_vocal_separation: true,
                prefer_center_channel_5_1: false,
                subtitle_max_cps: 20.0,
                subtitle_max_cpl: 42,
                subtitle_max_lines: 2,
                min_duration_ms: 500,
                max_duration_ms: 8000,
                min_gap_ms: 40,
                sentence_bridge_ms: 50,
                word_bridge_ms: 30,
                base_char_limit: 84,
                colloquial_preserve: true,
                keep_singing_fragments: true,
            },
            Self::Podcast => ModePreset {
                mode: Self::Podcast,
                vad_threshold: 0.50,
                min_silence_ms: 450,
                min_speech_ms: 180,
                enable_vocal_separation: false,
                prefer_center_channel_5_1: false,
                subtitle_max_cps: 17.0,
                subtitle_max_cpl: 42,
                subtitle_max_lines: 2,
                min_duration_ms: 833,
                max_duration_ms: 7000,
                min_gap_ms: 84,
                sentence_bridge_ms: 120,
                word_bridge_ms: 50,
                base_char_limit: 75,
                colloquial_preserve: false,
                keep_singing_fragments: false,
            },
        }
    }
}

impl fmt::Display for ContentMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ContentMode {
    type Err = WhixpiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let lowered = s.trim().to_lowercase().replace('\u{0307}', "");
        match lowered.as_str() {
            "video" | "youtube" => Ok(Self::Video),
            "film" | "dizi" | "movie" | "cinema" => Ok(Self::Film),
            "music" | "muzik" | "müzik" | "song" | "sarki" | "sarkı" | "şarkı" | "şarki" => {
                Ok(Self::Music)
            }
            "podcast" | "ders" | "lecture" | "interview" => Ok(Self::Podcast),
            other => Err(WhixpiError::InvalidInput(format!(
                "unknown content mode: {other} (expected video, film, music, or podcast)"
            ))),
        }
    }
}

const MAX_OVERRIDE_BRIDGE_MS: u64 = 5_000;
const MIN_OVERRIDE_BASE_LIMIT: usize = 10;
const MAX_OVERRIDE_BASE_LIMIT: usize = 2_000;
const MAX_OVERRIDE_LINES: usize = 20;

/// Optional per-run timing and segmentation overrides layered over a [`ModePreset`].
///
/// Leaving fields as `None` preserves the preset's Netflix/mode defaults unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TimingOverrides {
    /// Overrides `sentence_bridge_ms` (`0` disables bridging; clamped to `0..=5_000` ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_ms: Option<u64>,
    /// Overrides `word_bridge_ms` (`0` disables bridging; clamped to `0..=5_000` ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_bridge_ms: Option<u64>,
    /// Overrides `base_char_limit` (and derives `subtitle_max_cpl` only when explicitly set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_limit: Option<usize>,
    /// `Some(0)` = unlimited lines (RAW), `Some(1)` = single-line (Reels), `Some(2)` = Netflix 2-line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lines: Option<usize>,
    /// `Some(0)` = unlimited words per cue, `Some(n)` = at most `n` words per cue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_words: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModePreset {
    pub mode: ContentMode,
    pub vad_threshold: f32,
    pub min_silence_ms: u32,
    pub min_speech_ms: u32,
    pub enable_vocal_separation: bool,
    pub prefer_center_channel_5_1: bool,
    pub subtitle_max_cps: f32,
    pub subtitle_max_cpl: usize,
    pub subtitle_max_lines: usize,
    pub min_duration_ms: u64,
    pub max_duration_ms: u64,
    pub min_gap_ms: u64,
    pub sentence_bridge_ms: u64,
    pub word_bridge_ms: u64,
    pub base_char_limit: usize,
    pub colloquial_preserve: bool,
    pub keep_singing_fragments: bool,
}

impl ModePreset {
    /// Returns a derived preset with safely bounded [`TimingOverrides`] applied.
    ///
    /// - `subtitle_max_cpl` is only modified when `overrides.base_limit` is explicitly `Some(_)`;
    ///   otherwise the preset's default CPL (42 for all 4 built-in modes) remains untouched.
    /// - `max_lines: Some(0)` is preserved as `0` to denote unlimited lines (RAW).
    #[must_use]
    pub fn with_overrides(&self, overrides: &TimingOverrides) -> Self {
        let mut out = *self;
        if let Some(bridge_ms) = overrides.bridge_ms {
            out.sentence_bridge_ms = bridge_ms.min(MAX_OVERRIDE_BRIDGE_MS);
        }
        if let Some(word_bridge_ms) = overrides.word_bridge_ms {
            out.word_bridge_ms = word_bridge_ms.min(MAX_OVERRIDE_BRIDGE_MS);
        }
        if let Some(max_lines) = overrides.max_lines {
            out.subtitle_max_lines = max_lines.min(MAX_OVERRIDE_LINES);
        }
        if let Some(base_limit) = overrides.base_limit {
            let clamped = base_limit.clamp(MIN_OVERRIDE_BASE_LIMIT, MAX_OVERRIDE_BASE_LIMIT);
            out.base_char_limit = clamped;
            out.subtitle_max_cpl = clamped
                .checked_div(out.subtitle_max_lines)
                .map_or(clamped, |per_line| per_line.max(1).min(clamped));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_overrides_preserve_all_four_mode_presets_verbatim() {
        let empty = TimingOverrides::default();
        for mode in [
            ContentMode::Video,
            ContentMode::Film,
            ContentMode::Music,
            ContentMode::Podcast,
        ] {
            let base = mode.preset();
            let derived = base.with_overrides(&empty);
            assert_eq!(derived, base);
            assert_eq!(derived.subtitle_max_cpl, 42);
            assert_eq!(derived.subtitle_max_lines, 2);
        }
    }

    #[test]
    fn overrides_apply_safe_bounds_and_only_touch_cpl_with_base_limit() {
        let base = ContentMode::Video.preset();

        // max_lines alone leaves Netflix 42 CPL intact.
        let reels_default_cpl = base.with_overrides(&TimingOverrides {
            max_lines: Some(1),
            ..TimingOverrides::default()
        });
        assert_eq!(reels_default_cpl.subtitle_max_lines, 1);
        assert_eq!(reels_default_cpl.subtitle_max_cpl, 42);

        // Explicit base_limit divides across active line count and clamps bridges/limits.
        let custom_two_line = base.with_overrides(&TimingOverrides {
            bridge_ms: Some(99_999),
            word_bridge_ms: Some(10_000),
            base_limit: Some(75),
            max_lines: Some(2),
            max_words: Some(6),
        });
        assert_eq!(custom_two_line.sentence_bridge_ms, MAX_OVERRIDE_BRIDGE_MS);
        assert_eq!(custom_two_line.word_bridge_ms, MAX_OVERRIDE_BRIDGE_MS);
        assert_eq!(custom_two_line.base_char_limit, 75);
        assert_eq!(custom_two_line.subtitle_max_cpl, 37);

        // max_lines = 0 (RAW) with explicit base_limit keeps 0 lines and caps CPL at base_limit.
        let raw_custom = base.with_overrides(&TimingOverrides {
            base_limit: Some(120),
            max_lines: Some(0),
            ..TimingOverrides::default()
        });
        assert_eq!(raw_custom.subtitle_max_lines, 0);
        assert_eq!(raw_custom.base_char_limit, 120);
        assert_eq!(raw_custom.subtitle_max_cpl, 120);

        // Tiny base_limit and excessive max_lines are safely clamped.
        let clamped_min = base.with_overrides(&TimingOverrides {
            base_limit: Some(0),
            max_lines: Some(999),
            ..TimingOverrides::default()
        });
        assert_eq!(clamped_min.subtitle_max_lines, MAX_OVERRIDE_LINES);
        assert_eq!(clamped_min.base_char_limit, MIN_OVERRIDE_BASE_LIMIT);
        assert_eq!(clamped_min.subtitle_max_cpl, 1);
    }

    #[test]
    fn timing_overrides_serde_defaults_missing_fields_to_none() {
        let parsed: Result<TimingOverrides, _> = serde_json::from_str("{}");
        assert!(parsed.is_ok());
        assert_eq!(parsed.ok(), Some(TimingOverrides::default()));
    }

    #[test]
    fn content_mode_parses_turkish_and_english_uppercase_variants() {
        for (raw, expected) in [
            ("Müzik", ContentMode::Music),
            ("MÜZİK", ContentMode::Music),
            ("Şarkı", ContentMode::Music),
            ("ŞARKI", ContentMode::Music),
            ("MUSIC", ContentMode::Music),
            ("VIDEO", ContentMode::Video),
            ("FILM", ContentMode::Film),
            ("DİZİ", ContentMode::Film),
            ("PODCAST", ContentMode::Podcast),
            ("INTERVIEW", ContentMode::Podcast),
        ] {
            assert_eq!(raw.parse::<ContentMode>().ok(), Some(expected), "raw={raw}");
        }
    }
}
