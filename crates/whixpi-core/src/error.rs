use thiserror::Error;

pub type Result<T> = std::result::Result<T, WhixpiError>;

#[derive(Debug, Error)]
pub enum WhixpiError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("security violation: {0}")]
    SecurityViolation(String),

    #[error("privilege escalation blocked: {0}")]
    PrivilegeEscalationBlocked(String),

    #[error("path is outside configured allowed roots")]
    PathOutsideAllowedRoots,

    #[error("MCP permission denied: {0}")]
    McpPermissionDenied(String),

    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),

    #[error("model not found: {0}")]
    ModelNotFound(String),

    #[error("model integrity check failed for {model_id}: expected {expected}, got {actual}")]
    ModelHashMismatch {
        model_id: String,
        expected: String,
        actual: String,
    },

    #[error("model {model_id} requires explicit license acceptance ({license_id})")]
    ModelLicenseNotAccepted {
        model_id: String,
        license_id: String,
    },

    #[error("audio decode error: {0}")]
    AudioDecode(String),

    #[error("engine is busy with another active job")]
    EngineBusy,

    #[error("operation cancelled")]
    Cancelled,

    #[error(
        "insufficient disk space: required {required_bytes} bytes, available {available_bytes} bytes"
    )]
    InsufficientDiskSpace {
        required_bytes: u64,
        available_bytes: u64,
    },

    #[error("insufficient free VRAM: required {required_mb} MiB, available {available_mb} MiB")]
    InsufficientVram { required_mb: u64, available_mb: u64 },

    #[error("DMM timing contract violation: {0}")]
    TimingContractViolation(String),

    #[error("export error: {0}")]
    Export(String),

    #[error("platform error: {0}")]
    Platform(String),

    #[error("external process failed ({program}): {reason}")]
    ExternalProcess { program: String, reason: String },

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("signature verification failed: {0}")]
    SignatureVerification(String),
}

impl WhixpiError {
    /// Deterministic CLI exit codes per 04 — Insan, CLI ve Yapay Zeka (MCP) Koprusu.md:
    /// 0 = OK, 2 = input/config, 3 = security/permission, 4 = model/resource/busy,
    /// 5 = engine/runtime, 130 = cancelled.
    #[must_use]
    pub const fn exit_code(&self) -> i32 {
        match self {
            Self::InvalidInput(_) | Self::Config(_) | Self::UnsupportedFormat(_) => 2,
            Self::SecurityViolation(_)
            | Self::PrivilegeEscalationBlocked(_)
            | Self::PathOutsideAllowedRoots
            | Self::McpPermissionDenied(_)
            | Self::SignatureVerification(_) => 3,
            Self::ModelNotFound(_)
            | Self::ModelHashMismatch { .. }
            | Self::ModelLicenseNotAccepted { .. }
            | Self::EngineBusy
            | Self::InsufficientDiskSpace { .. }
            | Self::InsufficientVram { .. } => 4,
            Self::Cancelled => 130,
            Self::Io(_)
            | Self::AudioDecode(_)
            | Self::TimingContractViolation(_)
            | Self::Export(_)
            | Self::Platform(_)
            | Self::ExternalProcess { .. }
            | Self::Serialization(_)
            | Self::Network(_) => 5,
        }
    }
}
