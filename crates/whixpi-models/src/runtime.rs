//! SHA-256 pinned official `ggml-org/whisper.cpp` runtime installer for Windows.
//!
//! Strictly human-GUI initiated (never exposed to MCP tools). Downloads ONLY
//! hardcoded official `ggml-org/whisper.cpp` GitHub Release archives, enforces
//! exact byte length and constant-time SHA-256 verification before extraction,
//! and extracts ONLY a strict filename allowlist (`whisper-cli.exe` and its
//! required runtime DLLs — never test/server/unrelated binaries).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Client, redirect};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use url::Url;
use whixpi_core::{Result, WhixpiError};
use whixpi_security::verify_sha256_file;

use crate::manager::DownloadProgress;

/// Synthetic progress identifier emitted on `whixpi://model-download-progress`
/// while installing the optional `whisper.cpp` runner.
pub const WHISPER_RUNTIME_MODEL_ID: &str = "whisper-cpp-runtime";

const MAX_REDIRECT_HOPS: usize = 5;
const CONNECT_TIMEOUT_SECS: u64 = 15;
const DOWNLOAD_TIMEOUT_SECS: u64 = 3600;
const PROGRESS_BYTE_STEP: u64 = 256 * 1024;
const MAX_SINGLE_EXTRACTED_FILE_BYTES: u64 = 900 * 1024 * 1024;
const MAX_TOTAL_EXTRACTED_BYTES: u64 = 1_600 * 1024 * 1024;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

const ALLOWED_RUNTIME_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[cfg(windows)]
const WHISPER_CLI_EXE: &str = "whisper-cli.exe";
#[cfg(not(windows))]
const WHISPER_CLI_EXE: &str = "whisper-cli";

const CUDA_MARKER_DLL: &str = "ggml-cuda.dll";

/// Supported official `ggml-org/whisper.cpp` Windows runtime variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WhisperRuntimeVariant {
    /// Official `b5907` NVIDIA CUDA 12.4 Windows x64 runtime (`~701.5 MiB` zip).
    Cuda,
    /// Official `b5907` pure-MIT CPU Windows x64 runtime (`~8.74 MiB` zip).
    Cpu,
}

impl WhisperRuntimeVariant {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cuda => "cuda",
            Self::Cpu => "cpu",
        }
    }
}

/// Cryptographically pinned archive descriptor for an official `whisper.cpp` release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WhisperRuntimeSpec {
    pub variant: WhisperRuntimeVariant,
    pub release_tag: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub required_free_bytes: u64,
}

const WHISPER_CUDA_SPEC: WhisperRuntimeSpec = WhisperRuntimeSpec {
    variant: WhisperRuntimeVariant::Cuda,
    release_tag: "b5907",
    file_name: "whisper-bin-win-cuda-12.4.0-x64.zip",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip",
    bytes: 735_571_214,
    sha256: "34f872ce724ca1ff0a4afca481853e5ee74250f8cb22153e499f953562846039",
    required_free_bytes: 2_400_000_000,
};

const WHISPER_CPU_SPEC: WhisperRuntimeSpec = WhisperRuntimeSpec {
    variant: WhisperRuntimeVariant::Cpu,
    release_tag: "b5907",
    file_name: "whisper-bin-x64.zip",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
    bytes: 9_168_428,
    sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
    required_free_bytes: 80_000_000,
};

/// Returns the cryptographically pinned spec for `variant`.
#[must_use]
pub const fn whisper_runtime_spec(variant: WhisperRuntimeVariant) -> WhisperRuntimeSpec {
    match variant {
        WhisperRuntimeVariant::Cuda => WHISPER_CUDA_SPEC,
        WhisperRuntimeVariant::Cpu => WHISPER_CPU_SPEC,
    }
}

/// Detected local `whisper-cli` availability and backend type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperRuntimeStatus {
    pub found: bool,
    /// `"cuda"` when `ggml-cuda.dll` sits alongside `whisper-cli.exe`, `"cpu"` otherwise.
    pub backend: Option<String>,
    pub exe_path: Option<PathBuf>,
}

fn runtime_install_lock() -> &'static Mutex<bool> {
    static BUSY: OnceLock<Mutex<bool>> = OnceLock::new();
    BUSY.get_or_init(|| Mutex::new(false))
}

struct RuntimeInstallGuard;

impl RuntimeInstallGuard {
    fn acquire() -> Result<Self> {
        let mut busy = runtime_install_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *busy {
            return Err(WhixpiError::Config(
                "whisper.cpp runtime installation already in progress".to_string(),
            ));
        }
        *busy = true;
        Ok(Self)
    }
}

impl Drop for RuntimeInstallGuard {
    fn drop(&mut self) {
        let mut busy = runtime_install_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *busy = false;
    }
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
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

fn ensure_dir_safe(dir: &Path, label: &str) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(WhixpiError::SecurityViolation(format!(
                    "{label} must be a regular directory (not a symlink or reparse point)"
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(WhixpiError::Io(e)),
    }
}

/// Checks whether a filename inside the official `whisper.cpp` archive is explicitly
/// allowlisted for extraction. Rejects all test, server, demo, and unrelated executables.
#[must_use]
pub fn is_allowed_whisper_runtime_filename(name: &str, include_cuda: bool) -> bool {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.contains('\0')
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "whisper-cli.exe" | "whisper.dll" | "ggml.dll" | "ggml-base.dll" | "ggml-cpu.dll"
    ) {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("ggml-cpu-")
        && let Some(arch) = rest.strip_suffix(".dll")
        && !arch.is_empty()
        && arch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return true;
    }
    if include_cuda {
        return matches!(
            lower.as_str(),
            "ggml-cuda.dll"
                | "cudart64_12.dll"
                | "cublas64_12.dll"
                | "cublaslt64_12.dll"
                | "nvrtc64_120_0.dll"
                | "nvrtc-builtins64_124.dll"
                | "nvblas64_12.dll"
        );
    }
    false
}

/// Extracts the safe leaf filename from a ZIP entry path (`Release/whisper-cli.exe` -> `whisper-cli.exe`).
/// Rejects path traversal (`..`), absolute paths, backslashes at root, or control characters.
fn safe_archive_leaf_name(raw_name: &str) -> Option<&str> {
    if raw_name.is_empty()
        || raw_name.ends_with('/')
        || raw_name.ends_with('\\')
        || raw_name.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return None;
    }
    let mut leaf = "";
    for segment in raw_name.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            return None;
        }
        leaf = segment;
    }
    (!leaf.is_empty()).then_some(leaf)
}

fn dir_has_cuda_dll(dir: &Path) -> bool {
    dir.join(CUDA_MARKER_DLL).is_file()
}

/// Detects local `whisper-cli.exe` availability across trusted sibling and managed runtime directories.
/// Defaults to strict mode (`allow_env_override = false`) so `WHIXPI_WHISPER_CLI` is ignored.
#[must_use]
pub fn detect_whisper_runtime_status(
    exe_dir: Option<&Path>,
    models_dir: &Path,
) -> WhisperRuntimeStatus {
    detect_whisper_runtime_status_with_policy(exe_dir, models_dir, false)
}

/// Detects local `whisper-cli.exe` availability with explicit `allow_env_override` policy.
#[must_use]
pub fn detect_whisper_runtime_status_with_policy(
    exe_dir: Option<&Path>,
    models_dir: &Path,
    allow_env_override: bool,
) -> WhisperRuntimeStatus {
    let env_override = if allow_env_override {
        std::env::var_os("WHIXPI_WHISPER_CLI")
    } else {
        None
    };
    detect_whisper_runtime_status_inner(
        exe_dir,
        models_dir,
        allow_env_override,
        env_override.as_deref(),
    )
}

fn detect_whisper_runtime_status_inner(
    exe_dir: Option<&Path>,
    models_dir: &Path,
    allow_env_override: bool,
    env_whisper_cli: Option<&std::ffi::OsStr>,
) -> WhisperRuntimeStatus {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join(WHISPER_CLI_EXE));
        candidates.push(dir.join("bin").join(WHISPER_CLI_EXE));
    }
    candidates.push(
        models_dir
            .join("runtime")
            .join("whisper-cpp")
            .join(WHISPER_CLI_EXE),
    );
    candidates.push(models_dir.join("runtime").join(WHISPER_CLI_EXE));
    if allow_env_override
        && let Some(env_val) = env_whisper_cli
        && !env_val.is_empty()
    {
        candidates.push(PathBuf::from(env_val));
    }

    for exe_path in candidates {
        if exe_path.is_file() {
            let backend = exe_path
                .parent()
                .map(|p| if dir_has_cuda_dll(p) { "cuda" } else { "cpu" })
                .unwrap_or("cpu")
                .to_string();
            return WhisperRuntimeStatus {
                found: true,
                backend: Some(backend),
                exe_path: Some(exe_path),
            };
        }
    }

    WhisperRuntimeStatus {
        found: false,
        backend: None,
        exe_path: None,
    }
}

/// Resolves the preferred writable installation directory for the managed `whisper.cpp` runtime:
/// - In portable mode (or when `<exe_dir>/bin` is writable): `<exe_dir>/bin` so GUI, CLI, and
///   strict-policy MCP (`allow_env_override = false`) all discover it automatically.
/// - Otherwise (e.g. read-only Program Files): `<models_dir>/runtime/whisper-cpp`.
fn resolve_writable_install_dir(
    exe_dir: Option<&Path>,
    models_dir: &Path,
    prefer_exe_bin: bool,
) -> Result<PathBuf> {
    if prefer_exe_bin && let Some(dir) = exe_dir {
        let bin_dir = dir.join("bin");
        if ensure_dir_safe(dir, "executable directory").is_ok()
            && ensure_dir_safe(&bin_dir, "runtime bin directory").is_ok()
            && fs::create_dir_all(&bin_dir).is_ok()
            && ensure_dir_safe(&bin_dir, "runtime bin directory").is_ok()
        {
            let probe = bin_dir.join(".whixpi_write_probe");
            if File::create(&probe).is_ok() {
                let _ = fs::remove_file(&probe);
                return Ok(bin_dir);
            }
        }
    }

    let runtime_parent = models_dir.join("runtime");
    let fallback = runtime_parent.join("whisper-cpp");
    ensure_dir_safe(models_dir, "models directory")?;
    ensure_dir_safe(&runtime_parent, "runtime parent directory")?;
    ensure_dir_safe(&fallback, "runtime directory")?;
    fs::create_dir_all(&fallback)?;
    ensure_dir_safe(&runtime_parent, "runtime parent directory")?;
    ensure_dir_safe(&fallback, "runtime directory")?;
    Ok(fallback)
}

fn verify_runtime_url_host(url: &Url) -> Result<()> {
    if url.scheme() != "https" {
        return Err(WhixpiError::SecurityViolation(
            "runtime download URL must use HTTPS".to_string(),
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(WhixpiError::SecurityViolation(
            "runtime download URL must not contain embedded credentials".to_string(),
        ));
    }
    if url.port().is_some_and(|p| p != 443) {
        return Err(WhixpiError::SecurityViolation(
            "runtime download URL must use standard HTTPS port 443".to_string(),
        ));
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| WhixpiError::SecurityViolation("runtime URL missing host".to_string()))?;
    if !ALLOWED_RUNTIME_HOSTS.contains(&host.as_str()) {
        return Err(WhixpiError::SecurityViolation(format!(
            "runtime download host '{host}' is not in the allowlist"
        )));
    }
    Ok(())
}

fn build_runtime_client() -> Result<Client> {
    let policy = redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects during runtime download");
        }
        if let Err(err) = verify_runtime_url_host(attempt.url()) {
            return attempt.error(err.to_string());
        }
        attempt.follow()
    });

    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .redirect(policy)
        .user_agent(concat!("WHIXPI/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| WhixpiError::Network(e.to_string()))
}

fn extract_allowlisted_zip(
    zip_path: &Path,
    dest_dir: &Path,
    include_cuda: bool,
) -> Result<Vec<PathBuf>> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| WhixpiError::Config(format!("failed to open whisper.cpp archive: {e}")))?;

    let stage_dir = dest_dir.join(".whisper_stage_tmp");
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)?;

    let mut staged_names: Vec<String> = Vec::new();
    let mut total_extracted: u64 = 0;

    let extract_res: Result<()> = (|| {
        for idx in 0..archive.len() {
            let entry = archive.by_index(idx).map_err(|e| {
                WhixpiError::Config(format!("failed to read archive entry {idx}: {e}"))
            })?;
            if entry.is_dir() {
                continue;
            }
            let Ok(raw_name) = entry.name() else {
                continue;
            };
            let Some(leaf) = safe_archive_leaf_name(raw_name.as_ref()).map(str::to_string) else {
                continue;
            };
            if !is_allowed_whisper_runtime_filename(&leaf, include_cuda) {
                continue;
            }
            if entry.size() > MAX_SINGLE_EXTRACTED_FILE_BYTES {
                return Err(WhixpiError::SecurityViolation(format!(
                    "archive entry '{leaf}' exceeds single-file extraction limit"
                )));
            }

            let out_path = stage_dir.join(&leaf);
            let mut out_file = File::create(&out_path)?;
            let mut limited = entry.take(MAX_SINGLE_EXTRACTED_FILE_BYTES.saturating_add(1));
            let mut buf = [0u8; 64 * 1024];
            let mut entry_written: u64 = 0;
            loop {
                let n = limited.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                entry_written = entry_written.saturating_add(n as u64);
                total_extracted = total_extracted.saturating_add(n as u64);
                if entry_written > MAX_SINGLE_EXTRACTED_FILE_BYTES
                    || total_extracted > MAX_TOTAL_EXTRACTED_BYTES
                {
                    return Err(WhixpiError::SecurityViolation(
                        "archive extraction exceeded safety byte ceiling".to_string(),
                    ));
                }
                out_file.write_all(&buf[..n])?;
            }
            out_file.flush()?;
            staged_names.push(leaf);
        }

        if !staged_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("whisper-cli.exe"))
        {
            return Err(WhixpiError::Config(
                "downloaded whisper.cpp archive did not contain whisper-cli.exe".to_string(),
            ));
        }
        Ok(())
    })();

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(err);
    }

    // If switching from CUDA to CPU, remove stale CUDA marker DLLs first.
    if !include_cuda {
        for stale in [
            "ggml-cuda.dll",
            "cudart64_12.dll",
            "cublas64_12.dll",
            "cublasLt64_12.dll",
            "nvrtc64_120_0.dll",
            "nvrtc-builtins64_124.dll",
            "nvblas64_12.dll",
        ] {
            let p = dest_dir.join(stale);
            if p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
    }

    let mut installed_files = Vec::with_capacity(staged_names.len());
    for name in &staged_names {
        let src = stage_dir.join(name);
        let dst = dest_dir.join(name);
        if dst.exists() {
            let _ = fs::remove_file(&dst);
        }
        fs::rename(&src, &dst)?;
        installed_files.push(dst);
    }
    let _ = fs::remove_dir_all(&stage_dir);
    Ok(installed_files)
}

/// Downloads, SHA-256 verifies, and extracts the pinned official `ggml-org/whisper.cpp`
/// Windows runner (`whisper-cli.exe` + allowlisted DLLs), reporting live progress.
pub async fn install_whisper_runtime_with_progress<F>(
    variant: WhisperRuntimeVariant,
    exe_dir: Option<&Path>,
    models_dir: &Path,
    prefer_exe_bin: bool,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress) + Send,
{
    let _guard = RuntimeInstallGuard::acquire()?;
    let spec = whisper_runtime_spec(variant);
    let parsed = Url::parse(spec.url)
        .map_err(|e| WhixpiError::SecurityViolation(format!("invalid runtime URL: {e}")))?;
    verify_runtime_url_host(&parsed)?;

    let install_dir = resolve_writable_install_dir(exe_dir, models_dir, prefer_exe_bin)?;

    let available = fs4::available_space(&install_dir)?;
    if available < spec.required_free_bytes {
        return Err(WhixpiError::InsufficientDiskSpace {
            required_bytes: spec.required_free_bytes,
            available_bytes: available,
        });
    }

    let part_path = install_dir.join(format!("{}.part", spec.file_name));
    if part_path.exists() {
        let _ = fs::remove_file(&part_path);
    }

    on_progress(DownloadProgress::new(
        WHISPER_RUNTIME_MODEL_ID,
        spec.file_name,
        1,
        1,
        0,
        spec.bytes,
        "downloading",
    ));

    let client = build_runtime_client()?;
    let response = client
        .get(spec.url)
        .send()
        .await
        .map_err(|e| WhixpiError::Network(e.to_string()))?;

    if !response.status().is_success() {
        return Err(WhixpiError::Network(format!(
            "HTTP {} while downloading {}",
            response.status().as_u16(),
            spec.file_name
        )));
    }
    verify_runtime_url_host(response.url())?;

    if let Some(content_len) = response.content_length()
        && content_len != spec.bytes
    {
        return Err(WhixpiError::ModelHashMismatch {
            model_id: WHISPER_RUNTIME_MODEL_ID.to_string(),
            expected: format!("bytes={}", spec.bytes),
            actual: format!("bytes={content_len}"),
        });
    }

    let mut file = tokio::fs::File::create(&part_path).await?;
    let mut stream = response.bytes_stream();
    let mut written: u64 = 0;
    let mut last_reported: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(bytes) => bytes,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(WhixpiError::Network(err.to_string()));
            }
        };
        written = written.saturating_add(chunk.len() as u64);
        if written > spec.bytes {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(WhixpiError::ModelHashMismatch {
                model_id: WHISPER_RUNTIME_MODEL_ID.to_string(),
                expected: format!("bytes={}", spec.bytes),
                actual: format!("bytes>{}", spec.bytes),
            });
        }
        if let Err(err) = file.write_all(&chunk).await {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(WhixpiError::Io(err));
        }
        if written.saturating_sub(last_reported) >= PROGRESS_BYTE_STEP || written == spec.bytes {
            last_reported = written;
            on_progress(DownloadProgress::new(
                WHISPER_RUNTIME_MODEL_ID,
                spec.file_name,
                1,
                1,
                written,
                spec.bytes,
                "downloading",
            ));
        }
    }
    file.flush().await?;
    drop(file);

    if written != spec.bytes {
        let _ = fs::remove_file(&part_path);
        return Err(WhixpiError::ModelHashMismatch {
            model_id: WHISPER_RUNTIME_MODEL_ID.to_string(),
            expected: format!("bytes={}", spec.bytes),
            actual: format!("bytes={written}"),
        });
    }

    on_progress(DownloadProgress::new(
        WHISPER_RUNTIME_MODEL_ID,
        spec.file_name,
        1,
        1,
        spec.bytes,
        spec.bytes,
        "verifying_sha256",
    ));

    let verify_path = part_path.clone();
    let expected_sha = spec.sha256.to_string();
    let verify_res =
        tokio::task::spawn_blocking(move || verify_sha256_file(&verify_path, &expected_sha))
            .await
            .map_err(|e| WhixpiError::Platform(format!("SHA-256 verification task failed: {e}")))?;

    if let Err(err) = verify_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    on_progress(DownloadProgress::new(
        WHISPER_RUNTIME_MODEL_ID,
        spec.file_name,
        1,
        1,
        spec.bytes,
        spec.bytes,
        "installing",
    ));

    let extract_zip = part_path.clone();
    let extract_dest = install_dir.clone();
    let include_cuda = variant == WhisperRuntimeVariant::Cuda;
    let extract_res = tokio::task::spawn_blocking(move || {
        extract_allowlisted_zip(&extract_zip, &extract_dest, include_cuda)
    })
    .await
    .map_err(|e| WhixpiError::Platform(format!("runtime extraction task failed: {e}")))?;

    let _ = fs::remove_file(&part_path);
    extract_res?;

    on_progress(DownloadProgress::new(
        WHISPER_RUNTIME_MODEL_ID,
        WHISPER_CLI_EXE,
        1,
        1,
        spec.bytes,
        spec.bytes,
        "completed",
    ));

    Ok(install_dir.join(WHISPER_CLI_EXE))
}

/// Removes managed `whisper.cpp` allowlisted runtime files from `<exe_dir>/bin` and
/// `<models_dir>/runtime/whisper-cpp` without touching unrelated files.
pub fn remove_whisper_runtime(exe_dir: Option<&Path>, models_dir: &Path) -> Result<()> {
    ensure_dir_safe(models_dir, "models directory")?;
    let runtime_parent = models_dir.join("runtime");
    ensure_dir_safe(&runtime_parent, "runtime parent directory")?;

    let mut dirs = Vec::new();
    if let Some(dir) = exe_dir {
        ensure_dir_safe(dir, "executable directory")?;
        let bin_dir = dir.join("bin");
        ensure_dir_safe(&bin_dir, "runtime bin directory")?;
        dirs.push(bin_dir);
    }
    let managed_dir = runtime_parent.join("whisper-cpp");
    ensure_dir_safe(&managed_dir, "runtime directory")?;
    dirs.push(managed_dir);

    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && is_allowed_whisper_runtime_filename(name, true)
                && let Err(err) = fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(WhixpiError::Io(err));
            }
        }
        // Remove directory only if now completely empty.
        let _ = fs::remove_dir(&dir);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_security::is_valid_sha256_hex;

    #[test]
    fn pinned_specs_carry_valid_sha256_and_https_github_urls() {
        for variant in [WhisperRuntimeVariant::Cuda, WhisperRuntimeVariant::Cpu] {
            let spec = whisper_runtime_spec(variant);
            assert!(spec.bytes > 0);
            assert!(is_valid_sha256_hex(spec.sha256));
            let parsed = Url::parse(spec.url);
            assert!(parsed.is_ok());
            if let Ok(u) = parsed {
                assert!(verify_runtime_url_host(&u).is_ok());
            }
        }
    }

    #[test]
    fn allowlist_accepts_only_required_whisper_runtime_files() {
        assert!(is_allowed_whisper_runtime_filename(
            "whisper-cli.exe",
            false
        ));
        assert!(is_allowed_whisper_runtime_filename("whisper.dll", false));
        assert!(is_allowed_whisper_runtime_filename("ggml.dll", false));
        assert!(is_allowed_whisper_runtime_filename("ggml-base.dll", false));
        assert!(is_allowed_whisper_runtime_filename(
            "ggml-cpu-alderlake.dll",
            false
        ));
        assert!(!is_allowed_whisper_runtime_filename("ggml-cuda.dll", false));
        assert!(is_allowed_whisper_runtime_filename("ggml-cuda.dll", true));
        assert!(is_allowed_whisper_runtime_filename(
            "cublasLt64_12.dll",
            true
        ));

        // Reject unrelated binaries, traversal, and scripts.
        for rejected in [
            "wchess.exe",
            "whisper-server.exe",
            "bench.exe",
            "SDL2.dll",
            "llama.dll",
            "../whisper-cli.exe",
            "Release/whisper-cli.exe",
            "ggml-cpu-../evil.dll",
            "install.ps1",
        ] {
            assert!(
                !is_allowed_whisper_runtime_filename(rejected, true),
                "should reject '{rejected}'"
            );
        }
    }

    #[test]
    fn safe_archive_leaf_blocks_traversal_and_extracts_clean_basename() {
        assert_eq!(
            safe_archive_leaf_name("Release/whisper-cli.exe"),
            Some("whisper-cli.exe")
        );
        assert_eq!(safe_archive_leaf_name("whisper.dll"), Some("whisper.dll"));
        assert_eq!(safe_archive_leaf_name("Release/"), None);
        assert_eq!(safe_archive_leaf_name("../whisper-cli.exe"), None);
        assert_eq!(safe_archive_leaf_name("Release/../../evil.dll"), None);
        assert_eq!(safe_archive_leaf_name("C:/Windows/whisper-cli.exe"), None);
    }

    #[test]
    fn extract_allowlisted_zip_filters_unwanted_entries_and_installs_runner()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let zip_path = dir.path().join("mock_whisper.zip");
        let dest = dir.path().join("bin");
        fs::create_dir_all(&dest)?;

        {
            let f = File::create(&zip_path)?;
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("Release/whisper-cli.exe", opts)?;
            zw.write_all(b"fake-cli")?;
            zw.start_file("Release/whisper.dll", opts)?;
            zw.write_all(b"fake-whisper-dll")?;
            zw.start_file("Release/wchess.exe", opts)?;
            zw.write_all(b"should-not-extract")?;
            zw.start_file("Release/ggml-cuda.dll", opts)?;
            zw.write_all(b"cuda-dll")?;
            zw.finish()?;
        }

        // CPU mode must skip ggml-cuda.dll and wchess.exe.
        extract_allowlisted_zip(&zip_path, &dest, false)?;
        assert!(dest.join("whisper-cli.exe").is_file());
        assert!(dest.join("whisper.dll").is_file());
        assert!(!dest.join("wchess.exe").is_file());
        assert!(!dest.join("ggml-cuda.dll").is_file());

        #[cfg(windows)]
        {
            let status = detect_whisper_runtime_status(Some(dir.path()), dir.path());
            assert!(status.found);
            assert_eq!(status.backend.as_deref(), Some("cpu"));
        }

        // CUDA mode extracts ggml-cuda.dll as well.
        extract_allowlisted_zip(&zip_path, &dest, true)?;
        assert!(dest.join("ggml-cuda.dll").is_file());
        #[cfg(windows)]
        {
            let status_cuda = detect_whisper_runtime_status(Some(dir.path()), dir.path());
            assert!(status_cuda.found);
            assert_eq!(status_cuda.backend.as_deref(), Some("cuda"));
        }

        remove_whisper_runtime(Some(dir.path()), dir.path())?;
        assert!(!dest.join("whisper-cli.exe").exists());
        Ok(())
    }

    #[test]
    fn strict_whisper_runtime_detection_ignores_env_override()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let exe_dir = dir.path().join("exe");
        let models_dir = dir.path().join("models");
        let fake_env_cli = dir.path().join("env_whisper.exe");
        fs::create_dir_all(&exe_dir)?;
        fs::create_dir_all(&models_dir)?;
        fs::write(&fake_env_cli, b"fake-env-cli")?;

        let strict = detect_whisper_runtime_status_inner(
            Some(&exe_dir),
            &models_dir,
            false,
            Some(fake_env_cli.as_os_str()),
        );
        assert!(!strict.found);

        let allowed = detect_whisper_runtime_status_inner(
            Some(&exe_dir),
            &models_dir,
            true,
            Some(fake_env_cli.as_os_str()),
        );
        assert!(allowed.found);
        assert_eq!(allowed.exe_path.as_deref(), Some(fake_env_cli.as_path()));
        Ok(())
    }
}
