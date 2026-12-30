use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{Result, WhixpiError};
use crate::mode::ContentMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum UiLanguage {
    #[default]
    Tr,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum UiTheme {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    DmmPackage,
    SentenceSrt,
    WordSrt,
    PlainTxt,
    TimedTxt,
    Vtt,
    AssKaraoke,
    Lrc,
    Markdown,
    Docx,
    Odt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Off,
    ErrorOnly,
    #[default]
    Normal,
    Verbose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    #[default]
    SessionRamOnly,
    LocalRecent20,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GlossaryEntry {
    pub wrong: String,
    pub correct: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default = "default_true")]
    pub whole_word: bool,
}

const fn default_true() -> bool {
    true
}

const fn default_config_version() -> u32 {
    1
}

/// Non-security application configuration (`config.toml`).
/// May be modified via GUI, CLI, or (when explicitly opted in) MCP `whixpi_config_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppConfig {
    #[serde(default = "default_config_version")]
    pub config_version: u32,
    #[serde(default)]
    pub ui_language: UiLanguage,
    #[serde(default)]
    pub ui_theme: UiTheme,
    #[serde(default)]
    pub default_mode: ContentMode,
    /// Optional preferred ASR model ID (`None` = automatic best installed).
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default = "default_output_formats")]
    pub default_formats: Vec<OutputFormat>,
    #[serde(default)]
    pub output_dir_override: Option<String>,
    #[serde(default)]
    pub models_dir: Option<String>,
    #[serde(default)]
    pub log_level: LogLevel,
    #[serde(default)]
    pub history_mode: HistoryMode,
    /// Strictly OFF by default (zero background network).
    #[serde(default)]
    pub check_updates_on_start: bool,
    /// Optional diarization flag (trait ready in v1.0, full pyannote-rs toggleable).
    #[serde(default)]
    pub enable_diarization: bool,
    #[serde(default)]
    pub glossary: Vec<GlossaryEntry>,
    /// Optional user-approved Hugging Face mirror URL (still enforces commit-SHA + SHA-256).
    #[serde(default)]
    pub hf_endpoint_override: Option<String>,
}

fn default_output_formats() -> Vec<OutputFormat> {
    vec![
        OutputFormat::DmmPackage,
        OutputFormat::SentenceSrt,
        OutputFormat::WordSrt,
        OutputFormat::PlainTxt,
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: 1,
            ui_language: UiLanguage::Tr,
            ui_theme: UiTheme::Dark,
            default_mode: ContentMode::Video,
            default_model: None,
            default_formats: default_output_formats(),
            output_dir_override: None,
            models_dir: None,
            log_level: LogLevel::Normal,
            history_mode: HistoryMode::SessionRamOnly,
            check_updates_on_start: false,
            enable_diarization: false,
            glossary: Vec::new(),
            hf_endpoint_override: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum McpPermission {
    Read,
    Transcribe,
    ConfigGlossary,
    ModelManage,
    BatchQueue,
    UpdateCheck,
    UpdateApply,
}

/// Security-sensitive policy (`security.toml`).
/// HARD PRIVILEGE-ESCALATION LOCK: MCP tools MUST NEVER mutate this struct or file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecurityConfig {
    #[serde(default = "default_config_version")]
    pub security_version: u32,
    /// Switch 0: Master MCP bridge toggle (default OFF).
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Switch 1: Read & query tools (default ON once master switch is enabled).
    #[serde(default = "default_true")]
    pub mcp_allow_read: bool,
    /// Switch 2: Transcribe & reexport within AllowedRoots (default ON once master switch is enabled).
    #[serde(default = "default_true")]
    pub mcp_allow_transcribe: bool,
    /// Switch 3: Config & glossary updates (default OFF).
    #[serde(default)]
    pub mcp_allow_config_glossary: bool,
    /// Switch 4: Model download/verify/remove (default OFF).
    #[serde(default)]
    pub mcp_allow_model_manage: bool,
    /// Switch 5: Sequential batch transcription (1-25 files, partial-failure isolated).
    #[serde(default)]
    pub mcp_allow_batch_queue: bool,
    /// Switch 6a: Update check (default OFF).
    #[serde(default)]
    pub mcp_allow_update_check: bool,
    /// Switch 6b: Update apply — ONLY valid when Ed25519/Minisign verification is enabled (default OFF).
    #[serde(default)]
    pub mcp_allow_update_apply: bool,
    /// Allowed filesystem root directories for MCP file operations (`cap-std >= 4.0.3`).
    #[serde(default)]
    pub allowed_roots: Vec<String>,
    /// Explicitly allow unverified local custom weights (default OFF).
    #[serde(default)]
    pub allow_unverified_local_models: bool,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            security_version: 1,
            mcp_enabled: false,
            mcp_allow_read: true,
            mcp_allow_transcribe: true,
            mcp_allow_config_glossary: false,
            mcp_allow_model_manage: false,
            mcp_allow_batch_queue: false,
            mcp_allow_update_check: false,
            mcp_allow_update_apply: false,
            allowed_roots: Vec::new(),
            allow_unverified_local_models: false,
        }
    }
}

impl SecurityConfig {
    pub fn check_permission(&self, perm: McpPermission) -> Result<()> {
        if !self.mcp_enabled {
            return Err(WhixpiError::McpPermissionDenied(
                "MCP bridge master switch is disabled in security.toml".to_string(),
            ));
        }
        let allowed = match perm {
            McpPermission::Read => self.mcp_allow_read,
            McpPermission::Transcribe => self.mcp_allow_transcribe,
            McpPermission::ConfigGlossary => self.mcp_allow_config_glossary,
            McpPermission::ModelManage => self.mcp_allow_model_manage,
            McpPermission::BatchQueue => self.mcp_allow_batch_queue,
            McpPermission::UpdateCheck => self.mcp_allow_update_check,
            McpPermission::UpdateApply => self.mcp_allow_update_apply,
        };
        if allowed {
            Ok(())
        } else {
            Err(WhixpiError::McpPermissionDenied(format!(
                "MCP permission '{perm:?}' is disabled in security.toml"
            )))
        }
    }
}
