use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Client, redirect};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use whixpi_core::{Result, WhixpiError};
use whixpi_security::{
    is_reserved_windows_name, verify_download_url, verify_redirect_url, verify_sha256_file,
};

use crate::catalog::{
    LicenseBadge, ModelCatalogEntry, ModelFileSpec, ModelStatus, builtin_catalog,
};

const MAX_REDIRECT_HOPS: usize = 5;
const CONNECT_TIMEOUT_SECS: u64 = 15;
const DOWNLOAD_TIMEOUT_SECS: u64 = 3600;
const PROGRESS_BYTE_STEP: u64 = 256 * 1024;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn active_downloads() -> &'static Mutex<HashSet<String>> {
    static ACTIVE: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashSet::new()))
}

struct DownloadGuard {
    model_id: String,
}

impl DownloadGuard {
    fn acquire(model_id: &str) -> Result<Self> {
        let mut set = active_downloads()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !set.insert(model_id.to_string()) {
            return Err(WhixpiError::Config(
                "model download already in progress".to_string(),
            ));
        }
        Ok(Self {
            model_id: model_id.to_string(),
        })
    }
}

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        let mut set = active_downloads()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        set.remove(&self.model_id);
    }
}

fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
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

fn ensure_dir_not_symlink_or_reparse(path: &Path, label: &str) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(WhixpiError::SecurityViolation(format!(
                    "{label} path must be a regular directory (not a symlink or reparse point)"
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(WhixpiError::Io(e)),
    }
}

/// Progress snapshot emitted by [`ModelManager::download_model_with_progress`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub model_id: String,
    pub file_name: String,
    /// 1-based index of the file currently being processed.
    pub file_index: usize,
    pub file_count: usize,
    /// Cumulative bytes downloaded/verified across the model, clamped to `total_bytes`.
    pub downloaded_bytes: u64,
    /// Total expected bytes across all files in the model manifest.
    pub total_bytes: u64,
    /// Completion percentage clamped to `0..=100`.
    pub percent: u8,
    /// Stage: `"downloading"`, `"verifying_sha256"`, `"installing"`, or `"completed"`.
    pub stage: String,
}

impl DownloadProgress {
    #[must_use]
    pub fn new(
        model_id: impl Into<String>,
        file_name: impl Into<String>,
        file_index: usize,
        file_count: usize,
        downloaded_bytes: u64,
        total_bytes: u64,
        stage: impl Into<String>,
    ) -> Self {
        let clamped_bytes = downloaded_bytes.min(total_bytes);
        let stage_str = stage.into();
        let percent = if stage_str == "completed" {
            100
        } else {
            compute_percent(clamped_bytes, total_bytes)
        };
        Self {
            model_id: model_id.into(),
            file_name: file_name.into(),
            file_index,
            file_count,
            downloaded_bytes: clamped_bytes,
            total_bytes,
            percent,
            stage: stage_str,
        }
    }
}

/// Manages model status inspection, license gating, fail-closed HTTPS downloads,
/// SHA-256 verification, and removal inside `models_dir`.
pub struct ModelManager {
    models_dir: PathBuf,
    hf_endpoint_override: Option<String>,
    catalog: Vec<ModelCatalogEntry>,
}

impl ModelManager {
    /// Creates a manager backed by the built-in catalog (`builtin_catalog()`).
    #[must_use]
    pub fn new(models_dir: PathBuf, hf_endpoint_override: Option<String>) -> Self {
        Self {
            models_dir,
            hf_endpoint_override,
            catalog: builtin_catalog(),
        }
    }

    /// Creates a manager with a custom catalog (useful for tests or verified overrides).
    #[must_use]
    pub fn with_catalog(
        models_dir: PathBuf,
        hf_endpoint_override: Option<String>,
        catalog: Vec<ModelCatalogEntry>,
    ) -> Self {
        Self {
            models_dir,
            hf_endpoint_override,
            catalog,
        }
    }

    /// Lists installation and verification status for every catalog entry.
    #[must_use]
    pub fn list_status(&self) -> Vec<ModelStatus> {
        self.catalog
            .iter()
            .map(|entry| {
                let installed = self.is_entry_installed(entry);
                let verified = if installed && entry.is_pinned() {
                    self.verify_model(&entry.id).unwrap_or(false)
                } else {
                    false
                };
                ModelStatus {
                    id: entry.id.clone(),
                    display_name: entry.display_name.clone(),
                    kind: entry.kind.clone(),
                    license_id: entry.license_id.clone(),
                    badge: entry.badge,
                    installed,
                    verified,
                    pinned: entry.is_pinned(),
                    total_bytes: entry.total_bytes(),
                }
            })
            .collect()
    }

    /// Verifies that all files for `model_id` exist, carry real pinned hashes,
    /// match expected byte lengths, and pass constant-time SHA-256 verification.
    pub fn verify_model(&self, model_id: &str) -> Result<bool> {
        let entry = self.find_entry(model_id)?;
        let model_dir = self.model_dir_for(entry)?;

        if !entry.is_pinned() {
            return Ok(false);
        }

        for spec in &entry.files {
            let file_path = safe_join_relative(&model_dir, &spec.relative_path)?;
            let meta = match std::fs::symlink_metadata(&file_path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(WhixpiError::Io(e)),
            };
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != spec.bytes {
                return Ok(false);
            }
            match verify_sha256_file(&file_path, &spec.sha256) {
                Ok(_) => {}
                Err(WhixpiError::ModelHashMismatch { .. }) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }

    /// Removes the local directory for a known catalog model (idempotent if not installed).
    pub fn remove_model(&self, model_id: &str) -> Result<()> {
        let entry = self.find_entry(model_id)?;
        let model_dir = self.model_dir_for(entry)?;
        let meta = match std::fs::symlink_metadata(&model_dir) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(WhixpiError::Io(e)),
        };
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(WhixpiError::SecurityViolation(
                "model directory path is not a regular directory".to_string(),
            ));
        }
        std::fs::remove_dir_all(&model_dir)?;
        Ok(())
    }

    /// Downloads, verifies, and atomically installs `model_id` into `models_dir/<model_id>`.
    ///
    /// Enforces:
    /// 1. Explicit `accept_license_id` matching `entry.license_id` for `LicenseBadge::Yellow`.
    /// 2. Fail-closed rejection of placeholder / unpinned catalog entries.
    /// 3. URL allowlist + HTTPS + 40-char commit SHA + passive extension checks.
    /// 4. `fs4::available_space` check requiring `total_bytes * 2` free disk space.
    /// 5. Custom redirect policy (max 5 hops, HTTPS + allowlisted host per hop).
    /// 6. Streaming `<file>.part` write capped strictly at `spec.bytes`.
    /// 7. Post-download SHA-256 verification (`.part` deleted on mismatch) + atomic rename.
    pub async fn download_model(
        &self,
        model_id: &str,
        accept_license_id: Option<&str>,
    ) -> Result<PathBuf> {
        self.download_model_with_progress(model_id, accept_license_id, |_| {})
            .await
    }

    /// Downloads, verifies, and atomically installs `model_id` into `models_dir/<model_id>`,
    /// reporting throttled [`DownloadProgress`] updates to `on_progress`.
    ///
    /// Preserves all security gates enforced by [`Self::download_model`].
    pub async fn download_model_with_progress<F>(
        &self,
        model_id: &str,
        accept_license_id: Option<&str>,
        mut on_progress: F,
    ) -> Result<PathBuf>
    where
        F: FnMut(DownloadProgress) + Send,
    {
        let entry = self.find_entry(model_id)?.clone();

        // 1. Yellow license gate (before any disk or network activity).
        if entry.badge == LicenseBadge::Yellow
            && accept_license_id != Some(entry.license_id.as_str())
        {
            return Err(WhixpiError::ModelLicenseNotAccepted {
                model_id: entry.id.clone(),
                license_id: entry.license_id.clone(),
            });
        }

        // 2. Fail-closed check for unpinned/placeholder catalog entries & safe paths.
        let model_dir = self.model_dir_for(&entry)?;
        if !entry.is_pinned() {
            return Err(WhixpiError::Config(format!(
                "model '{}' is pending live SHA-256/commit pinning and cannot be downloaded",
                entry.id
            )));
        }

        let mut total_bytes = 0u64;
        for spec in &entry.files {
            let _ = safe_join_relative(&model_dir, &spec.relative_path)?;
            verify_download_url(&spec.url, self.hf_endpoint_override.as_deref())?;
            total_bytes = total_bytes
                .checked_add(spec.bytes)
                .ok_or_else(|| WhixpiError::Config("model total byte size overflow".to_string()))?;
        }

        // 2b. Prevent concurrent in-process downloads racing on the same `.part` file.
        let _download_guard = DownloadGuard::acquire(&entry.id)?;

        // 3. Symlink/reparse checks + free disk space gate (`bytes * 2` headroom).
        ensure_dir_not_symlink_or_reparse(&self.models_dir, "models directory")?;
        std::fs::create_dir_all(&self.models_dir)?;
        let required_bytes = total_bytes.saturating_mul(2);
        let available_bytes = fs4::available_space(&self.models_dir)?;
        if available_bytes < required_bytes {
            return Err(WhixpiError::InsufficientDiskSpace {
                required_bytes,
                available_bytes,
            });
        }

        ensure_dir_not_symlink_or_reparse(&model_dir, "model directory")?;
        std::fs::create_dir_all(&model_dir)?;

        // 4. Build hardened HTTPS client with per-hop allowlist redirect policy.
        let client = build_download_client(self.hf_endpoint_override.clone())?;
        let file_count = entry.files.len();
        let mut emitter =
            ProgressEmitter::new(&mut on_progress, &entry.id, file_count, total_bytes);
        let mut completed_bytes = 0u64;

        // 5. Stream, byte-cap, verify SHA-256, and atomically rename each file.
        for (idx, spec) in entry.files.iter().enumerate() {
            let file_index = idx.saturating_add(1);
            download_and_verify_file(
                &client,
                &model_dir,
                &entry.id,
                spec,
                file_index,
                completed_bytes,
                &mut emitter,
            )
            .await?;
            completed_bytes = completed_bytes.saturating_add(spec.bytes);
        }

        if let Some(last_spec) = entry.files.last() {
            emitter.emit(
                &last_spec.relative_path,
                file_count,
                total_bytes,
                "completed",
            );
        }

        Ok(model_dir)
    }

    fn find_entry(&self, model_id: &str) -> Result<&ModelCatalogEntry> {
        self.catalog
            .iter()
            .find(|e| e.id == model_id)
            .ok_or_else(|| WhixpiError::ModelNotFound(model_id.to_string()))
    }

    fn model_dir_for(&self, entry: &ModelCatalogEntry) -> Result<PathBuf> {
        validate_single_component(&entry.id)?;
        Ok(self.models_dir.join(&entry.id))
    }

    fn is_entry_installed(&self, entry: &ModelCatalogEntry) -> bool {
        let Ok(model_dir) = self.model_dir_for(entry) else {
            return false;
        };
        !entry.files.is_empty()
            && entry.files.iter().all(|spec| {
                safe_join_relative(&model_dir, &spec.relative_path)
                    .ok()
                    .and_then(|p| std::fs::symlink_metadata(p).ok())
                    .is_some_and(|m| !m.file_type().is_symlink() && m.is_file())
            })
    }
}

fn build_download_client(hf_endpoint_override: Option<String>) -> Result<Client> {
    let policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        match verify_redirect_url(attempt.url().as_str(), hf_endpoint_override.as_deref()) {
            Ok(()) => attempt.follow(),
            Err(_) => attempt.error("redirect blocked by download allowlist"),
        }
    });

    Client::builder()
        .https_only(true)
        .tls_version_min(reqwest::tls::Version::TLS_1_2)
        .redirect(policy)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .build()
        .map_err(|e| WhixpiError::Network(format!("failed to build HTTP client: {e}")))
}

fn compute_percent(downloaded_bytes: u64, total_bytes: u64) -> u8 {
    if total_bytes == 0 {
        return 0;
    }
    let scaled =
        u128::from(downloaded_bytes.min(total_bytes)).saturating_mul(100) / u128::from(total_bytes);
    u8::try_from(scaled).unwrap_or(100).min(100)
}

struct ProgressEmitter<'a, F> {
    on_progress: &'a mut F,
    model_id: &'a str,
    file_count: usize,
    total_bytes: u64,
    last_stage: Option<&'static str>,
    last_file_index: usize,
    last_bytes: u64,
    last_percent: u8,
}

impl<'a, F> ProgressEmitter<'a, F>
where
    F: FnMut(DownloadProgress) + Send,
{
    fn new(on_progress: &'a mut F, model_id: &'a str, file_count: usize, total_bytes: u64) -> Self {
        Self {
            on_progress,
            model_id,
            file_count,
            total_bytes,
            last_stage: None,
            last_file_index: 0,
            last_bytes: 0,
            last_percent: 0,
        }
    }

    fn emit(
        &mut self,
        file_name: &str,
        file_index: usize,
        downloaded_bytes: u64,
        stage: &'static str,
    ) {
        let clamped_bytes = downloaded_bytes.min(self.total_bytes);
        let progress = DownloadProgress::new(
            self.model_id,
            file_name,
            file_index,
            self.file_count,
            clamped_bytes,
            self.total_bytes,
            stage,
        );
        self.last_stage = Some(stage);
        self.last_file_index = file_index;
        self.last_bytes = clamped_bytes;
        self.last_percent = progress.percent;
        (self.on_progress)(progress);
    }

    fn emit_throttled(
        &mut self,
        file_name: &str,
        file_index: usize,
        downloaded_bytes: u64,
        stage: &'static str,
    ) {
        let clamped_bytes = downloaded_bytes.min(self.total_bytes);
        let percent = if stage == "completed" {
            100
        } else {
            compute_percent(clamped_bytes, self.total_bytes)
        };
        let stage_or_file_changed =
            self.last_stage != Some(stage) || self.last_file_index != file_index;
        let percent_advanced = percent > self.last_percent;
        let bytes_advanced = clamped_bytes.saturating_sub(self.last_bytes) >= PROGRESS_BYTE_STEP;

        if stage_or_file_changed || percent_advanced || bytes_advanced {
            self.emit(file_name, file_index, clamped_bytes, stage);
        }
    }
}

async fn verify_sha256_file_blocking(path: PathBuf, expected_sha256: String) -> Result<String> {
    tokio::task::spawn_blocking(move || verify_sha256_file(&path, &expected_sha256))
        .await
        .map_err(|e| WhixpiError::Platform(format!("SHA-256 verification task failed: {e}")))?
}

async fn download_and_verify_file<F>(
    client: &Client,
    model_dir: &Path,
    model_id: &str,
    spec: &ModelFileSpec,
    file_index: usize,
    base_bytes: u64,
    emitter: &mut ProgressEmitter<'_, F>,
) -> Result<()>
where
    F: FnMut(DownloadProgress) + Send,
{
    let final_path = safe_join_relative(model_dir, &spec.relative_path)?;

    // Skip download when an already-verified file matching exact size and hash exists.
    if final_path.is_file()
        && std::fs::symlink_metadata(&final_path)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.len() == spec.bytes)
        && verify_sha256_file_blocking(final_path.clone(), spec.sha256.clone())
            .await
            .is_ok()
    {
        return Ok(());
    }

    if let Some(parent) = final_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let part_path = part_path_for(&final_path)?;
    let _ = std::fs::remove_file(&part_path);

    emitter.emit_throttled(&spec.relative_path, file_index, base_bytes, "downloading");

    let response = client
        .get(&spec.url)
        .send()
        .await
        .map_err(|e| {
            WhixpiError::Network(format!("download request failed for '{model_id}': {e}"))
        })?
        .error_for_status()
        .map_err(|e| WhixpiError::Network(format!("download HTTP error for '{model_id}': {e}")))?;

    if let Some(content_len) = response.content_length()
        && content_len > spec.bytes
    {
        return Err(WhixpiError::SecurityViolation(format!(
            "remote content length exceeds manifest byte limit for '{model_id}'"
        )));
    }

    let write_res = stream_response_to_part(
        response, &part_path, model_id, spec, file_index, base_bytes, emitter,
    )
    .await;
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }

    let completed_file_bytes = base_bytes.saturating_add(spec.bytes);
    emitter.emit(
        &spec.relative_path,
        file_index,
        completed_file_bytes,
        "verifying_sha256",
    );

    if let Err(err) = verify_sha256_file_blocking(part_path.clone(), spec.sha256.clone()).await {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }

    emitter.emit(
        &spec.relative_path,
        file_index,
        completed_file_bytes,
        "installing",
    );

    // Replace existing unverified destination cleanly on Windows before atomic rename.
    if final_path.exists() {
        std::fs::remove_file(&final_path)?;
    }
    tokio::fs::rename(&part_path, &final_path).await?;
    Ok(())
}

async fn stream_response_to_part<F>(
    response: reqwest::Response,
    part_path: &Path,
    model_id: &str,
    spec: &ModelFileSpec,
    file_index: usize,
    base_bytes: u64,
    emitter: &mut ProgressEmitter<'_, F>,
) -> Result<()>
where
    F: FnMut(DownloadProgress) + Send,
{
    let max_bytes = spec.bytes;
    let mut file = tokio::fs::File::create(part_path).await?;
    let mut stream = response.bytes_stream();
    let mut written: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| {
            WhixpiError::Network(format!("download stream error for '{model_id}': {e}"))
        })?;
        let chunk_len = u64::try_from(chunk.len())
            .map_err(|_| WhixpiError::SecurityViolation("chunk size overflow".to_string()))?;
        let next_written = written.checked_add(chunk_len).ok_or_else(|| {
            WhixpiError::SecurityViolation(format!("download byte count overflow for '{model_id}'"))
        })?;
        if next_written > max_bytes {
            return Err(WhixpiError::SecurityViolation(format!(
                "download stream exceeded manifest byte cap for '{model_id}'"
            )));
        }
        file.write_all(&chunk).await?;
        written = next_written;
        emitter.emit_throttled(
            &spec.relative_path,
            file_index,
            base_bytes.saturating_add(written),
            "downloading",
        );
    }

    file.flush().await?;
    file.sync_all().await?;

    if written != max_bytes {
        return Err(WhixpiError::SecurityViolation(format!(
            "downloaded file size does not match manifest for '{model_id}'"
        )));
    }
    Ok(())
}

fn part_path_for(final_path: &Path) -> Result<PathBuf> {
    let file_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| WhixpiError::InvalidInput("invalid model filename".to_string()))?;
    let mut part = final_path.to_path_buf();
    part.set_file_name(format!("{file_name}.part"));
    Ok(part)
}

fn validate_single_component(raw: &str) -> Result<()> {
    if raw.is_empty()
        || raw == "."
        || raw == ".."
        || raw.contains(['/', '\\', ':', '\0'])
        || is_reserved_windows_name(raw)
    {
        return Err(WhixpiError::SecurityViolation(
            "invalid model identifier path component".to_string(),
        ));
    }
    Ok(())
}

fn safe_join_relative(base: &Path, relative_path: &str) -> Result<PathBuf> {
    if relative_path.is_empty() || relative_path.contains(['\0', ':']) {
        return Err(WhixpiError::SecurityViolation(
            "invalid model relative path".to_string(),
        ));
    }
    let rel = Path::new(relative_path);
    let mut out = base.to_path_buf();
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| {
                    WhixpiError::SecurityViolation("non-UTF-8 model filename".to_string())
                })?;
                if is_reserved_windows_name(s) {
                    return Err(WhixpiError::SecurityViolation(
                        "reserved Windows name in model path".to_string(),
                    ));
                }
                has_normal = true;
                out.push(seg);
            }
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(WhixpiError::SecurityViolation(
                    "traversal or absolute path in model manifest rejected".to_string(),
                ));
            }
        }
    }
    if !has_normal {
        return Err(WhixpiError::SecurityViolation(
            "model relative path is empty".to_string(),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use whixpi_security::compute_sha256_file;

    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    const SAMPLE_SHA40: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn list_status_sets_pinned_flag_for_builtin_catalog() -> TestResult {
        let tmp = TempDir::new()?;
        let mgr = ModelManager::new(tmp.path().to_path_buf(), None);
        let statuses = mgr.list_status();
        assert_eq!(statuses.len(), 6);

        let mut pinned_count = 0usize;
        let mut unpinned_count = 0usize;
        for status in &statuses {
            if status.id == "demucs-v4-mit" {
                assert!(!status.pinned, "demucs-v4-mit must report pinned=false");
                unpinned_count = unpinned_count.saturating_add(1);
            } else {
                assert!(status.pinned, "expected pinned=true for {}", status.id);
                pinned_count = pinned_count.saturating_add(1);
            }
        }
        assert_eq!(unpinned_count, 1);
        assert_eq!(pinned_count, 5);
        Ok(())
    }

    #[test]
    fn download_progress_clamps_bytes_and_percent() {
        assert_eq!(compute_percent(0, 0), 0);
        assert_eq!(compute_percent(0, 100), 0);
        assert_eq!(compute_percent(1, 100), 1);
        assert_eq!(compute_percent(50, 100), 50);
        assert_eq!(compute_percent(150, 100), 100);
        assert_eq!(compute_percent(u64::MAX, u64::MAX), 100);

        let clamped = DownloadProgress::new("m", "a.onnx", 1, 2, 1500, 1000, "downloading");
        assert_eq!(clamped.downloaded_bytes, 1000);
        assert_eq!(clamped.total_bytes, 1000);
        assert_eq!(clamped.percent, 100);
        assert_eq!(clamped.stage, "downloading");

        let done_zero = DownloadProgress::new("m", "a.onnx", 1, 1, 0, 0, "completed");
        assert_eq!(done_zero.percent, 100);
        assert_eq!(done_zero.stage, "completed");
    }

    #[test]
    fn progress_emitter_throttles_and_tracks_transitions() {
        let mut events = Vec::new();
        let total = 100 * 1024 * 1024; // 100 MiB (1% = 1 MiB)
        let one_pct = total / 100;
        {
            let mut cb = |p: DownloadProgress| events.push(p);
            let mut emitter = ProgressEmitter::new(&mut cb, "demo", 2, total);

            // First call emits on initial stage.
            emitter.emit_throttled("f1.bin", 1, 0, "downloading");
            // Small delta (< 256 KiB, still 0%) is throttled.
            emitter.emit_throttled("f1.bin", 1, 100 * 1024, "downloading");
            // >= 256 KiB delta emits even while percent remains 0%.
            emitter.emit_throttled("f1.bin", 1, 256 * 1024, "downloading");
            // Crossing a 1% boundary with < 256 KiB delta still emits.
            emitter.emit_throttled("f1.bin", 1, one_pct - 1024, "downloading");
            emitter.emit_throttled("f1.bin", 1, one_pct, "downloading");
            // File change emits even with identical bytes and percent.
            emitter.emit_throttled("f2.bin", 2, one_pct, "downloading");
            // Stage transitions always emit.
            emitter.emit("f2.bin", 2, total, "verifying_sha256");
            emitter.emit("f2.bin", 2, total, "installing");
            emitter.emit("f2.bin", 2, total, "completed");
        }

        let summary: Vec<(&str, usize, u64, u8, &str)> = events
            .iter()
            .map(|e| {
                (
                    e.file_name.as_str(),
                    e.file_index,
                    e.downloaded_bytes,
                    e.percent,
                    e.stage.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("f1.bin", 1, 0, 0, "downloading"),
                ("f1.bin", 1, 256 * 1024, 0, "downloading"),
                ("f1.bin", 1, one_pct - 1024, 0, "downloading"),
                ("f1.bin", 1, one_pct, 1, "downloading"),
                ("f2.bin", 2, one_pct, 1, "downloading"),
                ("f2.bin", 2, total, 100, "verifying_sha256"),
                ("f2.bin", 2, total, 100, "installing"),
                ("f2.bin", 2, total, 100, "completed"),
            ]
        );
    }

    #[tokio::test]
    async fn download_model_with_progress_rejects_gates_without_emitting() -> TestResult {
        let tmp = TempDir::new()?;
        let mgr = ModelManager::new(tmp.path().to_path_buf(), None);
        let mut events = Vec::new();

        assert!(matches!(
            mgr.download_model_with_progress("missing", None, |p| events.push(p))
                .await,
            Err(WhixpiError::ModelNotFound(_))
        ));
        assert!(matches!(
            mgr.download_model_with_progress("nizarcan-parakeet-tr-en-0.6b", None, |p| {
                events.push(p);
            })
            .await,
            Err(WhixpiError::ModelLicenseNotAccepted { .. })
        ));
        assert!(matches!(
            mgr.download_model_with_progress("demucs-v4-mit", None, |p| events.push(p))
                .await,
            Err(WhixpiError::Config(_))
        ));

        let unpinned_url = vec![ModelCatalogEntry {
            id: "bad-url".to_string(),
            display_name: "Bad URL".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![ModelFileSpec {
                relative_path: "model.onnx".to_string(),
                url: "https://huggingface.co/org/repo/resolve/main/model.onnx".to_string(),
                bytes: 16,
                sha256: "a".repeat(64),
            }],
        }];
        let bad_mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, unpinned_url);
        assert!(matches!(
            bad_mgr
                .download_model_with_progress("bad-url", None, |p| events.push(p))
                .await,
            Err(WhixpiError::SecurityViolation(_))
        ));
        assert!(
            events.is_empty(),
            "rejected downloads must emit zero progress events"
        );
        Ok(())
    }

    #[tokio::test]
    async fn download_model_with_progress_emits_completed_for_verified_local_model() -> TestResult {
        let tmp = TempDir::new()?;
        let model_dir = tmp.path().join("cached-vad");
        std::fs::create_dir_all(&model_dir)?;
        let model_file = model_dir.join("silero_vad.onnx");
        let payload = b"synthetic-verified-model";
        std::fs::write(&model_file, payload)?;
        let digest = compute_sha256_file(&model_file)?;
        let byte_len = u64::try_from(payload.len())?;

        let custom = vec![ModelCatalogEntry {
            id: "cached-vad".to_string(),
            display_name: "Cached VAD".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![ModelFileSpec {
                relative_path: "silero_vad.onnx".to_string(),
                url: format!(
                    "https://huggingface.co/org/demo/resolve/{SAMPLE_SHA40}/silero_vad.onnx"
                ),
                bytes: byte_len,
                sha256: digest,
            }],
        }];

        let mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, custom);
        let mut events = Vec::new();
        let installed_dir = mgr
            .download_model_with_progress("cached-vad", None, |p| events.push(p))
            .await?;
        assert_eq!(installed_dir, model_dir);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].stage, "completed");
        assert_eq!(events[0].percent, 100);
        assert_eq!(events[0].downloaded_bytes, byte_len);
        assert_eq!(events[0].total_bytes, byte_len);
        assert_eq!(events[0].file_index, 1);
        assert_eq!(events[0].file_count, 1);
        Ok(())
    }

    #[tokio::test]
    async fn download_guard_blocks_concurrent_same_model_id() -> TestResult {
        let tmp = TempDir::new()?;
        let model_id = "guard-concurrent-test-model";
        let model_dir = tmp.path().join(model_id);
        std::fs::create_dir_all(&model_dir)?;
        let model_file = model_dir.join("model.onnx");
        let payload = b"guard-model-bytes";
        std::fs::write(&model_file, payload)?;
        let digest = compute_sha256_file(&model_file)?;
        let byte_len = u64::try_from(payload.len())?;

        let custom = vec![ModelCatalogEntry {
            id: model_id.to_string(),
            display_name: "Guard Model".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![ModelFileSpec {
                relative_path: "model.onnx".to_string(),
                url: format!("https://huggingface.co/org/demo/resolve/{SAMPLE_SHA40}/model.onnx"),
                bytes: byte_len,
                sha256: digest,
            }],
        }];
        let mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, custom);

        let guard = DownloadGuard::acquire(model_id)?;
        let err = mgr
            .download_model_with_progress(model_id, None, |_| {})
            .await;
        assert!(
            matches!(err, Err(WhixpiError::Config(ref msg)) if msg == "model download already in progress"),
            "expected concurrent download rejection, got: {err:?}"
        );
        drop(guard);

        let ok = mgr
            .download_model_with_progress(model_id, None, |_| {})
            .await?;
        assert_eq!(ok, model_dir);
        Ok(())
    }

    #[tokio::test]
    async fn remove_and_download_reject_non_directory_and_reparse_model_dir() -> TestResult {
        let tmp = TempDir::new()?;
        let model_id = "symlink-guard-test-model";
        let model_dir = tmp.path().join(model_id);
        std::fs::write(&model_dir, b"not-a-dir")?;

        let custom = vec![ModelCatalogEntry {
            id: model_id.to_string(),
            display_name: "Symlink Test".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![ModelFileSpec {
                relative_path: "model.onnx".to_string(),
                url: format!("https://huggingface.co/org/demo/resolve/{SAMPLE_SHA40}/model.onnx"),
                bytes: 16,
                sha256: "a".repeat(64),
            }],
        }];
        let mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, custom);

        assert!(matches!(
            mgr.remove_model(model_id),
            Err(WhixpiError::SecurityViolation(_))
        ));
        assert!(matches!(
            mgr.download_model_with_progress(model_id, None, |_| {})
                .await,
            Err(WhixpiError::SecurityViolation(_))
        ));

        #[cfg(windows)]
        {
            std::fs::remove_file(&model_dir)?;
            let external = TempDir::new()?;
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&model_dir)
                .arg(external.path())
                .status()?;
            assert!(status.success(), "mklink /J failed: {status}");
            let rm_res = mgr.remove_model(model_id);
            let dl_res = mgr
                .download_model_with_progress(model_id, None, |_| {})
                .await;
            let _ = std::fs::remove_dir(&model_dir);
            assert!(matches!(rm_res, Err(WhixpiError::SecurityViolation(_))));
            assert!(matches!(dl_res, Err(WhixpiError::SecurityViolation(_))));
        }

        #[cfg(unix)]
        {
            std::fs::remove_file(&model_dir)?;
            // Broken symlink must be rejected by symlink_metadata (not treated as missing).
            let missing_target = tmp.path().join("does-not-exist");
            std::os::unix::fs::symlink(&missing_target, &model_dir)?;
            assert!(matches!(
                mgr.remove_model(model_id),
                Err(WhixpiError::SecurityViolation(_))
            ));
            assert!(matches!(
                mgr.download_model_with_progress(model_id, None, |_| {})
                    .await,
                Err(WhixpiError::SecurityViolation(_))
            ));
        }

        Ok(())
    }
}
