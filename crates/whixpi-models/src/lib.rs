pub mod catalog;
pub mod manager;
pub mod runtime;

pub use catalog::{
    CATALOG_VERSION, LicenseBadge, ModelCatalogEntry, ModelFileSpec, ModelStatus,
    PENDING_COMMIT_SHA, PENDING_SHA256, builtin_catalog, high_accuracy_pack_ids, starter_pack_ids,
};
pub use manager::{DownloadProgress, ModelManager};
pub use runtime::{
    WHISPER_RUNTIME_MODEL_ID, WhisperRuntimeSpec, WhisperRuntimeStatus, WhisperRuntimeVariant,
    detect_whisper_runtime_status, detect_whisper_runtime_status_with_policy,
    install_whisper_runtime_with_progress, remove_whisper_runtime, whisper_runtime_spec,
};
