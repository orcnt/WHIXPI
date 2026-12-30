//! Live pure-Rust ONNX Runtime and GGML subprocess pipeline engines.
//!
//! Wires `SileroVad`, `ParakeetOnnxEngine` (with VAD-guided overlapping windows),
//! `GgmlSubprocessEngine` (`bitig-large-v1.0-q5_0` / `nizarcan-parakeet-tr-en-0.6b`),
//! and optional `OmniAsrOnnxAligner` through a single process-global
//! `ort::environment::Environment` with telemetry explicitly disabled.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use ort::environment::Environment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use whixpi_align::OmniAsrOnnxAligner;
use whixpi_asr::{
    GgmlBackendKind, GgmlSubprocessConfig, GgmlSubprocessEngine, ParakeetOnnxConfig,
    ParakeetOnnxEngine,
};
use whixpi_core::{
    AppConfig, AsrEngine, AudioChunk, ContentMode, LanguageCode, Result, SecurityConfig,
    SpeechSegment, WhixpiError, WordRecord,
};
use whixpi_models::{ModelManager, builtin_catalog};
use whixpi_platform::{AppPaths, load_security_config, query_system_info};
use whixpi_vad::SileroVad;

use crate::pipeline::{
    PIPELINE_GPU_CHUNK_WINDOW_SEC, PendingWaveCEngine, PipelineEngine, resolve_models_dir,
};

const SILERO_DIR_NAME: &str = "silero-vad-v6.2";
const SILERO_FILE_NAME: &str = "silero_vad.onnx";
const PARAKEET_DIR_NAME: &str = "qitv-asr-tr-parakeet";
const PARAKEET_ENCODER_FILE: &str = "encoder.int8.onnx";
const PARAKEET_DECODER_FILE: &str = "decoder.int8.onnx";
const PARAKEET_JOINER_FILE: &str = "joiner.int8.onnx";
const PARAKEET_TOKENS_FILE: &str = "tokens.txt";
const OMNIASR_DIR_NAME: &str = "omniasr-ctc-300m-int8";
const OMNIASR_MODEL_FILE: &str = "model_quantized.onnx";
const OMNIASR_VOCAB_FILE: &str = "vocab.json";
const BITIG_MODEL_ID: &str = "bitig-large-v1.0-q5_0";
const BITIG_FILE_NAME: &str = "ggml-bitig-large-v1.0-q5_0.bin";
const BITIG_MIN_VRAM_MB: u64 = 2048;
const NIZARCAN_MODEL_ID: &str = "nizarcan-parakeet-tr-en-0.6b";
const NIZARCAN_FILE_NAME: &str = "parakeet-unified-tr-en-0.6b-Q8_0.gguf";
const NIZARCAN_MIN_VRAM_MB: u64 = 1536;
const MIN_INTRA_THREADS: usize = 4;
const MAX_INTRA_THREADS: usize = 8;
const GPU_RUNNER_THREADS: usize = 4;
const MAX_VERIFY_CACHE_ENTRIES: usize = 64;

/// Computes optimal CPU intra-op thread count (`4..=8`) from logical CPU threads so ONNX Runtime
/// utilizes modern 6–8+ core CPUs efficiently without SMT oversubscription.
#[must_use]
pub(crate) fn compute_intra_threads(logical_cpus: usize) -> usize {
    (logical_cpus.saturating_mul(2) / 3).clamp(MIN_INTRA_THREADS, MAX_INTRA_THREADS)
}

fn recommended_intra_threads() -> usize {
    let logical =
        std::thread::available_parallelism().map_or(MIN_INTRA_THREADS, std::num::NonZeroUsize::get);
    compute_intra_threads(logical)
}

#[cfg(windows)]
const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(target_os = "macos")]
const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[cfg(windows)]
const WHISPER_CLI_NAME: &str = "whisper-cli.exe";
#[cfg(not(windows))]
const WHISPER_CLI_NAME: &str = "whisper-cli";

#[cfg(windows)]
const TRANSCRIBE_CLI_NAME: &str = "transcribe-cli.exe";
#[cfg(not(windows))]
const TRANSCRIBE_CLI_NAME: &str = "transcribe-cli";

static SHARED_ORT_ENV: Mutex<Option<Environment>> = Mutex::new(None);
static VERIFIED_MODEL_CACHE: LazyLock<Mutex<HashSet<VerifyCacheKey>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileFingerprint {
    path: PathBuf,
    len: u64,
    mtime_nanos: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VerifyCacheKey {
    model_id: String,
    models_dir: PathBuf,
    files: Vec<FileFingerprint>,
}

/// Availability report for local native runtime libraries and GGML runner binaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeAvailability {
    pub ort_dll_found: bool,
    pub ort_dll_path: Option<String>,
    pub whisper_cli_found: bool,
    pub transcribe_cli_found: bool,
    pub cuda_runtime_hint: bool,
}

fn is_cuda_runtime_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "ggml-cuda.dll"
            | "onnxruntime_providers_cuda.dll"
            | "libggml-cuda.so"
            | "libonnxruntime_providers_cuda.so"
    ) || (lower.starts_with("cudart64_") && lower.ends_with(".dll"))
        || (lower.starts_with("cublas64_") && lower.ends_with(".dll"))
        || lower.starts_with("libcudart.so")
        || lower.starts_with("libcublas.so")
}

fn dir_has_cuda_runtime_hint(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        name.to_str().is_some_and(is_cuda_runtime_filename) && entry.path().is_file()
    })
}

fn classify_ort_source_label(
    resolved: &Path,
    exe_dir: Option<&Path>,
    models_dir: &Path,
    env_ort_dylib: Option<&OsStr>,
) -> &'static str {
    if let Some(dir) = exe_dir
        && resolved == dir.join(ORT_DYLIB_NAME)
    {
        return "exe_dir";
    }
    if let Some(raw) = env_ort_dylib
        && !raw.is_empty()
        && resolved == Path::new(raw)
    {
        return "ort_dylib_env";
    }
    if resolved == models_dir.join(ORT_DYLIB_NAME) {
        return "models_dir";
    }
    "system_path"
}

struct RuntimeEnvSnapshot {
    ort_dylib: Option<OsString>,
    whisper_cli: Option<OsString>,
    transcribe_cli: Option<OsString>,
    cuda_path: Option<OsString>,
    path: Option<OsString>,
}

fn detect_runtime_availability_inner(
    models_dir: &Path,
    exe_dir: Option<&Path>,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
    env: RuntimeEnvSnapshot,
) -> RuntimeAvailability {
    // Delegate directly to the real ORT and GGML loaders so `doctor` and execution
    // agree 1:1 under both local (`allow_env_override = true`) and MCP (`false`) policies.
    let ort_source = resolve_ort_dylib_inner(
        None,
        Some(models_dir),
        exe_dir,
        allow_unverified_local_models,
        allow_env_override,
        env.ort_dylib.clone(),
        env.path.clone(),
    )
    .ok()
    .flatten()
    .map(|resolved| {
        classify_ort_source_label(&resolved, exe_dir, models_dir, env.ort_dylib.as_deref())
    });

    let whisper_cli_found = resolve_ggml_runner_exe_with_models_dir(
        GgmlModelKind::BitigLarge,
        exe_dir,
        Some(models_dir),
        allow_env_override,
        env.whisper_cli,
    )
    .is_ok();

    let transcribe_cli_found = resolve_ggml_runner_exe_with_models_dir(
        GgmlModelKind::NizarcanParakeet,
        exe_dir,
        Some(models_dir),
        allow_env_override,
        env.transcribe_cli,
    )
    .is_ok();

    let mut cuda_hint_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe_dir {
        cuda_hint_dirs.push(dir.to_path_buf());
        cuda_hint_dirs.push(dir.join("bin"));
    }
    if allow_env_override {
        cuda_hint_dirs.push(models_dir.join("runtime").join("whisper-cpp"));
        cuda_hint_dirs.push(models_dir.join("runtime"));
        if let Some(cuda_root) = env.cuda_path
            && !cuda_root.is_empty()
        {
            let root = PathBuf::from(cuda_root);
            cuda_hint_dirs.push(root.join("bin"));
            cuda_hint_dirs.push(root);
        }
        if let Some(path_var) = env.path {
            for dir in std::env::split_paths(&path_var) {
                if dir.is_absolute() {
                    cuda_hint_dirs.push(dir);
                }
            }
        }
    }

    let cuda_runtime_hint = cuda_hint_dirs
        .iter()
        .any(|dir| dir.is_dir() && dir_has_cuda_runtime_hint(dir));

    RuntimeAvailability {
        ort_dll_found: ort_source.is_some(),
        ort_dll_path: ort_source.map(str::to_string),
        whisper_cli_found,
        transcribe_cli_found,
        cuda_runtime_hint,
    }
}

/// Inspects local runtime binaries (`onnxruntime.dll`, `whisper-cli.exe`, `transcribe-cli.exe`)
/// and CUDA runtime DLL hints, mirroring the exact active security policy 1:1.
#[must_use]
pub fn detect_runtime_availability_with_policy(
    paths: &AppPaths,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
) -> RuntimeAvailability {
    let exe_dir = current_exe_dir();
    let env = if allow_env_override {
        RuntimeEnvSnapshot {
            ort_dylib: std::env::var_os("ORT_DYLIB_PATH"),
            whisper_cli: std::env::var_os("WHIXPI_WHISPER_CLI"),
            transcribe_cli: std::env::var_os("WHIXPI_TRANSCRIBE_CLI"),
            cuda_path: std::env::var_os("CUDA_PATH"),
            path: std::env::var_os("PATH"),
        }
    } else {
        RuntimeEnvSnapshot {
            ort_dylib: None,
            whisper_cli: None,
            transcribe_cli: None,
            cuda_path: None,
            path: None,
        }
    };
    detect_runtime_availability_inner(
        &paths.models_dir,
        exe_dir.as_deref(),
        allow_unverified_local_models,
        allow_env_override,
        env,
    )
}

/// Inspects local runtime binaries (`onnxruntime.dll`, `whisper-cli.exe`, `transcribe-cli.exe`)
/// and CUDA runtime DLL hints (defaults to `allow_unverified_local_models = false`).
#[allow(dead_code)]
#[must_use]
pub fn detect_runtime_availability(
    paths: &AppPaths,
    allow_env_override: bool,
) -> RuntimeAvailability {
    detect_runtime_availability_with_policy(paths, false, allow_env_override)
}

/// Supported GGML subprocess-backed catalog models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GgmlModelKind {
    BitigLarge,
    NizarcanParakeet,
}

impl GgmlModelKind {
    #[must_use]
    pub const fn model_id(self) -> &'static str {
        match self {
            Self::BitigLarge => BITIG_MODEL_ID,
            Self::NizarcanParakeet => NIZARCAN_MODEL_ID,
        }
    }

    #[must_use]
    const fn file_name(self) -> &'static str {
        match self {
            Self::BitigLarge => BITIG_FILE_NAME,
            Self::NizarcanParakeet => NIZARCAN_FILE_NAME,
        }
    }

    #[must_use]
    const fn backend_kind(self) -> GgmlBackendKind {
        match self {
            Self::BitigLarge => GgmlBackendKind::WhisperCpp,
            Self::NizarcanParakeet => GgmlBackendKind::TranscribeCpp,
        }
    }

    #[must_use]
    const fn compute_type(self) -> &'static str {
        match self {
            Self::BitigLarge => "q5_0",
            Self::NizarcanParakeet => "q8_0",
        }
    }

    #[must_use]
    const fn min_free_vram_mb(self) -> u64 {
        match self {
            Self::BitigLarge => BITIG_MIN_VRAM_MB,
            Self::NizarcanParakeet => NIZARCAN_MIN_VRAM_MB,
        }
    }

    #[must_use]
    const fn runner_env_var(self) -> &'static str {
        match self {
            Self::BitigLarge => "WHIXPI_WHISPER_CLI",
            Self::NizarcanParakeet => "WHIXPI_TRANSCRIBE_CLI",
        }
    }

    #[must_use]
    const fn runner_exe_name(self) -> &'static str {
        match self {
            Self::BitigLarge => WHISPER_CLI_NAME,
            Self::NizarcanParakeet => TRANSCRIBE_CLI_NAME,
        }
    }
}

/// Returns a non-empty `WHIXPI_MODELS_DIR` environment variable if it points to an existing dir.
#[must_use]
pub fn env_models_dir() -> Option<PathBuf> {
    let raw = std::env::var_os("WHIXPI_MODELS_DIR")?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

/// Resolves the active models directory, preferring a valid `WHIXPI_MODELS_DIR` env override.
#[must_use]
pub fn resolve_effective_models_dir(paths: &AppPaths, cfg: &AppConfig) -> PathBuf {
    env_models_dir().unwrap_or_else(|| resolve_models_dir(paths, cfg))
}

fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn resolve_ort_dylib_inner(
    explicit: Option<&Path>,
    models_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
    env_ort_dylib: Option<OsString>,
    env_path: Option<OsString>,
) -> Result<Option<PathBuf>> {
    // 1. Explicit trusted caller parameter.
    if let Some(path) = explicit {
        if !path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "configured ONNX Runtime shared library was not found".to_string(),
            ));
        }
        return Ok(Some(path.to_path_buf()));
    }

    // 2. Sibling library beside the trusted executable binary.
    if let Some(dir) = exe_dir {
        let exe_sibling = dir.join(ORT_DYLIB_NAME);
        if exe_sibling.is_file() {
            return Ok(Some(exe_sibling));
        }
    }

    // MCP mode (`allow_env_override == false`) strictly forbids ORT_DYLIB_PATH, writable
    // `<models_dir>/onnxruntime.dll`, and PATH discovery.
    if !allow_env_override {
        return Ok(None);
    }

    // 3. Local CLI/IPC only: explicit ORT_DYLIB_PATH env var.
    if let Some(env_val) = env_ort_dylib
        && !env_val.is_empty()
    {
        let env_path_buf = PathBuf::from(env_val);
        if !env_path_buf.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "ORT_DYLIB_PATH points to missing library".to_string(),
            ));
        }
        return Ok(Some(env_path_buf));
    }

    // 4. Local CLI/IPC only: writable models_dir DLL allowed ONLY when unverified local models
    //    are explicitly enabled in security.toml.
    if allow_unverified_local_models && let Some(dir) = models_dir {
        let sibling = dir.join(ORT_DYLIB_NAME);
        if sibling.is_file() {
            return Ok(Some(sibling));
        }
    }

    // 5. Local CLI/IPC only: absolute PATH directory lookup (never invokes `ort::init()`).
    if let Some(path_var) = env_path {
        for dir in std::env::split_paths(&path_var) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(ORT_DYLIB_NAME);
            if candidate.is_file() {
                return Ok(Some(candidate));
            }
        }
    }

    Ok(None)
}

/// Resolves the ONNX Runtime shared library path under the active security policy:
/// - When `allow_env_override == false` (MCP mode): explicit param -> exe sibling only.
///   `ORT_DYLIB_PATH`, writable `<models_dir>/onnxruntime.dll`, and `PATH` are NEVER loaded.
/// - When `allow_env_override == true` (local CLI/IPC): explicit param -> exe sibling ->
///   `ORT_DYLIB_PATH` -> `<models_dir>/onnxruntime.dll` (ONLY if `allow_unverified_local_models`)
///   -> absolute entries on `PATH`.
pub fn resolve_ort_dylib_with_policy(
    explicit: Option<&Path>,
    models_dir: Option<&Path>,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
) -> Result<Option<PathBuf>> {
    let (env_val, env_path) = if allow_env_override {
        (std::env::var_os("ORT_DYLIB_PATH"), std::env::var_os("PATH"))
    } else {
        (None, None)
    };
    let exe_dir = current_exe_dir();
    resolve_ort_dylib_inner(
        explicit,
        models_dir,
        exe_dir.as_deref(),
        allow_unverified_local_models,
        allow_env_override,
        env_val,
        env_path,
    )
}

/// Returns the single process-global ONNX Runtime `Environment` with explicit DLL policy.
/// Never calls `ort::init()` (which reads `ORT_DYLIB_PATH` directly and panics when missing).
pub fn shared_ort_env_with_policy(
    explicit_dylib: Option<&Path>,
    models_dir: Option<&Path>,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
) -> Result<Environment> {
    let mut guard = SHARED_ORT_ENV.lock().map_err(|_| {
        WhixpiError::Platform("shared ONNX Runtime environment mutex poisoned".to_string())
    })?;

    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone());
    }

    let resolved_dylib = resolve_ort_dylib_with_policy(
        explicit_dylib,
        models_dir,
        allow_unverified_local_models,
        allow_env_override,
    )?;
    let Some(path) = resolved_dylib else {
        return Err(WhixpiError::ModelNotFound(if allow_env_override {
            "ONNX Runtime shared library not found (checked executable directory, ORT_DYLIB_PATH, and PATH)"
                .to_string()
        } else {
            "ONNX Runtime library not found alongside executable (env override disabled in MCP mode)"
                .to_string()
        }));
    };
    let builder = ort::init_from(&path).map_err(|_| {
        WhixpiError::ModelNotFound("failed to dynamically load ONNX Runtime library".to_string())
    })?;

    let env = builder
        .with_name("whixpi")
        .with_telemetry(false)
        .build()
        .map_err(|_| {
            WhixpiError::ModelNotFound(
                "failed to initialize shared ONNX Runtime environment".to_string(),
            )
        })?;

    *guard = Some(env.clone());
    Ok(env)
}

/// Returns the single process-global ONNX Runtime `Environment` (safe default:
/// `allow_unverified_local_models = false`, `allow_env_override = true`).
#[allow(dead_code)]
pub fn shared_ort_env(
    explicit_dylib: Option<&Path>,
    models_dir: Option<&Path>,
) -> Result<Environment> {
    shared_ort_env_with_policy(explicit_dylib, models_dir, false, true)
}

fn safe_catalog_join(model_dir: &Path, relative_path: &str) -> Option<PathBuf> {
    let rel = Path::new(relative_path);
    let mut out = model_dir.to_path_buf();
    let mut saw_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                saw_normal = true;
                out.push(part);
            }
            _ => return None,
        }
    }
    saw_normal.then_some(out)
}

fn is_symlink_or_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn ensure_not_symlink_or_reparse(path: &Path, label: &str) -> Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) {
                return Err(WhixpiError::SecurityViolation(format!(
                    "{label} must not be a symlink or NTFS reparse point"
                )));
            }
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(WhixpiError::Io(e)),
    }
}

fn build_verify_cache_key(
    models_dir: &Path,
    model_id: &str,
) -> Result<Option<(VerifyCacheKey, bool)>> {
    let catalog = builtin_catalog();
    let Some(entry) = catalog.iter().find(|e| e.id == model_id) else {
        return Ok(None);
    };
    if !entry.is_pinned() {
        return Ok(None);
    }
    let model_dir = models_dir.join(&entry.id);
    let Some(model_dir_meta) = ensure_not_symlink_or_reparse(&model_dir, "model directory")? else {
        return Ok(None);
    };
    if !model_dir_meta.is_dir() {
        return Ok(None);
    }

    let mut fingerprints = Vec::with_capacity(entry.files.len());
    let mut all_have_mtime = true;

    for spec in &entry.files {
        let Some(file_path) = safe_catalog_join(&model_dir, &spec.relative_path) else {
            return Ok(None);
        };
        let mut cursor = model_dir.clone();
        let mut final_meta = None;
        for comp in Path::new(&spec.relative_path).components() {
            if let Component::Normal(part) = comp {
                cursor.push(part);
                let Some(meta) = ensure_not_symlink_or_reparse(&cursor, "model file path")? else {
                    return Ok(None);
                };
                final_meta = Some(meta);
            }
        }
        let Some(meta) = final_meta else {
            return Ok(None);
        };
        if !meta.is_file() || meta.len() != spec.bytes {
            return Ok(None);
        }
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or_else(|| {
                all_have_mtime = false;
                0
            });
        fingerprints.push(FileFingerprint {
            path: file_path,
            len: meta.len(),
            mtime_nanos,
        });
    }

    Ok(Some((
        VerifyCacheKey {
            model_id: model_id.to_string(),
            models_dir: models_dir.to_path_buf(),
            files: fingerprints,
        },
        all_have_mtime,
    )))
}

/// Verifies a catalog model's SHA-256 digests with a process-local `(path, size, mtime)` cache
/// to avoid re-hashing ~650 MB weights repeatedly in the same process.
fn verify_model_cached(models_dir: &Path, model_id: &str) -> Result<bool> {
    let Some((cache_key, cacheable)) = build_verify_cache_key(models_dir, model_id)? else {
        return Ok(false);
    };

    if cacheable
        && let Ok(guard) = VERIFIED_MODEL_CACHE.lock()
        && guard.contains(&cache_key)
    {
        return Ok(true);
    }

    let manager = ModelManager::new(models_dir.to_path_buf(), None);
    let verified = manager.verify_model(model_id)?;
    if verified
        && cacheable
        && let Ok(mut guard) = VERIFIED_MODEL_CACHE.lock()
    {
        if guard.len() >= MAX_VERIFY_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(cache_key);
    }
    Ok(verified)
}

fn ensure_model_dir_and_files_safe(
    models_dir: &Path,
    model_id: &str,
    files: &[&str],
) -> Result<()> {
    let model_dir = models_dir.join(model_id);
    let _ = ensure_not_symlink_or_reparse(&model_dir, "model directory")?;
    for file in files {
        let _ = ensure_not_symlink_or_reparse(&model_dir.join(file), "model file")?;
    }
    Ok(())
}

fn ensure_model_verified(models_dir: &Path, model_id: &str, allow_unverified: bool) -> Result<()> {
    let _ = ensure_not_symlink_or_reparse(&models_dir.join(model_id), "model directory")?;
    if allow_unverified {
        return Ok(());
    }
    if verify_model_cached(models_dir, model_id)? {
        Ok(())
    } else {
        Err(WhixpiError::ModelHashMismatch {
            model_id: model_id.to_string(),
            expected: "pinned_catalog_sha256".to_string(),
            actual: "unverified_or_modified".to_string(),
        })
    }
}

fn ensure_session_model_verified(
    verified_models: &mut HashSet<String>,
    models_dir: &Path,
    model_id: &str,
    allow_unverified: bool,
) -> Result<()> {
    if allow_unverified {
        return Ok(());
    }
    if verified_models.contains(model_id) {
        return Ok(());
    }
    ensure_model_verified(models_dir, model_id, false)?;
    verified_models.insert(model_id.to_string());
    Ok(())
}

fn get_or_load_aligner<'a>(
    cached_aligner: &'a mut Option<OmniAsrOnnxAligner>,
    aligner_dir: &Path,
    models_dir: &Path,
    ort_dylib: Option<&Path>,
    intra_threads: usize,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
) -> Result<&'a mut OmniAsrOnnxAligner> {
    if cached_aligner.is_none() {
        let env = shared_ort_env_with_policy(
            ort_dylib,
            Some(models_dir),
            allow_unverified_local_models,
            allow_env_override,
        )?;
        let aligner = OmniAsrOnnxAligner::load_with_env(aligner_dir, &env, intra_threads)?;
        *cached_aligner = Some(aligner);
    }
    cached_aligner
        .as_mut()
        .ok_or_else(|| WhixpiError::Platform("failed to access cached OmniASR aligner".to_string()))
}

fn resolve_verified_aligner_dir(
    models_dir: &Path,
    allow_unverified_local_models: bool,
) -> Result<Option<PathBuf>> {
    ensure_model_dir_and_files_safe(
        models_dir,
        OMNIASR_DIR_NAME,
        &[OMNIASR_MODEL_FILE, OMNIASR_VOCAB_FILE],
    )?;
    let candidate_aligner = models_dir.join(OMNIASR_DIR_NAME);
    let has_aligner = candidate_aligner.join(OMNIASR_MODEL_FILE).is_file()
        && candidate_aligner.join(OMNIASR_VOCAB_FILE).is_file();
    if !has_aligner {
        return Ok(None);
    }
    ensure_model_verified(models_dir, OMNIASR_DIR_NAME, allow_unverified_local_models)?;
    Ok(Some(candidate_aligner))
}

/// Loads `SileroVad` from `<models_dir>/silero-vad-v6.2/silero_vad.onnx` enforcing SHA-256
/// verification (unless `allow_unverified_local_models == true`) and ORT DLL policy.
/// Returns `None` if unavailable or unverified so callers fall back cleanly to `EnergyVad`.
pub fn try_load_silero_vad_checked(
    models_dir: &Path,
    ort_dylib: Option<&Path>,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
) -> Option<SileroVad> {
    if let Err(err) =
        ensure_model_dir_and_files_safe(models_dir, SILERO_DIR_NAME, &[SILERO_FILE_NAME])
    {
        tracing::warn!(
            event_code = "VAD_MODEL_REJECTED",
            reason = %whixpi_log::sanitize_line(&err.to_string()),
            "skipping unsafe Silero VAD path and falling back to EnergyVad"
        );
        return None;
    }
    let model_path = models_dir.join(SILERO_DIR_NAME).join(SILERO_FILE_NAME);
    if !model_path.is_file() {
        return None;
    }
    if let Err(err) =
        ensure_model_verified(models_dir, SILERO_DIR_NAME, allow_unverified_local_models)
    {
        tracing::warn!(
            event_code = "VAD_MODEL_REJECTED",
            reason = %whixpi_log::sanitize_line(&err.to_string()),
            "skipping unverified Silero VAD model and falling back to EnergyVad"
        );
        return None;
    }
    let env = shared_ort_env_with_policy(
        ort_dylib,
        Some(models_dir),
        allow_unverified_local_models,
        allow_env_override,
    )
    .ok()?;
    SileroVad::load_with_env(&model_path, &env).ok()
}

/// Loads `SileroVad` using safe defaults (`allow_unverified_local_models = false`,
/// `allow_env_override = true`).
#[allow(dead_code)]
pub fn try_load_silero_vad(models_dir: &Path, ort_dylib: Option<&Path>) -> Option<SileroVad> {
    try_load_silero_vad_checked(models_dir, ort_dylib, false, true)
}

/// Live pure-Rust ONNX pipeline engine running `ParakeetOnnxEngine` (with VAD-guided overlap
/// windows) followed by optional cached `OmniAsrOnnxAligner`, keeping verified model IDs and the
/// aligner ONNX session warm across chunks in the same job/session.
pub struct LiveOnnxPipelineEngine {
    models_dir: PathBuf,
    parakeet_dir: PathBuf,
    aligner_dir: Option<PathBuf>,
    ort_dylib: Option<PathBuf>,
    intra_threads: usize,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
    cached_aligner: Option<OmniAsrOnnxAligner>,
    verified_models: HashSet<String>,
}

impl LiveOnnxPipelineEngine {
    /// Structural probe retained for unit tests checking directory layout without SHA-256 fixtures.
    #[cfg(test)]
    #[must_use]
    pub fn try_new(models_dir: &Path, ort_dylib: Option<PathBuf>) -> Option<Self> {
        Self::try_new_checked(models_dir, ort_dylib, true, true)
            .ok()
            .flatten()
    }

    /// Creates a policy-checked live ONNX engine when Parakeet artifacts exist under `models_dir`.
    /// When `allow_unverified_local_models == false`, strictly verifies SHA-256 digests for
    /// `qitv-asr-tr-parakeet` (and `omniasr-ctc-300m-int8` if present) before returning `Ok(Some(_))`.
    pub fn try_new_checked(
        models_dir: &Path,
        ort_dylib: Option<PathBuf>,
        allow_unverified_local_models: bool,
        allow_env_override: bool,
    ) -> Result<Option<Self>> {
        ensure_model_dir_and_files_safe(
            models_dir,
            PARAKEET_DIR_NAME,
            &[
                PARAKEET_ENCODER_FILE,
                PARAKEET_DECODER_FILE,
                PARAKEET_JOINER_FILE,
                PARAKEET_TOKENS_FILE,
            ],
        )?;
        let parakeet_dir = models_dir.join(PARAKEET_DIR_NAME);
        let has_parakeet = [
            PARAKEET_ENCODER_FILE,
            PARAKEET_DECODER_FILE,
            PARAKEET_JOINER_FILE,
            PARAKEET_TOKENS_FILE,
        ]
        .iter()
        .all(|file| parakeet_dir.join(file).is_file());
        if !has_parakeet {
            return Ok(None);
        }

        let mut verified_models = HashSet::new();
        ensure_session_model_verified(
            &mut verified_models,
            models_dir,
            PARAKEET_DIR_NAME,
            allow_unverified_local_models,
        )?;
        let aligner_dir = resolve_verified_aligner_dir(models_dir, allow_unverified_local_models)?;
        if aligner_dir.is_some() && !allow_unverified_local_models {
            verified_models.insert(OMNIASR_DIR_NAME.to_string());
        }

        Ok(Some(Self {
            models_dir: models_dir.to_path_buf(),
            parakeet_dir,
            aligner_dir,
            ort_dylib,
            intra_threads: recommended_intra_threads(),
            allow_unverified_local_models,
            allow_env_override,
            cached_aligner: None,
            verified_models,
        }))
    }
}

impl PipelineEngine for LiveOnnxPipelineEngine {
    fn model_name(&self) -> &'static str {
        PARAKEET_DIR_NAME
    }

    fn alignment_engine_name(&self) -> &'static str {
        if self.aligner_dir.is_some() {
            OMNIASR_DIR_NAME
        } else {
            "parakeet-tdt-native"
        }
    }

    fn device_label(&self) -> &'static str {
        "cpu"
    }

    fn cuda_available(&self) -> bool {
        false
    }

    fn compute_type(&self) -> Option<&'static str> {
        Some("int8")
    }

    fn models_dir(&self) -> Option<&Path> {
        Some(&self.models_dir)
    }

    fn ort_dylib(&self) -> Option<&Path> {
        self.ort_dylib.as_deref()
    }

    fn allow_unverified_local_models(&self) -> bool {
        self.allow_unverified_local_models
    }

    fn allow_env_override(&self) -> bool {
        self.allow_env_override
    }

    fn run_asr_and_align(
        &mut self,
        chunk: &AudioChunk,
        speech_segments: &[SpeechSegment],
        language: LanguageCode,
        mode: ContentMode,
    ) -> Result<(Vec<WordRecord>, Option<f32>)> {
        ensure_session_model_verified(
            &mut self.verified_models,
            &self.models_dir,
            PARAKEET_DIR_NAME,
            self.allow_unverified_local_models,
        )?;
        let env = shared_ort_env_with_policy(
            self.ort_dylib.as_deref(),
            Some(&self.models_dir),
            self.allow_unverified_local_models,
            self.allow_env_override,
        )?;

        // Stage A: Parakeet TDT ASR with VAD-guided overlapping windows — drop immediately after.
        let mut parakeet_cfg = ParakeetOnnxConfig::for_dir(self.parakeet_dir.clone());
        parakeet_cfg.onnxruntime_dylib = self.ort_dylib.clone();
        parakeet_cfg.intra_threads = self.intra_threads;

        let mut parakeet = ParakeetOnnxEngine::load_with_env(parakeet_cfg, &env)?;
        let asr_out = parakeet.transcribe_chunk_with_segments(
            chunk,
            language,
            mode,
            Some(speech_segments),
        )?;
        drop(parakeet);

        // Stage B: Optional cached OmniASR CTC forced aligner (loaded once per job/session).
        let words = if !asr_out.words.is_empty()
            && let Some(ref aligner_dir) = self.aligner_dir
        {
            ensure_session_model_verified(
                &mut self.verified_models,
                &self.models_dir,
                OMNIASR_DIR_NAME,
                self.allow_unverified_local_models,
            )?;
            let aligner = get_or_load_aligner(
                &mut self.cached_aligner,
                aligner_dir,
                &self.models_dir,
                self.ort_dylib.as_deref(),
                self.intra_threads,
                self.allow_unverified_local_models,
                self.allow_env_override,
            )?;
            aligner.align_words(&chunk.samples, chunk.start_seconds(), &asr_out.words)?
        } else {
            asr_out.words
        };

        Ok((words, asr_out.no_speech_prob))
    }
}

fn resolve_ggml_runner_exe_with_models_dir(
    kind: GgmlModelKind,
    exe_dir: Option<&Path>,
    models_dir: Option<&Path>,
    allow_env_override: bool,
    env_override: Option<OsString>,
) -> Result<PathBuf> {
    if allow_env_override
        && let Some(raw) = env_override
        && !raw.is_empty()
    {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(WhixpiError::ModelNotFound(format!(
            "{} points to a missing runner binary for '{}'",
            kind.runner_env_var(),
            kind.model_id()
        )));
    }

    let exe_name = kind.runner_exe_name();
    if let Some(dir) = exe_dir {
        for candidate in [dir.join(exe_name), dir.join("bin").join(exe_name)] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    // Local CLI/GUI mode (`allow_env_override == true`) also discovers the managed
    // runtime under `<models_dir>/runtime/whisper-cpp/` for read-only install dirs.
    // MCP mode (`allow_env_override == false`) strictly restricts runners to `<exe_dir>` & `<exe_dir>/bin`.
    if allow_env_override && let Some(m_dir) = models_dir {
        for candidate in [
            m_dir.join("runtime").join("whisper-cpp").join(exe_name),
            m_dir.join("runtime").join(exe_name),
        ] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(WhixpiError::ModelNotFound(format!(
        "runner binary '{exe_name}' not found for model '{}' (expected next to executable or in bin/)",
        kind.model_id()
    )))
}

#[cfg(test)]
fn resolve_ggml_runner_exe_inner(
    kind: GgmlModelKind,
    exe_dir: Option<&Path>,
    allow_env_override: bool,
    env_override: Option<OsString>,
) -> Result<PathBuf> {
    resolve_ggml_runner_exe_with_models_dir(kind, exe_dir, None, allow_env_override, env_override)
}

/// Resolves the GGML runner executable (`whisper-cli.exe` / `transcribe-cli.exe`) respecting
/// `allow_env_override` (MCP never honors `WHIXPI_WHISPER_CLI` / `WHIXPI_TRANSCRIBE_CLI` or
/// writable `models_dir/runtime`).
pub fn resolve_ggml_runner_exe_in(
    kind: GgmlModelKind,
    models_dir: Option<&Path>,
    allow_env_override: bool,
) -> Result<PathBuf> {
    let env_val = if allow_env_override {
        std::env::var_os(kind.runner_env_var())
    } else {
        None
    };
    let exe_dir = current_exe_dir();
    resolve_ggml_runner_exe_with_models_dir(
        kind,
        exe_dir.as_deref(),
        models_dir,
        allow_env_override,
        env_val,
    )
}

/// Resolves the GGML runner executable without a `models_dir` fallback.
#[allow(dead_code)]
pub fn resolve_ggml_runner_exe(kind: GgmlModelKind, allow_env_override: bool) -> Result<PathBuf> {
    resolve_ggml_runner_exe_in(kind, None, allow_env_override)
}

/// Live GGML subprocess pipeline engine (`whisper-cli.exe` / `transcribe-cli.exe`) followed by
/// optional cached `OmniAsrOnnxAligner` alignment (reused across chunks in the same job/session).
pub struct LiveGgmlPipelineEngine {
    kind: GgmlModelKind,
    models_dir: PathBuf,
    model_path: PathBuf,
    runner_exe: PathBuf,
    aligner_dir: Option<PathBuf>,
    use_gpu: bool,
    cuda_available: bool,
    intra_threads: usize,
    allow_unverified_local_models: bool,
    allow_env_override: bool,
    cached_aligner: Option<OmniAsrOnnxAligner>,
    verified_models: HashSet<String>,
}

impl LiveGgmlPipelineEngine {
    /// Constructs a policy-checked GGML subprocess engine for `kind`.
    /// Returns an honest [`WhixpiError::ModelNotFound`] when the model file or runner binary is
    /// missing, or [`WhixpiError::ModelHashMismatch`] when SHA-256 verification fails and
    /// `allow_unverified_local_models` is `false`.
    pub fn try_new_checked(
        kind: GgmlModelKind,
        models_dir: &Path,
        allow_unverified_local_models: bool,
        allow_env_override: bool,
    ) -> Result<Self> {
        ensure_model_dir_and_files_safe(models_dir, kind.model_id(), &[kind.file_name()])?;
        let model_path = models_dir.join(kind.model_id()).join(kind.file_name());
        if !model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(format!(
                "model '{}' weights were not found in models directory",
                kind.model_id()
            )));
        }

        let mut verified_models = HashSet::new();
        ensure_session_model_verified(
            &mut verified_models,
            models_dir,
            kind.model_id(),
            allow_unverified_local_models,
        )?;
        let runner_exe = resolve_ggml_runner_exe_in(kind, Some(models_dir), allow_env_override)?;
        let aligner_dir = resolve_verified_aligner_dir(models_dir, allow_unverified_local_models)?;
        if aligner_dir.is_some() && !allow_unverified_local_models {
            verified_models.insert(OMNIASR_DIR_NAME.to_string());
        }

        let hw = query_system_info();
        let has_gpu = hw.gpu_name.is_some();
        let use_gpu = has_gpu && hw.free_vram_mb.unwrap_or(0) >= kind.min_free_vram_mb();

        Ok(Self {
            kind,
            models_dir: models_dir.to_path_buf(),
            model_path,
            runner_exe,
            aligner_dir,
            use_gpu,
            cuda_available: use_gpu,
            intra_threads: recommended_intra_threads(),
            allow_unverified_local_models,
            allow_env_override,
            cached_aligner: None,
            verified_models,
        })
    }

    fn ggml_runner_threads(&self) -> usize {
        if self.use_gpu {
            // Keep GPU runner CPU footprint modest so pipelined CPU OmniASR alignment
            // gets full core bandwidth without contention.
            GPU_RUNNER_THREADS.min(self.intra_threads)
        } else {
            self.intra_threads
        }
    }
}

impl PipelineEngine for LiveGgmlPipelineEngine {
    fn model_name(&self) -> &'static str {
        self.kind.model_id()
    }

    fn alignment_engine_name(&self) -> &'static str {
        if self.aligner_dir.is_some() {
            OMNIASR_DIR_NAME
        } else {
            "ggml-native"
        }
    }

    fn device_label(&self) -> &'static str {
        if self.use_gpu { "gpu" } else { "cpu" }
    }

    fn cuda_available(&self) -> bool {
        self.cuda_available
    }

    fn compute_type(&self) -> Option<&'static str> {
        Some(self.kind.compute_type())
    }

    fn models_dir(&self) -> Option<&Path> {
        Some(&self.models_dir)
    }

    fn allow_unverified_local_models(&self) -> bool {
        self.allow_unverified_local_models
    }

    fn allow_env_override(&self) -> bool {
        self.allow_env_override
    }

    fn preferred_chunk_window_sec(&self) -> u64 {
        if self.use_gpu {
            PIPELINE_GPU_CHUNK_WINDOW_SEC
        } else {
            120
        }
    }

    fn supports_pipelined_align(&self) -> bool {
        // Safe only when ASR runs on GPU and OmniASR runs on CPU so the two stages do not
        // compete for the same compute cores or VRAM budget.
        self.use_gpu && self.aligner_dir.is_some()
    }

    fn warm_up_aligner(&mut self) -> Result<()> {
        let Some(ref aligner_dir) = self.aligner_dir else {
            return Ok(());
        };
        ensure_session_model_verified(
            &mut self.verified_models,
            &self.models_dir,
            OMNIASR_DIR_NAME,
            self.allow_unverified_local_models,
        )?;
        let _ = get_or_load_aligner(
            &mut self.cached_aligner,
            aligner_dir,
            &self.models_dir,
            None,
            self.intra_threads,
            self.allow_unverified_local_models,
            self.allow_env_override,
        )?;
        Ok(())
    }

    fn create_pipelined_asr_worker(
        &mut self,
    ) -> Result<
        Option<
            Box<
                dyn FnMut(
                        &AudioChunk,
                        LanguageCode,
                        ContentMode,
                    ) -> Result<(Vec<WordRecord>, Option<f32>)>
                    + Send,
            >,
        >,
    > {
        if !self.supports_pipelined_align() {
            return Ok(None);
        }
        ensure_session_model_verified(
            &mut self.verified_models,
            &self.models_dir,
            self.kind.model_id(),
            self.allow_unverified_local_models,
        )?;
        let kind = self.kind;
        let runner_exe = self.runner_exe.clone();
        let model_path = self.model_path.clone();
        let use_gpu = self.use_gpu;
        let threads = self.ggml_runner_threads();

        Ok(Some(Box::new(move |chunk, language, mode| {
            let cfg = GgmlSubprocessConfig {
                runner_exe: runner_exe.clone(),
                model_path: model_path.clone(),
                use_gpu,
                threads,
            };
            let mut runner = match kind.backend_kind() {
                GgmlBackendKind::WhisperCpp => GgmlSubprocessEngine::new(cfg)?,
                GgmlBackendKind::TranscribeCpp => GgmlSubprocessEngine::new_transcribe_cpp(cfg)?,
            };
            let asr_out = runner.transcribe_chunk(chunk, language, mode)?;
            drop(runner);
            Ok((asr_out.words, asr_out.no_speech_prob))
        })))
    }

    fn align_pipelined_words(
        &mut self,
        chunk: &AudioChunk,
        words: Vec<WordRecord>,
    ) -> Result<Vec<WordRecord>> {
        if words.is_empty() {
            return Ok(words);
        }
        let Some(ref aligner_dir) = self.aligner_dir else {
            return Ok(words);
        };
        ensure_session_model_verified(
            &mut self.verified_models,
            &self.models_dir,
            OMNIASR_DIR_NAME,
            self.allow_unverified_local_models,
        )?;
        let aligner = get_or_load_aligner(
            &mut self.cached_aligner,
            aligner_dir,
            &self.models_dir,
            None,
            self.intra_threads,
            self.allow_unverified_local_models,
            self.allow_env_override,
        )?;
        aligner.align_words(&chunk.samples, chunk.start_seconds(), &words)
    }

    fn run_asr_and_align(
        &mut self,
        chunk: &AudioChunk,
        speech_segments: &[SpeechSegment],
        language: LanguageCode,
        mode: ContentMode,
    ) -> Result<(Vec<WordRecord>, Option<f32>)> {
        if speech_segments.is_empty() {
            return Ok((Vec::new(), Some(1.0)));
        }

        ensure_session_model_verified(
            &mut self.verified_models,
            &self.models_dir,
            self.kind.model_id(),
            self.allow_unverified_local_models,
        )?;
        let cfg = GgmlSubprocessConfig {
            runner_exe: self.runner_exe.clone(),
            model_path: self.model_path.clone(),
            use_gpu: self.use_gpu,
            threads: self.ggml_runner_threads(),
        };
        let mut runner = match self.kind.backend_kind() {
            GgmlBackendKind::WhisperCpp => GgmlSubprocessEngine::new(cfg)?,
            GgmlBackendKind::TranscribeCpp => GgmlSubprocessEngine::new_transcribe_cpp(cfg)?,
        };
        let asr_out = runner.transcribe_chunk(chunk, language, mode)?;
        drop(runner);

        let words = self.align_pipelined_words(chunk, asr_out.words)?;

        Ok((words, asr_out.no_speech_prob))
    }
}

/// Policy-aware engine selector.
///
/// - When `requested_model` is `Some(id)`: strictly resolves that model and returns an explicit
///   error if weights, runner binary, or SHA-256 verification fail (never silently downgrades to
///   [`PendingWaveCEngine`]).
/// - When `requested_model` is `None`: returns [`LiveOnnxPipelineEngine`] if verified Parakeet
///   weights exist, returns `Err` if present weights fail SHA-256 verification while
///   `!sec.allow_unverified_local_models`, or falls back honestly to [`PendingWaveCEngine`] when
///   no Parakeet model is installed.
pub fn auto_select_engine_checked(
    paths: &AppPaths,
    cfg: &AppConfig,
    sec: &SecurityConfig,
    requested_model: Option<&str>,
    allow_env_override: bool,
) -> Result<Box<dyn PipelineEngine>> {
    let models_dir = if allow_env_override {
        resolve_effective_models_dir(paths, cfg)
    } else {
        resolve_models_dir(paths, cfg)
    };

    let effective_request = match requested_model.map(str::trim).filter(|s| !s.is_empty()) {
        Some(req) if req.eq_ignore_ascii_case("auto") => None,
        Some(req) => Some(req),
        None => cfg
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto")),
    };

    if let Some(raw_model) = effective_request {
        let norm = raw_model.to_ascii_lowercase();
        return match norm.as_str() {
            PARAKEET_DIR_NAME | "parakeet" => {
                let engine = LiveOnnxPipelineEngine::try_new_checked(
                    &models_dir,
                    None,
                    sec.allow_unverified_local_models,
                    allow_env_override,
                )?
                .ok_or_else(|| {
                    WhixpiError::ModelNotFound(format!(
                        "model '{PARAKEET_DIR_NAME}' was not found in models directory"
                    ))
                })?;
                Ok(Box::new(engine))
            }
            BITIG_MODEL_ID | "bitig" => Ok(Box::new(LiveGgmlPipelineEngine::try_new_checked(
                GgmlModelKind::BitigLarge,
                &models_dir,
                sec.allow_unverified_local_models,
                allow_env_override,
            )?)),
            NIZARCAN_MODEL_ID | "nizarcan" => {
                Ok(Box::new(LiveGgmlPipelineEngine::try_new_checked(
                    GgmlModelKind::NizarcanParakeet,
                    &models_dir,
                    sec.allow_unverified_local_models,
                    allow_env_override,
                )?))
            }
            other => Err(WhixpiError::ModelNotFound(format!(
                "unsupported or unknown model '{other}'"
            ))),
        };
    }

    // Automatic mode:
    // 1. Prefer verified Bitig Large v1.0 when its runner is present AND GPU VRAM meets threshold.
    // 2. Otherwise prefer verified QiTV Parakeet ONNX (fast CPU-friendly default).
    // 3. Otherwise fall back to verified Bitig Large v1.0 (CPU mode) if installed.
    // 4. Otherwise fall back to verified Nizarcan Parakeet GGML if installed with runner.
    // 5. Otherwise return PendingWaveCEngine cleanly.
    let bitig_file = models_dir.join(BITIG_MODEL_ID).join(BITIG_FILE_NAME);
    let bitig_candidate = if bitig_file.is_file() {
        match LiveGgmlPipelineEngine::try_new_checked(
            GgmlModelKind::BitigLarge,
            &models_dir,
            sec.allow_unverified_local_models,
            allow_env_override,
        ) {
            Ok(engine) => Some(engine),
            Err(WhixpiError::ModelNotFound(_)) => None,
            Err(other) => return Err(other),
        }
    } else {
        None
    };

    if let Some(bitig) = bitig_candidate {
        if bitig.use_gpu {
            return Ok(Box::new(bitig));
        }
        if let Some(parakeet) = LiveOnnxPipelineEngine::try_new_checked(
            &models_dir,
            None,
            sec.allow_unverified_local_models,
            allow_env_override,
        )? {
            return Ok(Box::new(parakeet));
        }
        return Ok(Box::new(bitig));
    }

    if let Some(parakeet) = LiveOnnxPipelineEngine::try_new_checked(
        &models_dir,
        None,
        sec.allow_unverified_local_models,
        allow_env_override,
    )? {
        return Ok(Box::new(parakeet));
    }

    let nizarcan_file = models_dir.join(NIZARCAN_MODEL_ID).join(NIZARCAN_FILE_NAME);
    if nizarcan_file.is_file() {
        match LiveGgmlPipelineEngine::try_new_checked(
            GgmlModelKind::NizarcanParakeet,
            &models_dir,
            sec.allow_unverified_local_models,
            allow_env_override,
        ) {
            Ok(engine) => return Ok(Box::new(engine)),
            Err(WhixpiError::ModelNotFound(_)) => {}
            Err(other) => return Err(other),
        }
    }

    Ok(Box::new(PendingWaveCEngine))
}

/// Automatically selects a pipeline engine for local CLI/IPC using `security.toml` policy.
/// Retains fallback compatibility for callers expecting `Box<dyn PipelineEngine>`.
#[allow(dead_code)]
#[must_use]
pub fn auto_select_engine(paths: &AppPaths, cfg: &AppConfig) -> Box<dyn PipelineEngine> {
    auto_select_engine_with_env(paths, cfg, true)
}

/// Automatically selects a pipeline engine delegating to [`auto_select_engine_checked`] with
/// safe policy defaults (`SecurityConfig::default()` if `security.toml` cannot be loaded).
#[must_use]
pub fn auto_select_engine_with_env(
    paths: &AppPaths,
    cfg: &AppConfig,
    allow_env_override: bool,
) -> Box<dyn PipelineEngine> {
    let sec = load_security_config(paths).unwrap_or_default();
    auto_select_engine_checked(paths, cfg, &sec, None, allow_env_override)
        .unwrap_or_else(|_| Box::new(PendingWaveCEngine))
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::GlossaryEntry;
    use whixpi_nlp::TurkishNlpEngine;

    #[test]
    fn try_new_returns_none_when_parakeet_missing()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        assert!(LiveOnnxPipelineEngine::try_new(dir.path(), None).is_none());
        assert!(LiveOnnxPipelineEngine::try_new_checked(dir.path(), None, false, false)?.is_none());
        Ok(())
    }

    #[test]
    fn try_new_detects_parakeet_with_and_without_aligner()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let parakeet_dir = dir.path().join(PARAKEET_DIR_NAME);
        std::fs::create_dir_all(&parakeet_dir)?;
        std::fs::write(parakeet_dir.join(PARAKEET_ENCODER_FILE), b"placeholder")?;
        // Incomplete Parakeet directory must not be selected.
        assert!(LiveOnnxPipelineEngine::try_new(dir.path(), None).is_none());

        std::fs::write(parakeet_dir.join(PARAKEET_DECODER_FILE), b"placeholder")?;
        std::fs::write(parakeet_dir.join(PARAKEET_JOINER_FILE), b"placeholder")?;
        assert!(LiveOnnxPipelineEngine::try_new(dir.path(), None).is_none());

        std::fs::write(parakeet_dir.join(PARAKEET_TOKENS_FILE), b"placeholder")?;

        let without_aligner = LiveOnnxPipelineEngine::try_new(dir.path(), None)
            .ok_or("expected LiveOnnxPipelineEngine without aligner")?;
        assert_eq!(without_aligner.model_name(), "qitv-asr-tr-parakeet");
        assert_eq!(
            without_aligner.alignment_engine_name(),
            "parakeet-tdt-native"
        );
        assert_eq!(without_aligner.compute_type(), Some("int8"));
        assert!(!without_aligner.cuda_available());
        assert_eq!(without_aligner.device_label(), "cpu");

        let aligner_dir = dir.path().join(OMNIASR_DIR_NAME);
        std::fs::create_dir_all(&aligner_dir)?;
        std::fs::write(aligner_dir.join(OMNIASR_MODEL_FILE), b"placeholder")?;
        // Incomplete aligner directory (missing vocab.json) falls back to native timing.
        let incomplete_aligner = LiveOnnxPipelineEngine::try_new(dir.path(), None)
            .ok_or("expected LiveOnnxPipelineEngine with incomplete aligner")?;
        assert_eq!(
            incomplete_aligner.alignment_engine_name(),
            "parakeet-tdt-native"
        );

        std::fs::write(aligner_dir.join(OMNIASR_VOCAB_FILE), b"{}")?;
        let with_aligner = LiveOnnxPipelineEngine::try_new(dir.path(), None)
            .ok_or("expected LiveOnnxPipelineEngine with aligner")?;
        assert_eq!(
            with_aligner.alignment_engine_name(),
            "omniasr-ctc-300m-int8"
        );
        Ok(())
    }

    #[test]
    fn unverified_fake_models_are_rejected_when_allow_unverified_is_false()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let parakeet_dir = dir.path().join(PARAKEET_DIR_NAME);
        std::fs::create_dir_all(&parakeet_dir)?;
        for file in [
            PARAKEET_ENCODER_FILE,
            PARAKEET_DECODER_FILE,
            PARAKEET_JOINER_FILE,
            PARAKEET_TOKENS_FILE,
        ] {
            std::fs::write(parakeet_dir.join(file), b"tampered-bytes")?;
        }

        let err = LiveOnnxPipelineEngine::try_new_checked(dir.path(), None, false, false);
        assert!(
            matches!(err, Err(WhixpiError::ModelHashMismatch { .. })),
            "expected ModelHashMismatch for fake Parakeet model"
        );

        let silero_dir = dir.path().join(SILERO_DIR_NAME);
        std::fs::create_dir_all(&silero_dir)?;
        std::fs::write(silero_dir.join(SILERO_FILE_NAME), b"fake-silero")?;
        assert!(try_load_silero_vad_checked(dir.path(), None, false, false).is_none());

        let bitig_dir = dir.path().join(BITIG_MODEL_ID);
        std::fs::create_dir_all(&bitig_dir)?;
        std::fs::write(bitig_dir.join(BITIG_FILE_NAME), b"fake-ggml")?;
        let ggml_err = LiveGgmlPipelineEngine::try_new_checked(
            GgmlModelKind::BitigLarge,
            dir.path(),
            false,
            false,
        );
        assert!(
            matches!(ggml_err, Err(WhixpiError::ModelHashMismatch { .. })),
            "expected ModelHashMismatch for fake Bitig GGML model"
        );

        let paths = AppPaths {
            config_dir: dir.path().join("config"),
            models_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig::default();
        let sec = SecurityConfig {
            allow_unverified_local_models: false,
            ..SecurityConfig::default()
        };
        let auto_err = auto_select_engine_checked(&paths, &cfg, &sec, None, false);
        assert!(
            matches!(auto_err, Err(WhixpiError::ModelHashMismatch { .. })),
            "auto_select_engine_checked must refuse tampered Parakeet weights"
        );
        Ok(())
    }

    #[test]
    fn mcp_policy_blocks_ort_env_override_and_models_dir_dll()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let models_dir = dir.path().join("models");
        let exe_dir = dir.path().join("bin");
        let attacker_dir = dir.path().join("attacker");
        std::fs::create_dir_all(&models_dir)?;
        std::fs::create_dir_all(&exe_dir)?;
        std::fs::create_dir_all(&attacker_dir)?;

        let models_dll = models_dir.join(ORT_DYLIB_NAME);
        let env_dll = attacker_dir.join(ORT_DYLIB_NAME);
        let exe_dll = exe_dir.join(ORT_DYLIB_NAME);
        std::fs::write(&models_dll, b"writable-models-dll")?;
        std::fs::write(&env_dll, b"env-hijack-dll")?;

        // MCP mode (allow_env_override = false) MUST ignore ORT_DYLIB_PATH, writable models_dir DLL,
        // and PATH entries, even if allow_unverified_local_models were true.
        let mcp_none = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            true,
            false,
            Some(env_dll.clone().into_os_string()),
            Some(attacker_dir.clone().into_os_string()),
        )?;
        assert_eq!(mcp_none, None);

        // Local mode with allow_unverified_local_models=false honors ORT_DYLIB_PATH when exe sibling absent,
        // but refuses writable models_dir DLL when env var is absent.
        let local_env = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            false,
            true,
            Some(env_dll.clone().into_os_string()),
            None,
        )?;
        assert_eq!(local_env, Some(env_dll.clone()));

        let local_refuses_models_dll = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            false,
            true,
            None,
            None,
        )?;
        assert_eq!(local_refuses_models_dll, None);

        // Local mode falls back to absolute PATH entries when exe sibling, ORT_DYLIB_PATH, and models_dir DLL are absent.
        let local_path_hit = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            false,
            true,
            None,
            Some(attacker_dir.clone().into_os_string()),
        )?;
        assert_eq!(local_path_hit, Some(env_dll.clone()));

        // Local mode with allow_unverified_local_models=true permits models_dir DLL as last fallback before PATH.
        let local_allows_models_dll = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            true,
            true,
            None,
            Some(attacker_dir.clone().into_os_string()),
        )?;
        assert_eq!(local_allows_models_dll, Some(models_dll));

        // When exe sibling exists, it always takes precedence over ORT_DYLIB_PATH, models_dir DLL, and PATH.
        std::fs::write(&exe_dll, b"trusted-exe-sibling")?;
        let mcp_exe = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            false,
            false,
            Some(env_dll.clone().into_os_string()),
            Some(attacker_dir.clone().into_os_string()),
        )?;
        assert_eq!(mcp_exe, Some(exe_dll.clone()));

        let local_exe = resolve_ort_dylib_inner(
            None,
            Some(&models_dir),
            Some(&exe_dir),
            true,
            true,
            Some(env_dll.into_os_string()),
            Some(attacker_dir.into_os_string()),
        )?;
        assert_eq!(local_exe, Some(exe_dll));
        Ok(())
    }

    #[test]
    fn shared_ort_env_mcp_rejects_ort_dylib_path_env_without_panic()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        if std::env::var_os("WHIXPI_ORT_MCP_CHILD").is_some() {
            let dir = tempfile::tempdir()?;
            let err = shared_ort_env_with_policy(None, Some(dir.path()), true, false);
            assert!(
                matches!(err, Err(WhixpiError::ModelNotFound(_))),
                "expected ModelNotFound in MCP mode even when ORT_DYLIB_PATH is set"
            );
            return Ok(());
        }

        let dir = tempfile::tempdir()?;
        let fake_dll = dir.path().join(ORT_DYLIB_NAME);
        std::fs::write(&fake_dll, b"not-a-real-dll")?;

        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "live_engine::tests::shared_ort_env_mcp_rejects_ort_dylib_path_env_without_panic",
            ])
            .env("WHIXPI_ORT_MCP_CHILD", "1")
            .env("ORT_DYLIB_PATH", &fake_dll)
            .status()?;
        assert!(
            status.success(),
            "child MCP ORT policy test failed: {status}"
        );
        Ok(())
    }

    #[test]
    fn ggml_engine_skips_runner_and_aligner_on_empty_speech_segments()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut engine = LiveGgmlPipelineEngine {
            kind: GgmlModelKind::BitigLarge,
            models_dir: PathBuf::from("nonexistent_models_dir"),
            model_path: PathBuf::from("nonexistent_model.bin"),
            runner_exe: PathBuf::from("nonexistent_whisper_cli.exe"),
            aligner_dir: Some(PathBuf::from("nonexistent_aligner")),
            use_gpu: false,
            cuda_available: false,
            intra_threads: 1,
            allow_unverified_local_models: false,
            allow_env_override: false,
            cached_aligner: None,
            verified_models: HashSet::new(),
        };
        let chunk = AudioChunk {
            samples: vec![0.0_f32; 16_000],
            sample_rate: 16_000,
            start_sample: 0,
        };
        let (words, no_speech_prob) =
            engine.run_asr_and_align(&chunk, &[], LanguageCode::Tr, ContentMode::Video)?;
        assert!(words.is_empty());
        assert_eq!(no_speech_prob, Some(1.0));
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn model_verification_rejects_ntfs_junction_dir()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let models_dir = dir.path().join("models");
        let real_target = dir.path().join("external_target");
        std::fs::create_dir_all(&models_dir)?;
        std::fs::create_dir_all(&real_target)?;
        for file in [
            PARAKEET_ENCODER_FILE,
            PARAKEET_DECODER_FILE,
            PARAKEET_JOINER_FILE,
            PARAKEET_TOKENS_FILE,
        ] {
            std::fs::write(real_target.join(file), b"dummy")?;
        }
        let junction = models_dir.join(PARAKEET_DIR_NAME);
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&real_target)
            .status()?;
        assert!(status.success(), "mklink /J failed: {status}");

        let err = LiveOnnxPipelineEngine::try_new_checked(&models_dir, None, false, false);
        let err_unverified =
            LiveOnnxPipelineEngine::try_new_checked(&models_dir, None, true, false);
        let _ = std::fs::remove_dir(&junction);

        assert!(
            matches!(err, Err(WhixpiError::SecurityViolation(_))),
            "expected SecurityViolation for junction model dir"
        );
        assert!(
            matches!(err_unverified, Err(WhixpiError::SecurityViolation(_))),
            "expected SecurityViolation for junction model dir even when allow_unverified=true"
        );
        Ok(())
    }

    #[test]
    fn ggml_runner_lookup_respects_mcp_env_lock_and_errors_honestly()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let exe_dir = dir.path().join("exe");
        let bin_dir = exe_dir.join("bin");
        let custom_dir = dir.path().join("custom");
        std::fs::create_dir_all(&bin_dir)?;
        std::fs::create_dir_all(&custom_dir)?;

        let custom_cli = custom_dir.join(WHISPER_CLI_NAME);
        std::fs::write(&custom_cli, b"custom")?;

        // MCP mode ignores WHIXPI_WHISPER_CLI.
        let mcp_err = resolve_ggml_runner_exe_inner(
            GgmlModelKind::BitigLarge,
            Some(&exe_dir),
            false,
            Some(custom_cli.clone().into_os_string()),
        );
        assert!(matches!(mcp_err, Err(WhixpiError::ModelNotFound(_))));

        // Local CLI mode uses WHIXPI_WHISPER_CLI when valid.
        let local_cli = resolve_ggml_runner_exe_inner(
            GgmlModelKind::BitigLarge,
            Some(&exe_dir),
            true,
            Some(custom_cli.clone().into_os_string()),
        )?;
        assert_eq!(local_cli, custom_cli);

        // Sibling bin/whisper-cli.exe works even in MCP mode.
        let bin_cli = bin_dir.join(WHISPER_CLI_NAME);
        std::fs::write(&bin_cli, b"sibling")?;
        let resolved_bin =
            resolve_ggml_runner_exe_inner(GgmlModelKind::BitigLarge, Some(&exe_dir), false, None)?;
        assert_eq!(resolved_bin, bin_cli);

        // Missing explicit model ID returns ModelNotFound instead of PendingWaveCEngine.
        let paths = AppPaths {
            config_dir: dir.path().join("config"),
            models_dir: dir.path().join("empty_models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig::default();
        let sec = SecurityConfig::default();
        for model in [BITIG_MODEL_ID, NIZARCAN_MODEL_ID, "unknown-model"] {
            let err = auto_select_engine_checked(&paths, &cfg, &sec, Some(model), false);
            assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
        }
        Ok(())
    }

    #[test]
    fn auto_select_engine_falls_back_to_pending_when_dir_empty()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().join("config"),
            models_dir: dir.path().join("empty_models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig {
            models_dir: Some(
                dir.path()
                    .join("empty_models")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..AppConfig::default()
        };
        let engine_no_env = auto_select_engine_with_env(&paths, &cfg, false);
        assert_eq!(engine_no_env.model_name(), "none_wave_c_pending");

        let engine = auto_select_engine(&paths, &cfg);
        if env_models_dir().is_none() {
            assert_eq!(engine.model_name(), "none_wave_c_pending");
        }
        Ok(())
    }

    #[test]
    fn turkish_nlp_glossary_handles_apostrophe_suffixes_and_case() {
        let glossary = vec![
            GlossaryEntry {
                wrong: "Cloud".to_string(),
                correct: "Claude".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "Antropik".to_string(),
                correct: "Anthropic".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "hiQ".to_string(),
                correct: "Haiku".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "fable".to_string(),
                correct: "Fable".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "opus".to_string(),
                correct: "Opus".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
        ];

        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text("Cloud'un", ContentMode::Video, &glossary),
            "Claude'un"
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text("Antropik,", ContentMode::Video, &glossary),
            "Anthropic,"
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text("hiQ", ContentMode::Video, &glossary),
            "Haiku"
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text("fable'ın", ContentMode::Video, &glossary),
            "Fable'ın"
        );
        assert_eq!(
            TurkishNlpEngine::normalize_turkish_text("opus", ContentMode::Video, &glossary),
            "Opus"
        );
    }

    #[test]
    fn runtime_availability_finds_exe_and_models_runtime_and_blocks_path_in_mcp()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let exe_dir = dir.path().join("exe");
        let models_dir = dir.path().join("models");
        let models_runtime = models_dir.join("runtime");
        let path_dir = dir.path().join("path_dir");
        std::fs::create_dir_all(&exe_dir)?;
        std::fs::create_dir_all(&models_runtime)?;
        std::fs::create_dir_all(&path_dir)?;

        let ort_in_path = path_dir.join(ORT_DYLIB_NAME);
        let whisper_in_path = path_dir.join(WHISPER_CLI_NAME);
        let transcribe_in_path = path_dir.join(TRANSCRIBE_CLI_NAME);
        std::fs::write(&ort_in_path, b"path-ort")?;
        std::fs::write(&whisper_in_path, b"path-whisper")?;
        std::fs::write(&transcribe_in_path, b"path-transcribe")?;
        std::fs::write(path_dir.join("cudart64_12.dll"), b"path-cuda")?;

        // MCP mode (allow_env_override == false) must NEVER inspect PATH or env vars.
        let mcp_empty = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            false,
            false,
            RuntimeEnvSnapshot {
                ort_dylib: Some(ort_in_path.clone().into_os_string()),
                whisper_cli: Some(whisper_in_path.into_os_string()),
                transcribe_cli: Some(transcribe_in_path.into_os_string()),
                cuda_path: Some(path_dir.clone().into_os_string()),
                path: Some(path_dir.clone().into_os_string()),
            },
        );
        assert!(!mcp_empty.ort_dll_found);
        assert_eq!(mcp_empty.ort_dll_path, None);
        assert!(!mcp_empty.whisper_cli_found);
        assert!(!mcp_empty.transcribe_cli_found);
        assert!(!mcp_empty.cuda_runtime_hint);

        // Local mode (allow_env_override == true) mirrors real loaders 1:1:
        // ORT resolves from PATH, while GGML runners only resolve from exe/bin/models_runtime/env (not PATH).
        let local_path = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            false,
            true,
            RuntimeEnvSnapshot {
                ort_dylib: None,
                whisper_cli: None,
                transcribe_cli: None,
                cuda_path: None,
                path: Some(path_dir.into_os_string()),
            },
        );
        assert!(local_path.ort_dll_found);
        assert_eq!(local_path.ort_dll_path.as_deref(), Some("system_path"));
        assert!(
            !local_path
                .ort_dll_path
                .as_deref()
                .unwrap_or("")
                .contains(['\\', '/'])
        );
        assert!(!local_path.whisper_cli_found);
        assert!(!local_path.transcribe_cli_found);
        assert!(local_path.cuda_runtime_hint);

        // MCP mode (allow_env_override == false) mirrors real loaders 1:1:
        // bin/ and models_dir/runtime/ MUST NOT be reported for ORT or GGML runners.
        let exe_bin = exe_dir.join("bin");
        let exe_rt = exe_dir.join("runtime");
        std::fs::create_dir_all(&exe_bin)?;
        std::fs::create_dir_all(&exe_rt)?;
        std::fs::write(exe_bin.join(ORT_DYLIB_NAME), b"bin-ort")?;
        std::fs::write(exe_rt.join(ORT_DYLIB_NAME), b"rt-ort")?;
        std::fs::write(models_dir.join(ORT_DYLIB_NAME), b"models-ort")?;
        std::fs::write(models_runtime.join(ORT_DYLIB_NAME), b"models-rt-ort")?;
        std::fs::write(exe_rt.join(WHISPER_CLI_NAME), b"exe-rt-whisper")?;
        std::fs::write(models_runtime.join(WHISPER_CLI_NAME), b"rt-whisper")?;
        std::fs::write(models_runtime.join(TRANSCRIBE_CLI_NAME), b"rt-transcribe")?;
        std::fs::write(models_runtime.join("ggml-cuda.dll"), b"rt-cuda")?;

        let mcp_strict_miss = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            true,
            false,
            RuntimeEnvSnapshot {
                ort_dylib: None,
                whisper_cli: None,
                transcribe_cli: None,
                cuda_path: None,
                path: None,
            },
        );
        assert!(!mcp_strict_miss.ort_dll_found);
        assert_eq!(mcp_strict_miss.ort_dll_path, None);
        assert!(!mcp_strict_miss.whisper_cli_found);
        assert!(!mcp_strict_miss.transcribe_cli_found);
        assert!(!mcp_strict_miss.cuda_runtime_hint);

        // Local mode with allow_unverified_local_models=false refuses writable models_dir ORT,
        // while finding managed GGML runners in models_dir/runtime/.
        let local_models_strict = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            false,
            true,
            RuntimeEnvSnapshot {
                ort_dylib: None,
                whisper_cli: None,
                transcribe_cli: None,
                cuda_path: None,
                path: None,
            },
        );
        assert!(!local_models_strict.ort_dll_found);
        assert!(local_models_strict.whisper_cli_found);
        assert!(local_models_strict.transcribe_cli_found);
        assert!(local_models_strict.cuda_runtime_hint);

        // Local mode with allow_unverified_local_models=true reports models_dir ORT.
        let local_models_unverified = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            true,
            true,
            RuntimeEnvSnapshot {
                ort_dylib: None,
                whisper_cli: None,
                transcribe_cli: None,
                cuda_path: None,
                path: None,
            },
        );
        assert!(local_models_unverified.ort_dll_found);
        assert_eq!(
            local_models_unverified.ort_dll_path.as_deref(),
            Some("models_dir")
        );

        // MCP mode detects ONLY exe_dir/onnxruntime.dll and exe_dir(+/bin) GGML runners.
        let exe_ort = exe_dir.join(ORT_DYLIB_NAME);
        std::fs::write(&exe_ort, b"exe-ort")?;
        std::fs::write(exe_bin.join(WHISPER_CLI_NAME), b"bin-whisper")?;
        std::fs::write(exe_dir.join(TRANSCRIBE_CLI_NAME), b"exe-transcribe")?;
        std::fs::write(exe_bin.join("ggml-cuda.dll"), b"bin-cuda")?;

        let mcp_local = detect_runtime_availability_inner(
            &models_dir,
            Some(&exe_dir),
            false,
            false,
            RuntimeEnvSnapshot {
                ort_dylib: None,
                whisper_cli: None,
                transcribe_cli: None,
                cuda_path: None,
                path: None,
            },
        );
        assert!(mcp_local.ort_dll_found);
        assert_eq!(mcp_local.ort_dll_path.as_deref(), Some("exe_dir"));
        assert!(mcp_local.whisper_cli_found);
        assert!(mcp_local.transcribe_cli_found);
        assert!(mcp_local.cuda_runtime_hint);
        Ok(())
    }

    #[test]
    fn auto_select_picks_nizarcan_when_sole_installed_asr_and_normalizes_auto()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let models_dir = dir.path().join("models");
        let nizarcan_dir = models_dir.join(NIZARCAN_MODEL_ID);
        let rt_dir = models_dir.join("runtime");
        std::fs::create_dir_all(&nizarcan_dir)?;
        std::fs::create_dir_all(&rt_dir)?;
        std::fs::write(nizarcan_dir.join(NIZARCAN_FILE_NAME), b"fake-gguf")?;
        std::fs::write(rt_dir.join(TRANSCRIBE_CLI_NAME), b"fake-runner")?;

        let paths = AppPaths {
            config_dir: dir.path().join("config"),
            models_dir: models_dir.clone(),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig {
            models_dir: Some(models_dir.to_string_lossy().into_owned()),
            default_model: Some("auto".to_string()),
            ..AppConfig::default()
        };
        let sec_unverified = SecurityConfig {
            allow_unverified_local_models: true,
            ..SecurityConfig::default()
        };

        let engine = auto_select_engine_checked(&paths, &cfg, &sec_unverified, None, true)?;
        assert_eq!(engine.model_name(), NIZARCAN_MODEL_ID);

        // Explicit requested_model="auto" also overrides cfg.default_model and auto-selects.
        let cfg_with_missing_default = AppConfig {
            default_model: Some(BITIG_MODEL_ID.to_string()),
            ..cfg.clone()
        };
        let engine_auto = auto_select_engine_checked(
            &paths,
            &cfg_with_missing_default,
            &sec_unverified,
            Some("AUTO"),
            true,
        )?;
        assert_eq!(engine_auto.model_name(), NIZARCAN_MODEL_ID);

        // With allow_unverified_local_models=false, tampered/unverified nizarcan weights fail closed.
        let sec_strict = SecurityConfig {
            allow_unverified_local_models: false,
            ..SecurityConfig::default()
        };
        let err = auto_select_engine_checked(&paths, &cfg, &sec_strict, None, true);
        assert!(matches!(err, Err(WhixpiError::ModelHashMismatch { .. })));
        Ok(())
    }

    #[test]
    fn session_model_verification_cache_skips_rehash_after_first_insert()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut verified = HashSet::new();
        // Pre-populated session cache skips filesystem check & hash entirely.
        verified.insert(PARAKEET_DIR_NAME.to_string());
        ensure_session_model_verified(&mut verified, dir.path(), PARAKEET_DIR_NAME, false)?;
        // Uncached missing model still fails closed.
        let err = ensure_session_model_verified(&mut verified, dir.path(), BITIG_MODEL_ID, false);
        assert!(matches!(err, Err(WhixpiError::ModelHashMismatch { .. })));
        Ok(())
    }

    #[test]
    fn resolve_ggml_runner_models_dir_allowed_locally_blocked_in_mcp()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let exe_dir = dir.path().join("exe");
        let models_dir = dir.path().join("models");
        let rt_dir = models_dir.join("runtime").join("whisper-cpp");
        std::fs::create_dir_all(&exe_dir)?;
        std::fs::create_dir_all(&rt_dir)?;
        let managed_cli = rt_dir.join(WHISPER_CLI_NAME);
        std::fs::write(&managed_cli, b"managed-whisper")?;

        let local_ok = resolve_ggml_runner_exe_with_models_dir(
            GgmlModelKind::BitigLarge,
            Some(&exe_dir),
            Some(&models_dir),
            true,
            None,
        )?;
        assert_eq!(local_ok, managed_cli);

        let mcp_blocked = resolve_ggml_runner_exe_with_models_dir(
            GgmlModelKind::BitigLarge,
            Some(&exe_dir),
            Some(&models_dir),
            false,
            None,
        );
        assert!(matches!(mcp_blocked, Err(WhixpiError::ModelNotFound(_))));
        Ok(())
    }

    #[test]
    fn auto_select_honors_config_default_model_and_rejects_missing_explicit()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().join("config"),
            models_dir: dir.path().to_path_buf(),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig {
            default_model: Some(BITIG_MODEL_ID.to_string()),
            ..AppConfig::default()
        };
        let sec = SecurityConfig::default();

        let err = auto_select_engine_checked(&paths, &cfg, &sec, None, false);
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
        Ok(())
    }

    #[test]
    fn dynamic_intra_threads_scales_safely_within_4_to_8() {
        assert_eq!(compute_intra_threads(1), 4);
        assert_eq!(compute_intra_threads(2), 4);
        assert_eq!(compute_intra_threads(4), 4);
        assert_eq!(compute_intra_threads(6), 4);
        assert_eq!(compute_intra_threads(8), 5);
        assert_eq!(compute_intra_threads(12), 8);
        assert_eq!(compute_intra_threads(16), 8);
        assert_eq!(compute_intra_threads(32), 8);
    }

    #[test]
    fn ggml_engine_enables_pipelining_and_180s_window_only_when_gpu_and_aligner_present() {
        let base = LiveGgmlPipelineEngine {
            kind: GgmlModelKind::BitigLarge,
            models_dir: PathBuf::from("models"),
            model_path: PathBuf::from("models/bitig.bin"),
            runner_exe: PathBuf::from("whisper-cli.exe"),
            aligner_dir: Some(PathBuf::from("models/omniasr")),
            use_gpu: true,
            cuda_available: true,
            intra_threads: 8,
            allow_unverified_local_models: false,
            allow_env_override: false,
            cached_aligner: None,
            verified_models: HashSet::new(),
        };
        assert_eq!(base.preferred_chunk_window_sec(), 180);
        assert!(base.supports_pipelined_align());
        assert_eq!(base.ggml_runner_threads(), 4);

        let cpu_only = LiveGgmlPipelineEngine {
            use_gpu: false,
            cuda_available: false,
            ..base
        };
        assert_eq!(cpu_only.preferred_chunk_window_sec(), 120);
        assert!(!cpu_only.supports_pipelined_align());
        assert_eq!(cpu_only.ggml_runner_threads(), 8);

        let gpu_no_aligner = LiveGgmlPipelineEngine {
            use_gpu: true,
            cuda_available: true,
            aligner_dir: None,
            ..cpu_only
        };
        assert_eq!(gpu_no_aligner.preferred_chunk_window_sec(), 180);
        assert!(!gpu_no_aligner.supports_pipelined_align());
    }
}
