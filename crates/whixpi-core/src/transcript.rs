use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{Result, WhixpiError};

pub const DMM_SCHEMA_VERSION: &str = "1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TimingStatus {
    Timed,
    MissingStart,
    MissingEnd,
    MissingBoth,
    InvalidTiming,
}

impl TimingStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timed => "timed",
            Self::MissingStart => "missing_start",
            Self::MissingEnd => "missing_end",
            Self::MissingBoth => "missing_both",
            Self::InvalidTiming => "invalid_timing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceMetadata {
    pub file_name: String,
    pub language: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WarningRecord {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StageRecord {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Processing metadata strictly compatible with DMM schema 1.0.
/// `ffmpeg_executable` MUST NEVER contain a full local path — only `"bundled"`, `"system_path"`, or `"symphonia_native"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProcessingMetadata {
    pub language: String,
    pub model_name: String,
    #[serde(default = "default_content_mode_str")]
    pub content_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vram_profile: Option<String>,
    pub bridge_ms: u64,
    pub word_bridge_ms: u64,
    /// Kept as String for 100% v1.0 DMM compatibility (e.g., "2").
    pub max_lines: String,
    /// Kept as String for 100% v1.0 DMM compatibility (e.g., "0").
    pub max_words: String,
    pub base_limit: usize,
    pub alignment_engine: String,
    pub device: String,
    pub cuda_available: bool,
    pub ffmpeg_source: String,
    pub ffmpeg_executable: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute_type: Option<String>,
}

fn default_content_mode_str() -> String {
    "video".to_string()
}

impl ProcessingMetadata {
    /// Sanitizes `ffmpeg_executable` to prevent leaking local machine paths into DMM JSON.
    #[must_use]
    pub fn safe_ffmpeg_label(source: &str) -> String {
        match source {
            "bundled" => "bundled".to_string(),
            "symphonia_native" => "symphonia_native".to_string(),
            _ => "system_path".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SentenceRecord {
    /// 1-based sequential deterministic integer.
    pub id: u32,
    pub text: String,
    pub start: Option<f64>,
    pub end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WordRecord {
    /// 1-based sequential deterministic integer.
    pub id: u32,
    pub word: String,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub alignment_score: Option<f64>,
    pub timing_status: TimingStatus,
}

impl WordRecord {
    /// Normalizes raw timing fields per `DMM_TIMING_CONTRACT.md`:
    /// - Never fabricates missing timestamps.
    /// - Non-finite numbers (`NaN`/`Inf`) become `None` with `InvalidTiming`.
    /// - Finite `end < start` remains visible with `InvalidTiming`.
    #[must_use]
    pub fn from_raw(
        id: u32,
        word: String,
        raw_start: Option<f64>,
        raw_end: Option<f64>,
        raw_score: Option<f64>,
    ) -> Self {
        let mut had_non_finite = false;
        let start = match raw_start {
            Some(v) if v.is_finite() => Some(round3(v)),
            Some(_) => {
                had_non_finite = true;
                None
            }
            None => None,
        };
        let end = match raw_end {
            Some(v) if v.is_finite() => Some(round3(v)),
            Some(_) => {
                had_non_finite = true;
                None
            }
            None => None,
        };
        let alignment_score = match raw_score {
            Some(v) if v.is_finite() => Some(round3(v.clamp(0.0, 1.0))),
            _ => None,
        };

        let timing_status = if had_non_finite {
            TimingStatus::InvalidTiming
        } else {
            match (start, end) {
                (Some(s), Some(e)) if e < s || s < 0.0 || e < 0.0 => TimingStatus::InvalidTiming,
                (Some(_), Some(_)) => TimingStatus::Timed,
                (None, Some(e)) if e < 0.0 => TimingStatus::InvalidTiming,
                (None, Some(_)) => TimingStatus::MissingStart,
                (Some(s), None) if s < 0.0 => TimingStatus::InvalidTiming,
                (Some(_), None) => TimingStatus::MissingEnd,
                (None, None) => TimingStatus::MissingBoth,
            }
        };

        Self {
            id,
            word,
            start,
            end,
            alignment_score,
            timing_status,
        }
    }
}

/// Summary counts matching the v1 `DMM_TIMING_CONTRACT`:
/// - `timed_words + untimed_words == total_words`
/// - `invalid_timing_words` counts how many of `untimed_words` carry `TimingStatus::InvalidTiming`
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct ValidationSummary {
    pub total_words: usize,
    pub timed_words: usize,
    pub untimed_words: usize,
    pub invalid_timing_words: usize,
    pub warning_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DmmDocument {
    pub schema_version: String,
    pub source: SourceMetadata,
    pub status: String,
    pub warnings: Vec<WarningRecord>,
    pub stages: BTreeMap<String, StageRecord>,
    pub processing: ProcessingMetadata,
    pub sentences: Vec<SentenceRecord>,
    pub words: Vec<WordRecord>,
    pub validation: ValidationSummary,
}

impl DmmDocument {
    /// Re-indexes IDs to 1-based, sanitizes `ffmpeg_executable`, checks finite timestamps,
    /// and recomputes `validation` & `status` to guarantee 100% DMM schema 1.0 conformance.
    pub fn validate_and_finalize(&mut self) -> Result<()> {
        self.schema_version = DMM_SCHEMA_VERSION.to_string();

        if let Some(dur) = self.source.duration_seconds {
            if !dur.is_finite() || dur < 0.0 {
                return Err(WhixpiError::TimingContractViolation(
                    "source.duration_seconds must be a non-negative finite number".to_string(),
                ));
            }
            self.source.duration_seconds = Some(round3(dur));
        }

        // Never leak full machine path into ffmpeg_executable
        if self.processing.ffmpeg_executable.contains('\\')
            || self.processing.ffmpeg_executable.contains('/')
            || self.processing.ffmpeg_executable.contains(':')
        {
            self.processing.ffmpeg_executable =
                ProcessingMetadata::safe_ffmpeg_label(&self.processing.ffmpeg_source);
        }

        for (idx, sentence) in self.sentences.iter_mut().enumerate() {
            sentence.id = u32::try_from(idx + 1).map_err(|_| {
                WhixpiError::TimingContractViolation("sentence count overflowed u32".to_string())
            })?;
            if let Some(s) = sentence.start {
                if !s.is_finite() {
                    sentence.start = None;
                } else {
                    sentence.start = Some(round3(s));
                }
            }
            if let Some(e) = sentence.end {
                if !e.is_finite() {
                    sentence.end = None;
                } else {
                    sentence.end = Some(round3(e));
                }
            }
        }

        let mut timed_words = 0usize;
        let mut untimed_words = 0usize;
        let mut invalid_timing_words = 0usize;

        for (idx, word) in self.words.iter_mut().enumerate() {
            let new_id = u32::try_from(idx + 1).map_err(|_| {
                WhixpiError::TimingContractViolation("word count overflowed u32".to_string())
            })?;
            let preserve_invalid = word.timing_status == TimingStatus::InvalidTiming
                && (word.start.is_none() || word.end.is_none());
            *word = WordRecord::from_raw(
                new_id,
                word.word.clone(),
                word.start,
                word.end,
                word.alignment_score,
            );
            if preserve_invalid {
                word.timing_status = TimingStatus::InvalidTiming;
            }
            match word.timing_status {
                TimingStatus::Timed => timed_words += 1,
                TimingStatus::MissingStart
                | TimingStatus::MissingEnd
                | TimingStatus::MissingBoth => untimed_words += 1,
                TimingStatus::InvalidTiming => {
                    untimed_words += 1;
                    invalid_timing_words += 1;
                }
            }
        }

        self.validation = ValidationSummary {
            total_words: self.words.len(),
            timed_words,
            untimed_words,
            invalid_timing_words,
            warning_count: self.warnings.len(),
        };

        if self.status != "failed" {
            self.status = if self.warnings.is_empty() && invalid_timing_words == 0 {
                "success".to_string()
            } else {
                "success_with_warnings".to_string()
            };
        }

        Ok(())
    }

    pub fn apply_word_edits(&mut self, edits: &[WordEdit]) -> Result<usize> {
        let mut applied = 0usize;
        for edit in edits {
            if edit.word_id == 0 {
                return Err(WhixpiError::InvalidInput(
                    "word_id is 1-based and cannot be 0".to_string(),
                ));
            }
            let idx = (edit.word_id - 1) as usize;
            let Some(record) = self.words.get_mut(idx) else {
                return Err(WhixpiError::InvalidInput(format!(
                    "word_id {} out of range (total {})",
                    edit.word_id,
                    self.words.len()
                )));
            };
            record.word = edit.new_word.clone();
            if edit.new_start.is_some() {
                record.start = edit.new_start;
            }
            if edit.new_end.is_some() {
                record.end = edit.new_end;
            }
            if edit.new_start.is_some() || edit.new_end.is_some() {
                // Allow re-classification when the caller supplies corrected bounds.
                record.timing_status = TimingStatus::MissingBoth;
            }
            applied += 1;
        }
        self.validate_and_finalize()?;
        Ok(applied)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WordEdit {
    pub word_id: u32,
    pub new_word: String,
    #[serde(default)]
    pub new_start: Option<f64>,
    #[serde(default)]
    pub new_end: Option<f64>,
}

#[must_use]
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_record_classifies_timing_statuses_without_fabricating() {
        let timed =
            WordRecord::from_raw(1, "merhaba".into(), Some(0.1234), Some(0.5678), Some(0.95));
        assert_eq!(timed.timing_status, TimingStatus::Timed);
        assert_eq!(timed.start, Some(0.123));
        assert_eq!(timed.end, Some(0.568));

        let missing_s = WordRecord::from_raw(2, "test".into(), None, Some(1.0), None);
        assert_eq!(missing_s.timing_status, TimingStatus::MissingStart);
        assert_eq!(missing_s.start, None);

        let inverted = WordRecord::from_raw(3, "ters".into(), Some(2.0), Some(1.5), None);
        assert_eq!(inverted.timing_status, TimingStatus::InvalidTiming);
        assert_eq!(inverted.start, Some(2.0));
        assert_eq!(inverted.end, Some(1.5));

        let nan_case = WordRecord::from_raw(4, "nan".into(), Some(f64::NAN), Some(1.0), None);
        assert_eq!(nan_case.timing_status, TimingStatus::InvalidTiming);
        assert_eq!(nan_case.start, None);

        let neg_start_only = WordRecord::from_raw(5, "neg-s".into(), Some(-1.0), None, None);
        assert_eq!(neg_start_only.timing_status, TimingStatus::InvalidTiming);
        assert_eq!(neg_start_only.start, Some(-1.0));
        assert_eq!(neg_start_only.end, None);

        let neg_end_only = WordRecord::from_raw(6, "neg-e".into(), None, Some(-0.5), None);
        assert_eq!(neg_end_only.timing_status, TimingStatus::InvalidTiming);
        assert_eq!(neg_end_only.start, None);
        assert_eq!(neg_end_only.end, Some(-0.5));

        let pos_start_only = WordRecord::from_raw(7, "pos-s".into(), Some(0.5), None, None);
        assert_eq!(pos_start_only.timing_status, TimingStatus::MissingEnd);
    }

    #[test]
    fn dmm_document_sanitizes_ffmpeg_path_and_indexes_1_based() {
        let mut doc = DmmDocument {
            schema_version: "0.0".into(),
            source: SourceMetadata {
                file_name: "ornek.mp4".into(),
                language: "tr".into(),
                duration_seconds: Some(12.3456),
            },
            status: "success".into(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".into(),
                model_name: "qitv-asr-tr-parakeet".into(),
                content_mode: "video".into(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".into(),
                max_words: "0".into(),
                base_limit: 75,
                alignment_engine: "OmniASR-300m".into(),
                device: "cpu".into(),
                cuda_available: false,
                ffmpeg_source: "bundled".into(),
                ffmpeg_executable: r"C:\Users\SecretName\AppData\ffmpeg.exe".into(),
                gpu_name: None,
                compute_type: Some("int8".into()),
            },
            sentences: vec![SentenceRecord {
                id: 99,
                text: "Merhaba dünya.".into(),
                start: Some(0.0),
                end: Some(1.2),
                speaker: None,
            }],
            words: vec![
                WordRecord::from_raw(0, "Merhaba".into(), Some(0.0), Some(0.5), Some(0.9)),
                WordRecord::from_raw(0, "dünya.".into(), Some(0.55), Some(1.2), Some(0.88)),
            ],
            validation: ValidationSummary::default(),
        };

        let res = doc.validate_and_finalize();
        assert!(res.is_ok());
        assert_eq!(doc.schema_version, "1.0");
        assert_eq!(doc.processing.ffmpeg_executable, "bundled");
        assert_eq!(doc.sentences[0].id, 1);
        assert_eq!(doc.words[0].id, 1);
        assert_eq!(doc.words[1].id, 2);
        assert_eq!(doc.validation.total_words, 2);
        assert_eq!(doc.validation.timed_words, 2);
    }

    #[test]
    fn validate_and_finalize_preserves_invalid_timing_from_nan() {
        let mut doc = DmmDocument {
            schema_version: "1.0".into(),
            source: SourceMetadata {
                file_name: "nan.wav".into(),
                language: "tr".into(),
                duration_seconds: Some(3.0),
            },
            status: "success".into(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".into(),
                model_name: "test".into(),
                content_mode: "video".into(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".into(),
                max_words: "0".into(),
                base_limit: 75,
                alignment_engine: "none".into(),
                device: "cpu".into(),
                cuda_available: false,
                ffmpeg_source: "symphonia_native".into(),
                ffmpeg_executable: "symphonia_native".into(),
                gpu_name: None,
                compute_type: None,
            },
            sentences: Vec::new(),
            words: vec![
                WordRecord::from_raw(1, "bozuk".into(), Some(f64::NAN), Some(1.0), None),
                WordRecord::from_raw(2, "eksik".into(), None, None, None),
            ],
            validation: ValidationSummary::default(),
        };

        assert!(doc.validate_and_finalize().is_ok());
        assert_eq!(doc.words[0].timing_status, TimingStatus::InvalidTiming);
        assert_eq!(doc.words[1].timing_status, TimingStatus::MissingBoth);
        assert_eq!(doc.validation.total_words, 2);
        assert_eq!(doc.validation.timed_words, 0);
        assert_eq!(doc.validation.invalid_timing_words, 1);
        assert_eq!(doc.validation.untimed_words, 2);
        assert_eq!(
            doc.validation.timed_words + doc.validation.untimed_words,
            doc.validation.total_words
        );
        assert_eq!(doc.status, "success_with_warnings");

        // Second pass must remain idempotent
        assert!(doc.validate_and_finalize().is_ok());
        assert_eq!(doc.words[0].timing_status, TimingStatus::InvalidTiming);
        assert_eq!(doc.validation.invalid_timing_words, 1);
        assert_eq!(doc.validation.untimed_words, 2);
    }
}
