use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::OutputFormat;
use crate::mode::{ContentMode, TimingOverrides};

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineCommand {
    Transcribe {
        job_id: String,
        input_path: String,
        output_dir: Option<String>,
        mode: ContentMode,
        formats: Vec<OutputFormat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timing_overrides: Option<TimingOverrides>,
    },
    Cancel {
        job_id: String,
    },
    Ping,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JobProgress {
    pub job_id: String,
    pub stage: String,
    pub percent: f32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EngineEvent {
    Pong {
        version: String,
    },
    Started {
        job_id: String,
        mode: ContentMode,
    },
    Progress(JobProgress),
    Warning {
        job_id: String,
        code: String,
        message: String,
    },
    Completed {
        job_id: String,
        output_files: Vec<String>,
        word_count: usize,
        sentence_count: usize,
        duration_ms: u64,
    },
    Failed {
        job_id: String,
        exit_code: i32,
        error: String,
    },
    Cancelled {
        job_id: String,
    },
}
