pub mod audio;
pub mod config;
pub mod error;
pub mod ipc;
pub mod language;
pub mod mode;
pub mod traits;
pub mod transcript;

pub use audio::{AudioChunk, MediaProbe, SAMPLE_RATE_HZ, SpeechSegment};
pub use config::{
    AppConfig, GlossaryEntry, HistoryMode, LogLevel, McpPermission, OutputFormat, SecurityConfig,
    UiLanguage, UiTheme,
};
pub use error::{Result, WhixpiError};
pub use ipc::{EngineCommand, EngineEvent, JobProgress};
pub use language::{LanguageCode, LanguageProfile, SubtitlePolicy, TurkishProfile};
pub use mode::{ContentMode, ModePreset, TimingOverrides};
pub use traits::{
    AlignerEngine, AsrChunkOutput, AsrEngine, DiarizerEngine, Exporter, PunctuationEngine,
    SpeakerTurn, VadEngine, VocalSeparator,
};
pub use transcript::{
    DMM_SCHEMA_VERSION, DmmDocument, ProcessingMetadata, SentenceRecord, SourceMetadata,
    StageRecord, TimingStatus, ValidationSummary, WarningRecord, WordEdit, WordRecord,
};
