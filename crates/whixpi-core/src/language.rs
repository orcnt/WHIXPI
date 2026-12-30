use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LanguageCode {
    #[default]
    Tr,
    En,
    Auto,
}

impl LanguageCode {
    #[must_use]
    pub const fn as_iso(self) -> &'static str {
        match self {
            Self::Tr => "tr",
            Self::En => "en",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SubtitlePolicy {
    pub max_cps: f32,
    pub max_cpl: usize,
    pub max_lines: usize,
    pub min_duration_ms: u64,
    pub max_duration_ms: u64,
    pub min_gap_ms: u64,
    /// Netflix TTSG dialogue dash rule: "-" (no space) for TR/EN/DE; "- " for ES/FR/AR.
    pub dialogue_dash_prefix: &'static str,
}

pub trait LanguageProfile: Send + Sync {
    fn code(&self) -> LanguageCode;
    fn subtitle_policy(&self) -> SubtitlePolicy;
    /// Returns true when a trailing dot on `token` is an ordinal or abbreviation (e.g. Turkish "3.", "1.", "Dr.")
    /// and MUST NOT trigger a sentence split.
    fn is_non_terminal_dot(&self, token: &str) -> bool;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TurkishProfile;

impl LanguageProfile for TurkishProfile {
    fn code(&self) -> LanguageCode {
        LanguageCode::Tr
    }

    fn subtitle_policy(&self) -> SubtitlePolicy {
        SubtitlePolicy {
            max_cps: 17.0,
            max_cpl: 42,
            max_lines: 2,
            min_duration_ms: 833,
            max_duration_ms: 7000,
            min_gap_ms: 84,
            dialogue_dash_prefix: "-",
        }
    }

    fn is_non_terminal_dot(&self, token: &str) -> bool {
        let trimmed = token.trim();
        let Some(stem) = trimmed.strip_suffix('.') else {
            return false;
        };
        if !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
        let lowered = stem.to_lowercase().replace('\u{0307}', "");
        matches!(
            lowered.as_str(),
            "dr" | "prof"
                | "doc"
                | "doç"
                | "av"
                | "vb"
                | "vs"
                | "yy"
                | "bkz"
                | "ör"
                | "sn"
                | "st"
                | "no"
                | "mah"
                | "cad"
                | "sok"
                | "apt"
                | "tc"
                | "t.c"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_profile_recognizes_non_ascii_abbreviations_case_insensitively() {
        let profile = TurkishProfile;
        for abbr in [
            "Doç.", "DOÇ.", "doç.", "Ör.", "ÖR.", "ör.", "Dr.", "Prof.", "3.", "T.C.",
        ] {
            assert!(
                profile.is_non_terminal_dot(abbr),
                "expected '{abbr}' to be recognized as non-terminal dot"
            );
        }
        assert!(!profile.is_non_terminal_dot("merhaba."));
        assert!(!profile.is_non_terminal_dot("Doç"));
    }
}
