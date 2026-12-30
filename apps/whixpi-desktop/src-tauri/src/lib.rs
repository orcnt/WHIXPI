use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;
use uuid::Uuid;

use whixpi_audio::{PreviewWavOptions, extract_preview_wav};
use whixpi_core::{
    AppConfig, ContentMode, DmmDocument, EngineCommand, EngineEvent, GlossaryEntry, HistoryMode,
    OutputFormat, SecurityConfig, TimingOverrides, WordEdit,
};
use whixpi_log::{build_diagnostic_bundle, init_logging, purge_all_logs, sanitize_line};
use whixpi_models::{
    LicenseBadge, ModelManager, ModelStatus, WhisperRuntimeVariant, builtin_catalog,
    detect_whisper_runtime_status, install_whisper_runtime_with_progress,
    remove_whisper_runtime as delete_whisper_runtime_files,
};
use whixpi_platform::{
    AppPaths, ChildJobObject, SystemHardwareInfo, app_data_dirs, atomic_write_with_retry,
    harden_process_startup, load_app_config, load_security_config, query_system_info,
    save_app_config as persist_app_cfg, save_security_config_human_only,
};
use whixpi_security::updater::{
    ALLOW_DOWNGRADES, OFFICIAL_RELEASE_URL_PREFIX, PINNED_RELEASE_PUBKEY, is_release_pubkey_pinned,
};
use whixpi_security::{is_reserved_windows_name, sanitize_output_stem, verify_download_url};

const ENGINE_EVENT_CHANNEL: &str = "whixpi://engine-event";
const MODEL_DOWNLOAD_PROGRESS_CHANNEL: &str = "whixpi://model-download-progress";
const MAX_DMM_JSON_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GLOSSARY_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PREVIEW_AUDIO_BYTES: u64 = 24 * 1024 * 1024;
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const CANONICAL_SKILL_MD: &str = include_str!("../../../../integrations/skill/SKILL.md");
const RECENT_HISTORY_FILE: &str = "recent_history.json";
const RECENT_HISTORY_BAK_FILE: &str = "recent_history.json.bak";
const MAX_RECENT_HISTORY_ENTRIES: usize = 20;
const MAX_RECENT_HISTORY_BYTES: u64 = 1024 * 1024;
const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus",
];
const CANCEL_FORCE_KILL_GRACE_MS: u64 = 1500;
const WHISPER_RUNTIME_DOWNLOAD_KEY: &str = "__whisper_runtime__";
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct ActiveJob {
    stdin: ChildStdin,
    job_object: Option<ChildJobObject>,
    cancel_requested: Arc<AtomicBool>,
}

struct ActiveDownloadGuard {
    set: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl ActiveDownloadGuard {
    fn acquire(set: &Arc<Mutex<HashSet<String>>>, key: &str) -> Result<Self, String> {
        let mut guard = set
            .lock()
            .map_err(|_| "active download registry poisoned".to_string())?;
        if !guard.insert(key.to_string()) {
            return Err(
                "a download or installation for this item is already in progress".to_string(),
            );
        }
        Ok(Self {
            set: Arc::clone(set),
            key: key.to_string(),
        })
    }
}

impl Drop for ActiveDownloadGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.lock() {
            guard.remove(&self.key);
        }
    }
}

struct DesktopState {
    paths: AppPaths,
    active_jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
    active_downloads: Arc<Mutex<HashSet<String>>>,
}

fn ensure_no_active_jobs_or_downloads(
    active_jobs: &Arc<Mutex<HashMap<String, ActiveJob>>>,
    active_downloads: &Arc<Mutex<HashSet<String>>>,
    target_key: &str,
) -> Result<(), String> {
    let has_job = active_jobs
        .lock()
        .map_err(|_| "active job registry poisoned".to_string())?
        .values()
        .next()
        .is_some();
    if has_job {
        return Err(
            "cannot remove models or runtime while a transcription job is running".to_string(),
        );
    }
    let has_download = active_downloads
        .lock()
        .map_err(|_| "active download registry poisoned".to_string())?
        .contains(target_key);
    if has_download {
        return Err("cannot remove while a download or installation is in progress".to_string());
    }
    Ok(())
}

fn cleanup_all_active_jobs(active_jobs: &Arc<Mutex<HashMap<String, ActiveJob>>>) {
    let drained: Vec<(String, ActiveJob)> = active_jobs
        .lock()
        .map(|mut jobs| jobs.drain().collect())
        .unwrap_or_default();
    for (job_id, mut active) in drained {
        active.cancel_requested.store(true, Ordering::Release);
        let cmd = EngineCommand::Cancel { job_id };
        let _ = send_command_to_child(&mut active.stdin, &cmd);
        // Dropping `stdin` and `job_object` terminates the entire child process tree on Windows.
        drop(active.stdin);
        drop(active.job_object);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareDto {
    pub os_version: String,
    pub cpu_cores: usize,
    pub total_ram_mb: u64,
    pub gpu_name: Option<String>,
    pub free_vram_mb: u64,
    pub total_vram_mb: u64,
    pub is_portable_mode: bool,
}

impl From<SystemHardwareInfo> for HardwareDto {
    fn from(info: SystemHardwareInfo) -> Self {
        Self {
            os_version: info.os_version,
            cpu_cores: info.cpu_cores,
            total_ram_mb: info.total_ram_mb,
            gpu_name: info.gpu_name,
            free_vram_mb: info.free_vram_mb.unwrap_or(0),
            total_vram_mb: info.total_vram_mb.unwrap_or(0),
            is_portable_mode: info.is_portable_mode,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStateDto {
    pub app_version: String,
    pub config: AppConfig,
    pub security: SecurityConfig,
    pub hardware: HardwareDto,
    pub portable_mode: bool,
    pub zero_port_ipc: bool,
    pub engine_available: bool,
    pub models_dir: String,
    pub whisper_cli_found: bool,
    pub whisper_cli_backend: Option<String>,
    pub transcribe_cli_found: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelStatusDto {
    pub id: String,
    pub display_name: String,
    pub kind: String,
    pub license_id: String,
    pub badge: String,
    pub installed: bool,
    pub verified: bool,
    pub total_bytes: u64,
    pub pinned: bool,
}

impl From<ModelStatus> for ModelStatusDto {
    fn from(m: ModelStatus) -> Self {
        let badge = match m.badge {
            LicenseBadge::Green => "green",
            LicenseBadge::Yellow => "yellow",
        };
        Self {
            id: m.id,
            display_name: m.display_name,
            kind: m.kind,
            license_id: m.license_id,
            badge: badge.to_string(),
            installed: m.installed,
            verified: m.verified,
            total_bytes: m.total_bytes,
            pinned: m.pinned,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartTranscribeRequest {
    pub input_path: String,
    pub output_dir: Option<String>,
    pub mode: ContentMode,
    pub formats: Vec<OutputFormat>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub timing_overrides: Option<TimingOverrides>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartTranscribeResponse {
    pub job_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReexportRequest {
    pub document: DmmDocument,
    pub edits: Vec<WordEdit>,
    pub formats: Vec<OutputFormat>,
    pub output_dir: String,
    pub stem: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReexportResponse {
    pub written_files: Vec<String>,
    pub applied_edits: usize,
    pub document: DmmDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckDto {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub signed_updates_enabled: bool,
    pub pubkey_pinned: bool,
    pub allow_downgrades: bool,
    pub release_url: String,
    pub note_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewAudioDto {
    pub mime: String,
    pub base64_data: String,
    pub byte_len: usize,
    pub file_name: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub duration_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryImportDto {
    pub file_name: String,
    pub imported_count: usize,
    pub total_count: usize,
    pub config: AppConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentHistoryEntry {
    pub id: String,
    pub file_name: String,
    pub mode: ContentMode,
    pub status: String,
    pub duration_seconds: f64,
    pub word_count: usize,
    pub created_at_utc: String,
    pub output_dir: Option<String>,
}

fn err_str(msg: impl Into<String>) -> String {
    sanitize_line(&msg.into())
}

fn has_unc_or_device_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/') {
        return true;
    }
    if raw.contains(r"\\") {
        return true;
    }
    Path::new(raw).components().any(|c| {
        matches!(
            c,
            Component::Prefix(p) if !matches!(p.kind(), std::path::Prefix::Disk(_))
        )
    })
}

fn is_symlink_or_reparse_meta(meta: &std::fs::Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        meta.file_type().is_symlink()
    }
}

fn is_safe_absolute_local_dir(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    !raw.trim().is_empty()
        && !raw.contains('\0')
        && !has_unc_or_device_prefix(&raw)
        && path.is_absolute()
}

fn resolve_engine_binary_from(
    exe_name: &str,
    current_exe_dir: Option<&Path>,
    cargo_target_dir: Option<&Path>,
    dev_target_dir: Option<&Path>,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    // 1. App-adjacent binary beside the desktop executable.
    if let Some(dir) = current_exe_dir
        && is_safe_absolute_local_dir(dir)
    {
        let sibling = dir.join(exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    // 2. Developer build output directories (only when present on disk).
    for target_root in [cargo_target_dir, dev_target_dir].into_iter().flatten() {
        if !is_safe_absolute_local_dir(target_root) {
            continue;
        }
        for profile in ["release", "debug"] {
            let candidate = target_root.join(profile).join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 3. System PATH fallback (skip empty, relative, NUL, and UNC entries).
    if let Some(path_os) = path_var {
        for dir in std::env::split_paths(path_os) {
            if !is_safe_absolute_local_dir(&dir) {
                continue;
            }
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn resolve_engine_binary() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "whixpi.exe"
    } else {
        "whixpi"
    };
    let current_exe = std::env::current_exe().ok();
    let current_exe_dir = current_exe.as_deref().and_then(Path::parent);
    #[cfg(debug_assertions)]
    let cargo_target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    let cargo_target_dir: Option<PathBuf> = None;
    let dev_target_dir: Option<PathBuf> = None;
    #[cfg(debug_assertions)]
    let path_var: Option<OsString> = std::env::var_os("PATH");
    #[cfg(not(debug_assertions))]
    let path_var: Option<OsString> = None;

    resolve_engine_binary_from(
        exe_name,
        current_exe_dir,
        cargo_target_dir.as_deref(),
        dev_target_dir.as_deref(),
        path_var.as_deref(),
    )
}

fn resolve_effective_models_dir(paths: &AppPaths, cfg: &AppConfig) -> PathBuf {
    cfg.models_dir
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| paths.models_dir.clone())
}

fn build_model_manager(paths: &AppPaths, cfg: &AppConfig) -> ModelManager {
    let models_dir = resolve_effective_models_dir(paths, cfg);
    ModelManager::new(models_dir, cfg.hf_endpoint_override.clone())
}

fn ensure_window_on_screen(window: &WebviewWindow) {
    let Ok(monitors) = window.available_monitors() else {
        return;
    };
    if monitors.is_empty() {
        return;
    }
    let Ok(pos) = window.outer_position() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };

    let center_x = i64::from(pos.x) + i64::from(size.width) / 2;
    let center_y = i64::from(pos.y) + i64::from(size.height) / 2;

    let visible = monitors.iter().any(|m| {
        let mp = m.position();
        let ms = m.size();
        let left = i64::from(mp.x);
        let top = i64::from(mp.y);
        let right = left + i64::from(ms.width);
        let bottom = top + i64::from(ms.height);
        center_x >= left && center_x <= right && center_y >= top && center_y <= bottom
    });

    if !visible {
        let _ = window.center();
    }
}

fn send_command_to_child(stdin: &mut ChildStdin, cmd: &EngineCommand) -> std::io::Result<()> {
    let line = serde_json::to_string(cmd)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    stdin
        .write_all(line.as_bytes())
        .and_then(|()| stdin.write_all(b"\n"))
        .and_then(|()| stdin.flush())
}

fn is_terminal_event_for_job(event: &EngineEvent, job_id: &str) -> bool {
    match event {
        EngineEvent::Completed { job_id: id, .. }
        | EngineEvent::Failed { job_id: id, .. }
        | EngineEvent::Cancelled { job_id: id } => id == job_id,
        EngineEvent::Pong { .. }
        | EngineEvent::Started { .. }
        | EngineEvent::Progress(_)
        | EngineEvent::Warning { .. } => false,
    }
}

fn validate_local_file_path(raw: &str, label: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || has_unc_or_device_prefix(trimmed)
        || has_non_drive_colon(trimmed)
        || has_reserved_windows_name_raw(trimmed)
    {
        return Err(format!(
            "{label} must be a non-empty local path without UNC/device prefix"
        ));
    }
    let path = PathBuf::from(trimmed);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "{label} must not contain parent directory traversal"
        ));
    }
    Ok(path)
}

fn validate_local_absolute_dir_path(raw: &str, label: &str) -> Result<PathBuf, String> {
    let candidate = validate_local_file_path(raw, label)?;
    if !candidate.is_absolute() {
        return Err(format!("{label} must be an absolute local directory"));
    }
    Ok(candidate)
}

fn validate_existing_local_dir(raw: &str) -> Result<PathBuf, String> {
    let candidate = validate_local_absolute_dir_path(raw, "folder path")?;
    let sym_meta = std::fs::symlink_metadata(&candidate).map_err(|e| err_str(e.to_string()))?;
    if is_symlink_or_reparse_meta(&sym_meta) {
        return Err("folder path must not be a symlink or reparse point".to_string());
    }
    let meta = std::fs::metadata(&candidate).map_err(|e| err_str(e.to_string()))?;
    if !meta.is_dir() {
        return Err("path is not an existing directory".to_string());
    }
    let canonical = std::fs::canonicalize(&candidate).map_err(|e| err_str(e.to_string()))?;
    let canon_str = canonical.to_string_lossy();
    let canon_upper = canon_str.to_ascii_uppercase();
    if canon_upper.starts_with(r"\\?\UNC\")
        || canon_upper.starts_with(r"\\UNC\")
        || canon_str.starts_with("//")
    {
        return Err("UNC network directories are not allowed".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(stripped) = canon_str.strip_prefix(r"\\?\") {
            let bytes = stripped.as_bytes();
            if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return Ok(PathBuf::from(stripped));
            }
        }
    }
    Ok(canonical)
}

fn tr_lowercase(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

fn parse_glossary_content(raw: &str) -> Result<Vec<GlossaryEntry>, String> {
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(raw).trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let entries: Vec<GlossaryEntry> = serde_json::from_str(trimmed)
            .map_err(|e| err_str(format!("invalid glossary JSON: {e}")))?;
        return Ok(entries
            .into_iter()
            .filter(|e| !e.wrong.trim().is_empty() && !e.correct.trim().is_empty())
            .collect());
    }
    let mut entries = Vec::new();
    for (idx, raw_line) in trimmed.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((wrong, correct)) = line.split_once("->").or_else(|| line.split_once('=')) else {
            return Err(format!(
                "invalid glossary syntax at line {line_no} (expected wrong -> correct or wrong=correct)"
            ));
        };
        let wrong = wrong.trim();
        let correct = correct.trim();
        if wrong.is_empty() || correct.is_empty() {
            return Err(format!(
                "invalid glossary syntax at line {line_no} (empty term or replacement)"
            ));
        }
        entries.push(GlossaryEntry {
            wrong: wrong.to_string(),
            correct: correct.to_string(),
            case_sensitive: false,
            whole_word: true,
        });
    }
    Ok(entries)
}

fn load_glossary_entries_from_path(path: &str) -> Result<(String, Vec<GlossaryEntry>), String> {
    let file_path = validate_local_file_path(path, "glossary_path")?;
    let ext_ok = file_path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("txt") || e.eq_ignore_ascii_case("json"));
    if !ext_ok {
        return Err("glossary_path must have a .txt or .json extension".to_string());
    }
    let sym_meta = std::fs::symlink_metadata(&file_path).map_err(|e| err_str(e.to_string()))?;
    if is_symlink_or_reparse_meta(&sym_meta) || !sym_meta.file_type().is_file() {
        return Err("glossary_path must point to a regular non-symlink file".to_string());
    }
    if sym_meta.len() > MAX_GLOSSARY_BYTES {
        return Err(err_str(format!(
            "glossary file exceeds maximum allowed size ({MAX_GLOSSARY_BYTES} bytes)"
        )));
    }
    let file = std::fs::File::open(&file_path).map_err(|e| err_str(e.to_string()))?;
    let mut bytes = Vec::new();
    file.take(MAX_GLOSSARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| err_str(e.to_string()))?;
    if bytes.len() as u64 > MAX_GLOSSARY_BYTES {
        return Err(err_str(format!(
            "glossary file exceeds maximum allowed size ({MAX_GLOSSARY_BYTES} bytes)"
        )));
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| err_str(e.to_string()))?;
    let entries = parse_glossary_content(text)?;
    let file_name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok((file_name, entries))
}

fn spawn_engine_stdio_process(
    engine_path: &Path,
) -> Result<(Child, Option<ChildJobObject>), String> {
    let mut cmd = Command::new(engine_path);
    cmd.arg("serve-ipc")
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd.spawn().map_err(|e| err_str(e.to_string()))?;
    let job_obj = match ChildJobObject::new() {
        Ok(job) => {
            if let Err(err) = job.assign_process(&child) {
                tracing::warn!(event_code = "job_assign_warn", reason = %err_str(err.to_string()));
                None
            } else {
                Some(job)
            }
        }
        Err(err) => {
            tracing::warn!(event_code = "job_create_warn", reason = %err_str(err.to_string()));
            None
        }
    };
    Ok((child, job_obj))
}

fn current_runtime_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

fn detect_transcribe_cli(exe_dir: Option<&Path>, models_dir: &Path) -> bool {
    #[cfg(target_os = "windows")]
    const EXE_NAME: &str = "transcribe-cli.exe";
    #[cfg(not(target_os = "windows"))]
    const EXE_NAME: &str = "transcribe-cli";

    if let Some(dir) = exe_dir
        && (dir.join(EXE_NAME).is_file() || dir.join("bin").join(EXE_NAME).is_file())
    {
        return true;
    }
    if models_dir.join("runtime").join(EXE_NAME).is_file() {
        return true;
    }
    #[cfg(debug_assertions)]
    {
        if std::env::var_os("WHIXPI_TRANSCRIBE_CLI")
            .filter(|v| !v.is_empty())
            .is_some_and(|v| PathBuf::from(v).is_file())
        {
            return true;
        }
    }
    false
}

#[tauri::command]
fn get_app_state(state: State<'_, DesktopState>) -> Result<AppStateDto, String> {
    let config = load_app_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    let security = load_security_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    let hardware = HardwareDto::from(query_system_info());
    let models_dir_path = resolve_effective_models_dir(&state.paths, &config);
    let exe_dir = current_runtime_exe_dir();
    let whisper_rt = detect_whisper_runtime_status(exe_dir.as_deref(), &models_dir_path);
    let transcribe_cli_found = detect_transcribe_cli(exe_dir.as_deref(), &models_dir_path);
    Ok(AppStateDto {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        config,
        security,
        portable_mode: state.paths.portable,
        zero_port_ipc: true,
        engine_available: resolve_engine_binary().is_some(),
        hardware,
        models_dir: models_dir_path.to_string_lossy().into_owned(),
        whisper_cli_found: whisper_rt.found,
        whisper_cli_backend: whisper_rt.backend,
        transcribe_cli_found,
    })
}

fn validate_and_normalize_app_config(mut config: AppConfig) -> Result<AppConfig, String> {
    if config.default_formats.is_empty() {
        return Err("default_formats must contain at least one output format".to_string());
    }
    if let Some(ref raw) = config.models_dir {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            config.models_dir = None;
        } else {
            validate_local_absolute_dir_path(trimmed, "models_dir")?;
            config.models_dir = Some(trimmed.to_string());
        }
    }
    if let Some(ref raw) = config.output_dir_override {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            config.output_dir_override = None;
        } else {
            validate_local_absolute_dir_path(trimmed, "output_dir_override")?;
            config.output_dir_override = Some(trimmed.to_string());
        }
    }
    if let Some(ref raw) = config.hf_endpoint_override {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            config.hf_endpoint_override = None;
        } else {
            let probe_url = format!(
                "{}/org/repo/resolve/{}/model.onnx",
                trimmed.trim_end_matches('/'),
                "a".repeat(40)
            );
            verify_download_url(&probe_url, Some(trimmed)).map_err(|e| err_str(e.to_string()))?;
            config.hf_endpoint_override = Some(trimmed.to_string());
        }
    }
    if let Some(ref raw) = config.default_model {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            config.default_model = None;
        } else {
            let is_valid_asr = builtin_catalog()
                .iter()
                .any(|entry| entry.id == trimmed && entry.kind == "asr");
            if !is_valid_asr {
                return Err(
                    "default_model must be empty, 'auto', or a valid ASR catalog model ID"
                        .to_string(),
                );
            }
            config.default_model = Some(trimmed.to_string());
        }
    }
    Ok(config)
}

fn validate_security_config_for_save(security: &SecurityConfig) -> Result<(), String> {
    for root in &security.allowed_roots {
        validate_existing_local_dir(root)?;
    }
    if security.mcp_allow_update_apply && !is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY) {
        return Err(
            "mcp_allow_update_apply cannot be enabled until a release public key is pinned"
                .to_string(),
        );
    }
    Ok(())
}

#[tauri::command]
fn save_app_config(state: State<'_, DesktopState>, config: AppConfig) -> Result<AppConfig, String> {
    let validated = validate_and_normalize_app_config(config)?;
    persist_app_cfg(&state.paths, &validated).map_err(|e| err_str(e.to_string()))?;
    if validated.history_mode != HistoryMode::LocalRecent20 {
        remove_recent_history_files(&state.paths)?;
    }
    tracing::info!(event_code = "app_config_saved", mode = %validated.default_mode.as_str());
    Ok(validated)
}

fn format_rfc3339_utc(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let sod = unix_secs % 86_400;
    let hour = sod / 3_600;
    let minute = (sod % 3_600) / 60;
    let second = sod % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC, proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn now_rfc3339_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_rfc3339_utc(secs)
}

fn recent_history_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir.join(RECENT_HISTORY_FILE)
}

fn remove_recent_history_files(paths: &AppPaths) -> Result<(), String> {
    for name in [RECENT_HISTORY_FILE, RECENT_HISTORY_BAK_FILE] {
        let target = paths.config_dir.join(name);
        match std::fs::remove_file(&target) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(err_str(err.to_string())),
        }
    }
    Ok(())
}

fn strip_control_chars_bounded(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

fn sanitize_recent_history_entry(entry: RecentHistoryEntry) -> Result<RecentHistoryEntry, String> {
    let id = strip_control_chars_bounded(&entry.id, 128);
    if id.is_empty() {
        return Err("recent history entry id must not be empty".to_string());
    }
    let basename = entry
        .file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&entry.file_name);
    let file_name = strip_control_chars_bounded(basename, 255);
    if file_name.is_empty() {
        return Err("recent history entry file_name must not be empty".to_string());
    }
    let status = match entry.status.trim().to_ascii_lowercase().as_str() {
        "completed" => "completed".to_string(),
        "failed" => "failed".to_string(),
        "cancelled" => "cancelled".to_string(),
        _ => {
            return Err(
                "recent history entry status must be completed, failed, or cancelled".to_string(),
            );
        }
    };
    let duration_seconds = if entry.duration_seconds.is_finite() && entry.duration_seconds >= 0.0 {
        (entry.duration_seconds * 1000.0).round() / 1000.0
    } else {
        0.0
    };
    let created_at_utc = {
        let cleaned = strip_control_chars_bounded(&entry.created_at_utc, 64);
        if cleaned.is_empty() {
            now_rfc3339_utc()
        } else {
            cleaned
        }
    };
    let output_dir = entry
        .output_dir
        .as_deref()
        .and_then(|raw| validate_output_dir(raw).ok())
        .map(|p| strip_control_chars_bounded(&p.to_string_lossy(), 1024))
        .filter(|s| !s.is_empty());

    Ok(RecentHistoryEntry {
        id,
        file_name,
        mode: entry.mode,
        status,
        duration_seconds,
        word_count: entry.word_count,
        created_at_utc,
        output_dir,
    })
}

fn load_recent_history_at(paths: &AppPaths) -> Result<Vec<RecentHistoryEntry>, String> {
    let cfg = load_app_config(paths).map_err(|e| err_str(e.to_string()))?;
    if cfg.history_mode != HistoryMode::LocalRecent20 {
        remove_recent_history_files(paths)?;
        return Ok(Vec::new());
    }
    let target = recent_history_path(paths);
    let meta = match std::fs::metadata(&target) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err_str(err.to_string())),
    };
    if meta.len() > MAX_RECENT_HISTORY_BYTES {
        return Err("recent_history.json exceeds maximum allowed size".to_string());
    }
    let bytes = std::fs::read(&target).map_err(|e| err_str(e.to_string()))?;
    if bytes.len() as u64 > MAX_RECENT_HISTORY_BYTES {
        return Err("recent_history.json exceeds maximum allowed size".to_string());
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| err_str(e.to_string()))?;
    let parsed: Vec<RecentHistoryEntry> =
        serde_json::from_str(text).map_err(|e| err_str(format!("invalid recent history: {e}")))?;
    let mut sanitized = Vec::with_capacity(parsed.len().min(MAX_RECENT_HISTORY_ENTRIES));
    for item in parsed {
        if let Ok(clean) = sanitize_recent_history_entry(item) {
            sanitized.push(clean);
            if sanitized.len() >= MAX_RECENT_HISTORY_ENTRIES {
                break;
            }
        }
    }
    Ok(sanitized)
}

fn record_recent_history_at(
    paths: &AppPaths,
    entry: RecentHistoryEntry,
) -> Result<Vec<RecentHistoryEntry>, String> {
    let cfg = load_app_config(paths).map_err(|e| err_str(e.to_string()))?;
    if cfg.history_mode != HistoryMode::LocalRecent20 {
        remove_recent_history_files(paths)?;
        return Ok(Vec::new());
    }
    let clean = sanitize_recent_history_entry(entry)?;
    let mut items = load_recent_history_at(paths).unwrap_or_default();
    items.retain(|existing| existing.id != clean.id);
    items.insert(0, clean);
    items.truncate(MAX_RECENT_HISTORY_ENTRIES);
    let payload = serde_json::to_vec_pretty(&items).map_err(|e| err_str(e.to_string()))?;
    atomic_write_with_retry(&recent_history_path(paths), &payload)
        .map_err(|e| err_str(e.to_string()))?;
    Ok(items)
}

fn clear_recent_history_at(paths: &AppPaths) -> Result<(), String> {
    remove_recent_history_files(paths)
}

fn reset_app_config_at(paths: &AppPaths) -> Result<AppConfig, String> {
    let default_cfg = AppConfig::default();
    persist_app_cfg(paths, &default_cfg).map_err(|e| err_str(e.to_string()))?;
    // Default history_mode is SessionRamOnly, so remove disk history while never touching security.toml.
    remove_recent_history_files(paths)?;
    Ok(default_cfg)
}

#[tauri::command]
fn load_recent_history(state: State<'_, DesktopState>) -> Result<Vec<RecentHistoryEntry>, String> {
    load_recent_history_at(&state.paths)
}

#[tauri::command]
fn record_recent_history(
    state: State<'_, DesktopState>,
    entry: RecentHistoryEntry,
) -> Result<Vec<RecentHistoryEntry>, String> {
    record_recent_history_at(&state.paths, entry)
}

#[tauri::command]
fn clear_recent_history(state: State<'_, DesktopState>) -> Result<(), String> {
    clear_recent_history_at(&state.paths)?;
    tracing::info!(event_code = "recent_history_cleared");
    Ok(())
}

/// Resets only `config.toml` to `AppConfig::default()`.
/// Never modifies `security.toml` (MCP permissions and allowed roots stay intact).
#[tauri::command]
fn reset_app_config(state: State<'_, DesktopState>) -> Result<AppConfig, String> {
    let default_cfg = reset_app_config_at(&state.paths)?;
    tracing::info!(event_code = "app_config_reset_to_default");
    Ok(default_cfg)
}

/// Human-UI-only writer for `security.toml`.
/// Enforces the Privilege-Escalation Lock: MCP tools have no path to this command.
#[tauri::command]
fn save_security_config(
    state: State<'_, DesktopState>,
    security: SecurityConfig,
) -> Result<SecurityConfig, String> {
    validate_security_config_for_save(&security)?;
    save_security_config_human_only(&state.paths, &security).map_err(|e| err_str(e.to_string()))?;
    tracing::info!(
        event_code = "security_config_saved_by_human",
        mcp_enabled = security.mcp_enabled,
        roots_count = security.allowed_roots.len()
    );
    Ok(security)
}

#[tauri::command]
async fn list_models(state: State<'_, DesktopState>) -> Result<Vec<ModelStatusDto>, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_app_config(&paths).map_err(|e| err_str(e.to_string()))?;
        let manager = build_model_manager(&paths, &cfg);
        Ok(manager
            .list_status()
            .into_iter()
            .map(ModelStatusDto::from)
            .collect())
    })
    .await
    .map_err(|e| err_str(format!("list_models task failed: {e}")))?
}

#[tauri::command]
async fn verify_model(state: State<'_, DesktopState>, model_id: String) -> Result<bool, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_app_config(&paths).map_err(|e| err_str(e.to_string()))?;
        let manager = build_model_manager(&paths, &cfg);
        manager
            .verify_model(&model_id)
            .map_err(|e| err_str(e.to_string()))
    })
    .await
    .map_err(|e| err_str(format!("verify_model task failed: {e}")))?
}

#[tauri::command]
async fn download_model(
    app: AppHandle,
    state: State<'_, DesktopState>,
    model_id: String,
    accept_license_id: Option<String>,
) -> Result<String, String> {
    let _dl_guard = ActiveDownloadGuard::acquire(&state.active_downloads, &model_id)?;
    let cfg = load_app_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    let manager = build_model_manager(&state.paths, &cfg);
    let path = manager
        .download_model_with_progress(&model_id, accept_license_id.as_deref(), |progress| {
            let _ = app.emit(MODEL_DOWNLOAD_PROGRESS_CHANNEL, &progress);
        })
        .await
        .map_err(|e| err_str(e.to_string()))?;
    tracing::info!(event_code = "model_downloaded", model_id = %sanitize_line(&model_id));
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
async fn remove_model(state: State<'_, DesktopState>, model_id: String) -> Result<(), String> {
    ensure_no_active_jobs_or_downloads(&state.active_jobs, &state.active_downloads, &model_id)?;
    let paths = state.paths.clone();
    let id_for_log = model_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_app_config(&paths).map_err(|e| err_str(e.to_string()))?;
        let manager = build_model_manager(&paths, &cfg);
        manager
            .remove_model(&model_id)
            .map_err(|e| err_str(e.to_string()))
    })
    .await
    .map_err(|e| err_str(format!("remove_model task failed: {e}")))??;
    tracing::info!(event_code = "model_removed", model_id = %sanitize_line(&id_for_log));
    Ok(())
}

/// Human-GUI-only installer for the pinned official `ggml-org/whisper.cpp` runner.
/// Never exposed to MCP tools.
#[tauri::command]
async fn install_whisper_runtime(
    app: AppHandle,
    state: State<'_, DesktopState>,
    variant: Option<String>,
) -> Result<String, String> {
    let _dl_guard =
        ActiveDownloadGuard::acquire(&state.active_downloads, WHISPER_RUNTIME_DOWNLOAD_KEY)?;
    let cfg = load_app_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    let models_dir = resolve_effective_models_dir(&state.paths, &cfg);
    let exe_dir = current_runtime_exe_dir();
    let hw = query_system_info();
    let has_nvidia_gpu = hw
        .gpu_name
        .as_deref()
        .is_some_and(|name| name.to_ascii_lowercase().contains("nvidia"))
        && hw.total_vram_mb.unwrap_or(0) >= 3500;

    let selected = match variant
        .as_deref()
        .map(str::trim)
        .unwrap_or("auto")
        .to_ascii_lowercase()
        .as_str()
    {
        "cuda" => WhisperRuntimeVariant::Cuda,
        "cpu" => WhisperRuntimeVariant::Cpu,
        _ => {
            if has_nvidia_gpu {
                WhisperRuntimeVariant::Cuda
            } else {
                WhisperRuntimeVariant::Cpu
            }
        }
    };

    let installed_path = install_whisper_runtime_with_progress(
        selected,
        exe_dir.as_deref(),
        &models_dir,
        true,
        |progress| {
            let _ = app.emit(MODEL_DOWNLOAD_PROGRESS_CHANNEL, &progress);
        },
    )
    .await
    .map_err(|e| err_str(e.to_string()))?;

    tracing::info!(
        event_code = "whisper_runtime_installed",
        variant = selected.as_str()
    );
    Ok(installed_path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn remove_whisper_runtime(state: State<'_, DesktopState>) -> Result<(), String> {
    ensure_no_active_jobs_or_downloads(
        &state.active_jobs,
        &state.active_downloads,
        WHISPER_RUNTIME_DOWNLOAD_KEY,
    )?;
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_app_config(&paths).map_err(|e| err_str(e.to_string()))?;
        let models_dir = resolve_effective_models_dir(&paths, &cfg);
        let exe_dir = current_runtime_exe_dir();
        delete_whisper_runtime_files(exe_dir.as_deref(), &models_dir)
            .map_err(|e| err_str(e.to_string()))
    })
    .await
    .map_err(|e| err_str(format!("remove_whisper_runtime task failed: {e}")))??;
    tracing::info!(event_code = "whisper_runtime_removed");
    Ok(())
}

#[tauri::command]
async fn get_diagnostic_bundle(state: State<'_, DesktopState>) -> Result<String, String> {
    let paths = state.paths.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cfg = load_app_config(&paths).map_err(|e| err_str(e.to_string()))?;
        let hw = query_system_info();
        let gpu_label = hw.gpu_name.as_deref().unwrap_or("none");
        let hw_summary = format!(
            "os={}, cpu_cores={}, ram_mb={}, gpu={}, vram_mb={}/{}, portable={}",
            hw.os_version,
            hw.cpu_cores,
            hw.total_ram_mb,
            gpu_label,
            hw.free_vram_mb.unwrap_or(0),
            hw.total_vram_mb.unwrap_or(0),
            hw.is_portable_mode
        );

        let manager = build_model_manager(&paths, &cfg);
        let models_summary = manager
            .list_status()
            .into_iter()
            .map(|m| {
                format!(
                    "{}(installed={},verified={},bytes={})",
                    m.id, m.installed, m.verified, m.total_bytes
                )
            })
            .collect::<Vec<_>>()
            .join(", ");

        build_diagnostic_bundle(
            &paths.logs_dir,
            env!("CARGO_PKG_VERSION"),
            &hw_summary,
            &models_summary,
        )
        .map_err(|e| err_str(e.to_string()))
    })
    .await
    .map_err(|e| err_str(format!("get_diagnostic_bundle task failed: {e}")))?
}

#[tauri::command]
fn purge_logs(state: State<'_, DesktopState>) -> Result<usize, String> {
    purge_all_logs(&state.paths.logs_dir).map_err(|e| err_str(e.to_string()))
}

fn strip_known_suffix_ci<'a>(value: &'a str, suffix: &str) -> Option<&'a str> {
    let suffix_len = suffix.len();
    if value.len() >= suffix_len {
        let split = value.len() - suffix_len;
        if value.is_char_boundary(split) && value[split..].eq_ignore_ascii_case(suffix) {
            return Some(&value[..split]);
        }
    }
    None
}

fn strip_veri_suffixes(input: &str) -> &str {
    let mut stem = input;
    loop {
        if let Some(stripped) = strip_known_suffix_ci(stem, "_veri_timing") {
            stem = stripped;
        } else if let Some(stripped) = strip_known_suffix_ci(stem, "_veri") {
            stem = stripped;
        } else {
            return stem;
        }
    }
}

fn normalize_output_stem(raw: &str) -> Result<String, String> {
    let pre_stem = strip_veri_suffixes(raw.trim().trim_end_matches(['.', ' ']));
    let initial = sanitize_output_stem(pre_stem).map_err(|e| err_str(e.to_string()))?;
    let stripped = strip_veri_suffixes(&initial);
    sanitize_output_stem(stripped).map_err(|e| err_str(e.to_string()))
}

fn validate_output_dir(raw: &str) -> Result<PathBuf, String> {
    validate_local_file_path(raw, "output_dir")
}

fn parse_processing_limit(raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = tr_lowercase(trimmed);
    if matches!(
        lower.as_str(),
        "sınırsız" | "sinirsiz" | "unlimited" | "none" | "0"
    ) {
        return Some(0);
    }
    trimmed.parse::<usize>().ok()
}

fn timing_overrides_from_processing(
    processing: &whixpi_core::ProcessingMetadata,
    preset: &whixpi_core::ModePreset,
) -> TimingOverrides {
    // Only pass base_limit when explicitly customized so default single-line (Reels)
    // documents keep the mode preset's 42 CPL ceiling instead of expanding to base_char_limit.
    let base_limit = (processing.base_limit > 0 && processing.base_limit != preset.base_char_limit)
        .then_some(processing.base_limit);
    TimingOverrides {
        bridge_ms: Some(processing.bridge_ms),
        word_bridge_ms: Some(processing.word_bridge_ms),
        base_limit,
        max_lines: parse_processing_limit(&processing.max_lines),
        max_words: parse_processing_limit(&processing.max_words),
    }
}

fn encode_base64(input: &[u8]) -> String {
    let out_len = input.len().div_ceil(3).saturating_mul(4);
    let mut out = String::with_capacity(out_len);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let triple = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        out.push(char::from(BASE64_TABLE[((triple >> 18) & 0x3F) as usize]));
        out.push(char::from(BASE64_TABLE[((triple >> 12) & 0x3F) as usize]));
        out.push(char::from(BASE64_TABLE[((triple >> 6) & 0x3F) as usize]));
        out.push(char::from(BASE64_TABLE[(triple & 0x3F) as usize]));
    }
    match remainder {
        [b0] => {
            let triple = u32::from(*b0) << 16;
            out.push(char::from(BASE64_TABLE[((triple >> 18) & 0x3F) as usize]));
            out.push(char::from(BASE64_TABLE[((triple >> 12) & 0x3F) as usize]));
            out.push('=');
            out.push('=');
        }
        [b0, b1] => {
            let triple = (u32::from(*b0) << 16) | (u32::from(*b1) << 8);
            out.push(char::from(BASE64_TABLE[((triple >> 18) & 0x3F) as usize]));
            out.push(char::from(BASE64_TABLE[((triple >> 12) & 0x3F) as usize]));
            out.push(char::from(BASE64_TABLE[((triple >> 6) & 0x3F) as usize]));
            out.push('=');
        }
        _ => {}
    }
    out
}

fn preview_media_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "wav" => Some("audio/wav"),
        "mp3" => Some("audio/mpeg"),
        "m4a" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "ogg" | "opus" => Some("audio/ogg"),
        "flac" => Some("audio/flac"),
        "webm" => Some("video/webm"),
        "mp4" => Some("video/mp4"),
        "mov" => Some("video/quicktime"),
        "mkv" => Some("video/x-matroska"),
        "avi" => Some("video/x-msvideo"),
        _ => None,
    }
}

fn has_non_drive_colon(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &raw[2..]
    } else {
        raw
    };
    rest.contains(':')
}

fn has_reserved_windows_name_raw(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let tail = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &raw[2..]
    } else {
        raw
    };
    tail.split(['/', '\\'])
        .any(|seg| !seg.is_empty() && is_reserved_windows_name(seg))
}

fn contains_reserved_windows_component(path: &Path) -> bool {
    path.components().any(|comp| match comp {
        Component::Normal(seg) => is_reserved_windows_name(&seg.to_string_lossy()),
        _ => false,
    })
}

fn is_video_preview_container(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "mp4" | "mov" | "mkv" | "avi"
        )
    })
}

fn should_extract_preview_wav(path: &Path, byte_len: u64) -> bool {
    is_video_preview_container(path) || byte_len > MAX_PREVIEW_AUDIO_BYTES
}

fn extract_preview_wav_dto(canonical: &Path, file_name: String) -> Result<PreviewAudioDto, String> {
    let out = extract_preview_wav(canonical, &PreviewWavOptions::default())
        .map_err(|e| format!("AUDIO_PREVIEW_EXTRACT_FAILED: {}", err_str(e.to_string())))?;
    let byte_len = out.wav_bytes.len();
    let base64_data = encode_base64(&out.wav_bytes);
    Ok(PreviewAudioDto {
        mime: "audio/wav".to_string(),
        base64_data,
        byte_len,
        file_name,
        truncated: out.truncated,
        duration_secs: Some(out.duration_secs),
    })
}

fn read_preview_audio_impl(path: &str) -> Result<PreviewAudioDto, String> {
    if path.chars().any(char::is_control) {
        return Err(
            "AUDIO_PATH_REJECTED: control characters are forbidden in preview path".to_string(),
        );
    }
    let trimmed = path.trim();
    if trimmed.is_empty() || has_unc_or_device_prefix(trimmed) || has_non_drive_colon(trimmed) {
        return Err("AUDIO_PATH_REJECTED: invalid or unsafe preview path".to_string());
    }
    if has_reserved_windows_name_raw(trimmed) {
        return Err("AUDIO_PATH_REJECTED: reserved Windows device name is forbidden".to_string());
    }

    let candidate = Path::new(trimmed);
    if candidate
        .components()
        .any(|comp| matches!(comp, Component::ParentDir))
    {
        return Err("AUDIO_PATH_REJECTED: parent directory traversal is forbidden".to_string());
    }

    let Some(expected_mime) = preview_media_mime(candidate) else {
        return Err("AUDIO_PATH_REJECTED: unsupported media file extension".to_string());
    };

    let meta = std::fs::symlink_metadata(candidate)
        .map_err(|e| format!("AUDIO_PATH_REJECTED: {}", err_str(e.to_string())))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(
            "AUDIO_PATH_REJECTED: preview target must be a regular non-symlink file".to_string(),
        );
    }

    let canonical = std::fs::canonicalize(candidate)
        .map_err(|e| format!("AUDIO_PATH_REJECTED: {}", err_str(e.to_string())))?;
    let canon_str = canonical.to_string_lossy();
    let canon_upper = canon_str.to_ascii_uppercase();
    if canon_upper.starts_with(r"\\?\UNC\")
        || canon_upper.starts_with(r"\\UNC\")
        || canon_str.starts_with("//")
    {
        return Err("AUDIO_PATH_REJECTED: network UNC targets are forbidden".to_string());
    }
    if contains_reserved_windows_component(&canonical) {
        return Err("AUDIO_PATH_REJECTED: reserved Windows device name is forbidden".to_string());
    }
    let Some(canon_mime) = preview_media_mime(&canonical) else {
        return Err(
            "AUDIO_PATH_REJECTED: resolved target has unsupported media extension".to_string(),
        );
    };
    if canon_mime != expected_mime {
        return Err("AUDIO_PATH_REJECTED: resolved media extension mismatch".to_string());
    }

    let file_name = candidate
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    // Large audio files (> 24 MiB) and video containers (.mp4/.mov/.mkv) stream a bounded
    // 10 min / 16 kHz mono WAV preview (<= 22 MiB) instead of loading raw container bytes.
    if should_extract_preview_wav(&canonical, meta.len()) {
        return extract_preview_wav_dto(&canonical, file_name);
    }

    let file = std::fs::File::open(&canonical)
        .map_err(|e| format!("AUDIO_PATH_REJECTED: {}", err_str(e.to_string())))?;
    let file_meta = file
        .metadata()
        .map_err(|e| format!("AUDIO_PATH_REJECTED: {}", err_str(e.to_string())))?;
    if !file_meta.is_file() {
        return Err("AUDIO_PATH_REJECTED: target is not a regular file".to_string());
    }
    if file_meta.len() > MAX_PREVIEW_AUDIO_BYTES {
        drop(file);
        return extract_preview_wav_dto(&canonical, file_name);
    }

    let cap = usize::try_from(file_meta.len())
        .unwrap_or(0)
        .min(MAX_PREVIEW_AUDIO_BYTES as usize);
    let mut bytes = Vec::with_capacity(cap);
    file.take(MAX_PREVIEW_AUDIO_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("AUDIO_PATH_REJECTED: {}", err_str(e.to_string())))?;
    if (bytes.len() as u64) > MAX_PREVIEW_AUDIO_BYTES {
        drop(bytes);
        return extract_preview_wav_dto(&canonical, file_name);
    }

    let byte_len = bytes.len();
    let base64_data = encode_base64(&bytes);
    Ok(PreviewAudioDto {
        mime: canon_mime.to_string(),
        base64_data,
        byte_len,
        file_name,
        truncated: false,
        duration_secs: None,
    })
}

#[tauri::command]
async fn read_preview_audio(path: String) -> Result<PreviewAudioDto, String> {
    tauri::async_runtime::spawn_blocking(move || read_preview_audio_impl(&path))
        .await
        .map_err(|e| format!("AUDIO_PREVIEW_TASK_FAILED: {}", err_str(e.to_string())))?
}

#[tauri::command]
fn get_canonical_skill_markdown() -> String {
    CANONICAL_SKILL_MD.to_string()
}

#[tauri::command]
fn export_reedit_document(request: ReexportRequest) -> Result<ReexportResponse, String> {
    let out_dir = validate_output_dir(&request.output_dir)?;
    let safe_stem = normalize_output_stem(&request.stem)?;
    let mut doc = request.document;
    let applied_edits = doc
        .apply_word_edits(&request.edits)
        .map_err(|e| err_str(e.to_string()))?;
    let mode = doc
        .processing
        .content_mode
        .parse::<ContentMode>()
        .unwrap_or(ContentMode::Video);
    let preset = mode.preset();
    let overrides = timing_overrides_from_processing(&doc.processing, &preset);
    let branches =
        whixpi_timing::build_isolated_branches_with_overrides(&doc.words, &[], &preset, &overrides);
    doc.sentences = branches.sentences;
    doc.validate_and_finalize()
        .map_err(|e| err_str(e.to_string()))?;
    let output_stem = out_dir.join(safe_stem);
    let files = whixpi_export::export_all_with_word_srt(
        &doc,
        Some(&branches.word_srt_words),
        &request.formats,
        &output_stem,
    )
    .map_err(|e| err_str(e.to_string()))?;
    let written_files = files
        .into_iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    tracing::info!(event_code = "reexport_completed", applied_edits);
    Ok(ReexportResponse {
        written_files,
        applied_edits,
        document: doc,
    })
}

#[derive(Debug, Deserialize)]
struct LegacyVeriDocument {
    #[serde(default)]
    schema_version: String,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    duration_seconds: Option<f64>,
    #[serde(default)]
    source: Option<whixpi_core::SourceMetadata>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    warnings: Vec<whixpi_core::WarningRecord>,
    #[serde(default)]
    stages: std::collections::BTreeMap<String, whixpi_core::StageRecord>,
    processing: whixpi_core::ProcessingMetadata,
    #[serde(default, alias = "sentences")]
    segments: Vec<whixpi_core::SentenceRecord>,
    words: Vec<whixpi_core::WordRecord>,
    #[serde(default)]
    validation: whixpi_core::ValidationSummary,
}

fn parse_dmm_or_legacy_json(text: &str) -> Result<DmmDocument, String> {
    match serde_json::from_str::<DmmDocument>(text) {
        Ok(doc) => Ok(doc),
        Err(primary_err) => match serde_json::from_str::<LegacyVeriDocument>(text) {
            Ok(legacy) => {
                let source = legacy
                    .source
                    .unwrap_or_else(|| whixpi_core::SourceMetadata {
                        file_name: legacy.file_name.unwrap_or_default(),
                        language: legacy
                            .language
                            .unwrap_or_else(|| legacy.processing.language.clone()),
                        duration_seconds: legacy.duration_seconds,
                    });
                Ok(DmmDocument {
                    schema_version: if legacy.schema_version.is_empty() {
                        whixpi_core::DMM_SCHEMA_VERSION.to_string()
                    } else {
                        legacy.schema_version
                    },
                    source,
                    status: if legacy.status.is_empty() {
                        "success".to_string()
                    } else {
                        legacy.status
                    },
                    warnings: legacy.warnings,
                    stages: legacy.stages,
                    processing: legacy.processing,
                    sentences: legacy.segments,
                    words: legacy.words,
                    validation: legacy.validation,
                })
            }
            Err(_) => Err(err_str(primary_err.to_string())),
        },
    }
}

#[tauri::command]
fn load_dmm_document(path: String) -> Result<DmmDocument, String> {
    let file_path = validate_local_file_path(&path, "path")?;
    let meta = std::fs::metadata(&file_path).map_err(|e| err_str(e.to_string()))?;
    if meta.len() > MAX_DMM_JSON_BYTES {
        return Err(err_str(format!(
            "DMM JSON file exceeds maximum allowed size ({MAX_DMM_JSON_BYTES} bytes)"
        )));
    }
    let bytes = std::fs::read(&file_path).map_err(|e| err_str(e.to_string()))?;
    if bytes.len() as u64 > MAX_DMM_JSON_BYTES {
        return Err(err_str(format!(
            "DMM JSON file exceeds maximum allowed size ({MAX_DMM_JSON_BYTES} bytes)"
        )));
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| err_str(e.to_string()))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut doc = parse_dmm_or_legacy_json(text)?;
    doc.validate_and_finalize()
        .map_err(|e| err_str(e.to_string()))?;
    Ok(doc)
}

#[tauri::command]
fn get_mcp_client_snippet(client: String) -> Result<String, String> {
    let exe_path = resolve_engine_binary()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "whixpi".to_string());

    let mcp_json_value = serde_json::json!({
        "mcpServers": {
            "whixpi": {
                "command": exe_path,
                "args": ["mcp"]
            }
        }
    });

    let snippet = match client.trim().to_ascii_lowercase().as_str() {
        "vscode" => serde_json::json!({
            "servers": {
                "whixpi": {
                    "type": "stdio",
                    "command": exe_path,
                    "args": ["mcp"]
                }
            }
        }),
        "codex" => {
            let escaped = exe_path.replace('\\', "\\\\").replace('"', "\\\"");
            return Ok(format!(
                "[mcp_servers.whixpi]\ncommand = \"{escaped}\"\nargs = [\"mcp\"]\n"
            ));
        }
        "claude_code" | "claude-code" => {
            let mcp_json = serde_json::to_string_pretty(&mcp_json_value)
                .map_err(|e| err_str(e.to_string()))?;
            return Ok(format!(
                "# CLI\nclaude mcp add whixpi -- \"{exe_path}\" mcp\n\n# .mcp.json\n{mcp_json}"
            ));
        }
        // Standard mcpServers JSON: antigravity, claude-desktop, claude_desktop, cursor, gemini-cli, gemini_cli, generic
        _ => mcp_json_value,
    };

    serde_json::to_string_pretty(&snippet).map_err(|e| err_str(e.to_string()))
}

#[tauri::command]
async fn pick_media_file(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Media", MEDIA_EXTENSIONS)
        .pick_file(move |picked| {
            let mapped = picked
                .and_then(|fp| fp.into_path().ok())
                .map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(mapped);
        });
    rx.await
        .map_err(|_| "file picker channel closed".to_string())
}

#[tauri::command]
async fn pick_media_files(app: AppHandle) -> Result<Vec<String>, String> {
    let (tx, rx) = oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Media", MEDIA_EXTENSIONS)
        .pick_files(move |picked| {
            let mapped = picked
                .map(|files| {
                    files
                        .into_iter()
                        .filter_map(|fp| fp.into_path().ok())
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let _ = tx.send(mapped);
        });
    rx.await
        .map_err(|_| "file picker channel closed".to_string())
}

#[tauri::command]
async fn pick_output_dir(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    app.dialog().file().pick_folder(move |picked| {
        let mapped = picked
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().into_owned());
        let _ = tx.send(mapped);
    });
    rx.await
        .map_err(|_| "folder picker channel closed".to_string())
}

#[tauri::command]
async fn pick_glossary_file(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Glossary", &["txt", "json"])
        .pick_file(move |picked| {
            let mapped = picked
                .and_then(|fp| fp.into_path().ok())
                .map(|p| p.to_string_lossy().into_owned());
            let _ = tx.send(mapped);
        });
    rx.await
        .map_err(|_| "glossary picker channel closed".to_string())
}

#[tauri::command]
fn import_glossary_file(
    state: State<'_, DesktopState>,
    path: String,
) -> Result<GlossaryImportDto, String> {
    let (file_name, entries) = load_glossary_entries_from_path(&path)?;
    let imported_count = entries.len();
    let mut cfg = load_app_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    for entry in entries {
        let key = tr_lowercase(&entry.wrong);
        cfg.glossary
            .retain(|existing| tr_lowercase(&existing.wrong) != key);
        cfg.glossary.push(entry);
    }
    persist_app_cfg(&state.paths, &cfg).map_err(|e| err_str(e.to_string()))?;
    let total_count = cfg.glossary.len();
    tracing::info!(
        event_code = "glossary_imported",
        imported_count,
        total_count
    );
    Ok(GlossaryImportDto {
        file_name,
        imported_count,
        total_count,
        config: cfg,
    })
}

#[tauri::command]
fn open_output_folder(app: AppHandle, path: String) -> Result<(), String> {
    let safe_dir = validate_existing_local_dir(&path)?;
    app.opener()
        .open_path(safe_dir.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| err_str(e.to_string()))
}

#[tauri::command]
fn open_models_folder(app: AppHandle, state: State<'_, DesktopState>) -> Result<(), String> {
    let config = load_app_config(&state.paths).map_err(|e| err_str(e.to_string()))?;
    let dir = resolve_effective_models_dir(&state.paths, &config);
    let validated_dir = validate_local_absolute_dir_path(&dir.to_string_lossy(), "models_dir")?;
    std::fs::create_dir_all(&validated_dir).map_err(|e| err_str(e.to_string()))?;
    let safe_dir = validate_existing_local_dir(&validated_dir.to_string_lossy())?;
    app.opener()
        .open_path(safe_dir.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| err_str(e.to_string()))
}

fn normalize_optional_arg(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn build_transcribe_command(
    job_id: String,
    input_path: String,
    output_dir: Option<String>,
    request: StartTranscribeRequest,
) -> EngineCommand {
    EngineCommand::Transcribe {
        job_id,
        input_path,
        output_dir,
        mode: request.mode,
        formats: request.formats,
        language: normalize_optional_arg(request.language),
        model_id: normalize_optional_arg(request.model_id),
        timing_overrides: request.timing_overrides,
    }
}

#[tauri::command]
fn start_transcription(
    app: AppHandle,
    state: State<'_, DesktopState>,
    request: StartTranscribeRequest,
) -> Result<StartTranscribeResponse, String> {
    let input_path = validate_local_file_path(&request.input_path, "input_path")?;
    if !input_path.is_file() {
        return Err("input_path does not point to an existing file".to_string());
    }
    let validated_output_dir = match request.output_dir.as_deref() {
        Some(dir) if !dir.trim().is_empty() => {
            Some(validate_output_dir(dir)?.to_string_lossy().into_owned())
        }
        _ => None,
    };
    if request.formats.is_empty() {
        return Err("at least one output format must be selected".to_string());
    }

    let engine_path =
        resolve_engine_binary().ok_or_else(|| "whixpi engine binary not found".to_string())?;
    let (mut child, job_obj) = spawn_engine_stdio_process(&engine_path)?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "failed to open engine stdin pipe".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "failed to open engine stdout pipe".to_string())?;
    let stderr = child.stderr.take();

    let job_id = Uuid::new_v4().to_string();
    let command = build_transcribe_command(
        job_id.clone(),
        input_path.to_string_lossy().into_owned(),
        validated_output_dir,
        request,
    );
    send_command_to_child(&mut stdin, &command).map_err(|e| err_str(e.to_string()))?;

    let cancel_requested = Arc::new(AtomicBool::new(false));
    {
        let mut jobs = state
            .active_jobs
            .lock()
            .map_err(|_| "active job registry poisoned".to_string())?;
        jobs.insert(
            job_id.clone(),
            ActiveJob {
                stdin,
                job_object: job_obj,
                cancel_requested: Arc::clone(&cancel_requested),
            },
        );
    }

    let jobs_ref = Arc::clone(&state.active_jobs);
    let job_id_for_thread = job_id.clone();

    if let Some(err_stream) = stderr {
        std::thread::spawn(move || {
            let reader = BufReader::new(err_stream);
            for line in reader.lines().map_while(Result::ok) {
                tracing::debug!(event_code = "engine_stderr", detail = %sanitize_line(&line));
            }
        });
    }

    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut saw_terminal = false;
        for line in reader.lines().map_while(Result::ok) {
            match serde_json::from_str::<EngineEvent>(&line) {
                Ok(event) => {
                    let is_terminal = is_terminal_event_for_job(&event, &job_id_for_thread);
                    let _ = app.emit(ENGINE_EVENT_CHANNEL, &event);
                    if is_terminal {
                        saw_terminal = true;
                        break;
                    }
                }
                Err(_) => {
                    tracing::warn!(
                        event_code = "engine_ipc_non_json",
                        detail = %sanitize_line(&line)
                    );
                }
            }
        }

        // Drop child stdin first so `serve-ipc` sees EOF and exits gracefully,
        // while keeping ChildJobObject alive until `wait()` finishes (zero zombies).
        let active_job = jobs_ref
            .lock()
            .ok()
            .and_then(|mut jobs| jobs.remove(&job_id_for_thread));
        let job_object_guard = active_job.and_then(|active| {
            let ActiveJob {
                stdin,
                job_object,
                cancel_requested: _,
            } = active;
            drop(stdin);
            job_object
        });

        let status = child.wait();
        drop(job_object_guard);

        if !saw_terminal {
            if cancel_requested.load(Ordering::Acquire) {
                let cancel_evt = EngineEvent::Cancelled {
                    job_id: job_id_for_thread,
                };
                let _ = app.emit(ENGINE_EVENT_CHANNEL, &cancel_evt);
            } else {
                let (code, error) = match status {
                    Ok(exit_status) if !exit_status.success() => {
                        let c = exit_status.code().unwrap_or(5);
                        (c, format!("engine exited with code {c}"))
                    }
                    Ok(_) => (5, "engine exited without completing job".to_string()),
                    Err(err) => (5, err_str(err.to_string())),
                };
                let fail_evt = EngineEvent::Failed {
                    job_id: job_id_for_thread,
                    exit_code: code,
                    error,
                };
                let _ = app.emit(ENGINE_EVENT_CHANNEL, &fail_evt);
            }
        }
    });

    Ok(StartTranscribeResponse { job_id })
}

#[tauri::command]
fn cancel_transcription(state: State<'_, DesktopState>, job_id: String) -> Result<bool, String> {
    let sent = {
        let mut jobs = state
            .active_jobs
            .lock()
            .map_err(|_| "active job registry poisoned".to_string())?;
        if let Some(active) = jobs.get_mut(&job_id) {
            active.cancel_requested.store(true, Ordering::Release);
            let cmd = EngineCommand::Cancel {
                job_id: job_id.clone(),
            };
            match send_command_to_child(&mut active.stdin, &cmd) {
                Ok(()) => true,
                Err(err) if err.kind() == ErrorKind::BrokenPipe => {
                    jobs.remove(&job_id);
                    false
                }
                Err(err) => return Err(err_str(err.to_string())),
            }
        } else {
            false
        }
    };

    if sent {
        // Give `serve-ipc` a short grace period to stop cleanly, then force-kill the entire
        // job object process tree (including long-running `whisper-cli.exe` / `ffmpeg.exe`).
        let jobs_ref = Arc::clone(&state.active_jobs);
        std::thread::spawn(move || {
            let steps = (CANCEL_FORCE_KILL_GRACE_MS / 100).max(1);
            for _ in 0..steps {
                std::thread::sleep(Duration::from_millis(100));
                let still_active = jobs_ref
                    .lock()
                    .map(|jobs| jobs.contains_key(&job_id))
                    .unwrap_or(false);
                if !still_active {
                    return;
                }
            }
            if let Ok(mut jobs) = jobs_ref.lock()
                && let Some(active) = jobs.remove(&job_id)
            {
                tracing::info!(event_code = "engine_cancel_force_killed");
                drop(active.stdin);
                drop(active.job_object);
            }
        });
    }

    Ok(sent)
}

#[tauri::command]
fn check_for_updates() -> UpdateCheckDto {
    let pubkey_pinned = is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY);
    UpdateCheckDto {
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        latest_version: None,
        signed_updates_enabled: true,
        pubkey_pinned,
        allow_downgrades: ALLOW_DOWNGRADES,
        release_url: OFFICIAL_RELEASE_URL_PREFIX.to_string(),
        note_code: "manual_check_offline_channel".to_string(),
    }
}

pub fn run() -> Result<(), String> {
    harden_process_startup().map_err(|e| e.to_string())?;
    let paths = app_data_dirs().map_err(|e| e.to_string())?;
    let cfg = load_app_config(&paths).unwrap_or_default();
    let _ = init_logging(&paths.logs_dir, cfg.log_level);

    let is_portable = paths.portable;
    let active_jobs_for_exit = Arc::new(Mutex::new(HashMap::new()));
    let desktop_state = DesktopState {
        paths,
        active_jobs: Arc::clone(&active_jobs_for_exit),
        active_downloads: Arc::new(Mutex::new(HashSet::new())),
    };

    let mut builder = tauri::Builder::default()
        .manage(desktop_state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init());

    // Audit 17 #14: register updater only when a release pubkey is pinned.
    if is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY) {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }

    // Audit 17 Possible #11: skip persistent window-state writes in portable mode.
    if !is_portable {
        builder = builder.plugin(tauri_plugin_window_state::Builder::default().build());
    }

    let app = builder
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                ensure_window_on_screen(&window);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            save_app_config,
            reset_app_config,
            save_security_config,
            load_recent_history,
            record_recent_history,
            clear_recent_history,
            list_models,
            verify_model,
            download_model,
            remove_model,
            install_whisper_runtime,
            remove_whisper_runtime,
            get_diagnostic_bundle,
            purge_logs,
            export_reedit_document,
            load_dmm_document,
            read_preview_audio,
            get_canonical_skill_markdown,
            get_mcp_client_snippet,
            pick_media_file,
            pick_media_files,
            pick_output_dir,
            pick_glossary_file,
            import_glossary_file,
            open_output_folder,
            open_models_folder,
            start_transcription,
            cancel_transcription,
            check_for_updates,
        ])
        .build(tauri::generate_context!())
        .map_err(|e| e.to_string())?;

    app.run(move |_app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            cleanup_all_active_jobs(&active_jobs_for_exit);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use whixpi_core::{
        DMM_SCHEMA_VERSION, ProcessingMetadata, SentenceRecord, SourceMetadata, ValidationSummary,
        WordRecord,
    };

    fn sample_doc() -> DmmDocument {
        DmmDocument {
            schema_version: DMM_SCHEMA_VERSION.to_string(),
            source: SourceMetadata {
                file_name: "demo.mp4".to_string(),
                language: "tr".to_string(),
                duration_seconds: Some(2.0),
            },
            status: "success".to_string(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".to_string(),
                model_name: "test".to_string(),
                content_mode: "video".to_string(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".to_string(),
                max_words: "0".to_string(),
                base_limit: 75,
                alignment_engine: "none".to_string(),
                device: "cpu".to_string(),
                cuda_available: false,
                ffmpeg_source: "symphonia_native".to_string(),
                ffmpeg_executable: "symphonia_native".to_string(),
                gpu_name: None,
                compute_type: None,
            },
            sentences: vec![SentenceRecord {
                id: 1,
                text: "Merhaba dünya.".to_string(),
                start: Some(0.1),
                end: Some(1.0),
                speaker: None,
            }],
            words: vec![
                WordRecord::from_raw(1, "Merhaba".to_string(), Some(0.1), Some(0.5), Some(0.95)),
                WordRecord::from_raw(2, "dünya.".to_string(), Some(0.55), Some(1.0), Some(0.92)),
            ],
            validation: ValidationSummary::default(),
        }
    }

    fn temp_test_dir(label: &str) -> Result<PathBuf, String> {
        let dir = std::env::temp_dir().join(format!("whixpi_desktop_{label}_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }

    #[test]
    fn load_dmm_document_accepts_utf8_bom() -> Result<(), String> {
        let dir = temp_test_dir("bom")?;
        let file_path = dir.join("demo_veri_timing.json");
        let mut doc = sample_doc();
        doc.validate_and_finalize().map_err(|e| e.to_string())?;
        let json = serde_json::to_string(&doc).map_err(|e| e.to_string())?;
        let with_bom = format!("\u{FEFF}{json}");
        std::fs::write(&file_path, with_bom.as_bytes()).map_err(|e| e.to_string())?;

        let loaded = load_dmm_document(file_path.to_string_lossy().to_string());
        let _ = std::fs::remove_dir_all(&dir);
        let loaded = loaded?;

        assert_eq!(loaded.schema_version, DMM_SCHEMA_VERSION);
        assert_eq!(loaded.words.len(), 2);
        assert_eq!(loaded.words[0].word, "Merhaba");
        Ok(())
    }

    #[test]
    fn load_dmm_document_accepts_legacy_veri_json() -> Result<(), String> {
        let dir = temp_test_dir("legacy_veri")?;
        let file_path = dir.join("demo_veri.json");
        let doc = sample_doc();
        let legacy = serde_json::json!({
            "schema_version": doc.schema_version,
            "file_name": doc.source.file_name,
            "language": doc.source.language,
            "duration_seconds": doc.source.duration_seconds,
            "status": doc.status,
            "source": doc.source,
            "processing": doc.processing,
            "segments": doc.sentences,
            "words": doc.words,
            "validation": doc.validation,
            "warnings": doc.warnings,
        });
        std::fs::write(
            &file_path,
            serde_json::to_string_pretty(&legacy).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

        let loaded = load_dmm_document(file_path.to_string_lossy().to_string());
        let _ = std::fs::remove_dir_all(&dir);
        let loaded = loaded?;

        assert_eq!(loaded.words.len(), 2);
        assert_eq!(loaded.sentences.len(), 1);
        assert_eq!(loaded.sentences[0].text, "Merhaba dünya.");
        Ok(())
    }

    #[test]
    fn load_dmm_document_rejects_oversized_file() -> Result<(), String> {
        let dir = temp_test_dir("oversize")?;
        let file_path = dir.join("huge_veri_timing.json");
        let file = std::fs::File::create(&file_path).map_err(|e| e.to_string())?;
        file.set_len(MAX_DMM_JSON_BYTES + 1)
            .map_err(|e| e.to_string())?;
        drop(file);

        let res = load_dmm_document(file_path.to_string_lossy().to_string());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
        Ok(())
    }

    #[test]
    fn normalize_output_stem_strips_timing_suffixes_and_preserves_turkish() -> Result<(), String> {
        assert_eq!(normalize_output_stem("demo_veri_timing")?, "demo");
        assert_eq!(
            normalize_output_stem("demo_veri_timing_veri_timing")?,
            "demo"
        );
        assert_eq!(normalize_output_stem("demo_veri")?, "demo");
        assert_eq!(
            normalize_output_stem("türkçe_video_VERI_TIMING")?,
            "türkçe_video"
        );
        assert_eq!(normalize_output_stem("CON_veri_timing")?, "_CON");
        assert!(normalize_output_stem("_veri_timing").is_err());
        Ok(())
    }

    #[test]
    fn export_reedit_prevents_double_suffix_and_rebuilds_sentences() -> Result<(), String> {
        let dir = temp_test_dir("reedit")?;
        let res = export_reedit_document(ReexportRequest {
            document: sample_doc(),
            edits: vec![WordEdit {
                word_id: 1,
                new_word: "Selam".to_string(),
                new_start: None,
                new_end: None,
            }],
            formats: vec![OutputFormat::DmmPackage, OutputFormat::SentenceSrt],
            output_dir: dir.to_string_lossy().to_string(),
            stem: "demo_veri_timing".to_string(),
        });
        let _ = std::fs::remove_dir_all(&dir);
        let res = res?;

        assert_eq!(res.applied_edits, 1);
        assert!(
            res.written_files
                .iter()
                .any(|p| p.ends_with("demo_veri_timing.json"))
        );
        assert!(
            !res.written_files
                .iter()
                .any(|p| p.contains("demo_veri_timing_veri_timing"))
        );
        assert!(
            res.document
                .sentences
                .iter()
                .any(|s| s.text.contains("Selam"))
        );
        assert!(
            !res.document
                .sentences
                .iter()
                .any(|s| s.text.contains("Merhaba"))
        );
        Ok(())
    }

    #[test]
    fn export_reedit_rejects_unc_empty_and_nul_output_dir() {
        for bad_dir in [
            "",
            "   ",
            "C:\\valid\0hidden",
            r"\\server\share\out",
            "//server/share/out",
        ] {
            let res = export_reedit_document(ReexportRequest {
                document: sample_doc(),
                edits: Vec::new(),
                formats: vec![OutputFormat::PlainTxt],
                output_dir: bad_dir.to_string(),
                stem: "demo".to_string(),
            });
            assert!(res.is_err(), "expected error for output_dir={bad_dir:?}");
        }
    }

    #[test]
    fn resolve_engine_binary_follows_strict_precedence() -> Result<(), String> {
        let dir = temp_test_dir("resolve_engine")?;
        let exe_name = "whixpi.exe";
        let app_dir = dir.join("app");
        let cargo_dir = dir.join("cargo");
        let dev_dir = dir.join("dev");
        let path_dir = dir.join("path_bin");

        for d in [
            app_dir.clone(),
            cargo_dir.join("release"),
            cargo_dir.join("debug"),
            dev_dir.join("release"),
            dev_dir.join("debug"),
            path_dir.clone(),
        ] {
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        }

        let path_exe = path_dir.join(exe_name);
        std::fs::write(&path_exe, b"path").map_err(|e| e.to_string())?;
        let path_var = std::env::join_paths([path_dir.clone()]).map_err(|e| e.to_string())?;

        // Fallback to PATH when nothing higher exists.
        assert_eq!(
            resolve_engine_binary_from(
                exe_name,
                Some(&app_dir),
                Some(&cargo_dir),
                Some(&dev_dir),
                Some(path_var.as_os_str()),
            ),
            Some(path_exe)
        );

        // Dev debug beats PATH; dev release beats dev debug.
        let dev_debug = dev_dir.join("debug").join(exe_name);
        std::fs::write(&dev_debug, b"dev_dbg").map_err(|e| e.to_string())?;
        assert_eq!(
            resolve_engine_binary_from(
                exe_name,
                Some(&app_dir),
                Some(&cargo_dir),
                Some(&dev_dir),
                Some(path_var.as_os_str()),
            ),
            Some(dev_debug)
        );

        let dev_release = dev_dir.join("release").join(exe_name);
        std::fs::write(&dev_release, b"dev_rel").map_err(|e| e.to_string())?;
        assert_eq!(
            resolve_engine_binary_from(
                exe_name,
                Some(&app_dir),
                Some(&cargo_dir),
                Some(&dev_dir),
                Some(path_var.as_os_str()),
            ),
            Some(dev_release)
        );

        // CARGO_TARGET_DIR debug beats dev release; CARGO_TARGET_DIR release beats debug.
        let cargo_debug = cargo_dir.join("debug").join(exe_name);
        std::fs::write(&cargo_debug, b"cargo_dbg").map_err(|e| e.to_string())?;
        assert_eq!(
            resolve_engine_binary_from(
                exe_name,
                Some(&app_dir),
                Some(&cargo_dir),
                Some(&dev_dir),
                Some(path_var.as_os_str()),
            ),
            Some(cargo_debug)
        );

        let cargo_release = cargo_dir.join("release").join(exe_name);
        std::fs::write(&cargo_release, b"cargo_rel").map_err(|e| e.to_string())?;
        assert_eq!(
            resolve_engine_binary_from(
                exe_name,
                Some(&app_dir),
                Some(&cargo_dir),
                Some(&dev_dir),
                Some(path_var.as_os_str()),
            ),
            Some(cargo_release)
        );

        // App-adjacent beats everything.
        let app_exe = app_dir.join(exe_name);
        std::fs::write(&app_exe, b"app").map_err(|e| e.to_string())?;
        let found = resolve_engine_binary_from(
            exe_name,
            Some(&app_dir),
            Some(&cargo_dir),
            Some(&dev_dir),
            Some(path_var.as_os_str()),
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, Some(app_exe));
        Ok(())
    }

    #[test]
    fn resolve_engine_binary_skips_unc_and_relative_dirs() {
        let relative = Path::new("relative_target");
        let unc = Path::new(r"\\server\share\whixpi");
        assert!(
            resolve_engine_binary_from("whixpi.exe", Some(relative), Some(unc), None, None)
                .is_none()
        );
        let bad_path = OsString::from(r"\\server\share\bin;relative\bin");
        assert!(
            resolve_engine_binary_from("whixpi.exe", None, None, None, Some(&bad_path)).is_none()
        );
    }

    #[test]
    fn validate_existing_local_dir_security_checks() -> Result<(), String> {
        let dir = temp_test_dir("open_dir")?;
        let file_path = dir.join("not_a_dir.txt");
        std::fs::write(&file_path, b"hello").map_err(|e| e.to_string())?;

        // Valid existing absolute directory succeeds.
        assert!(validate_existing_local_dir(&dir.to_string_lossy()).is_ok());

        // Reject empty, whitespace, NUL, UNC, relative, missing, and regular files.
        let missing = dir.join("does_not_exist");
        let bad_inputs = [
            "".to_string(),
            "   ".to_string(),
            format!("{}\0hidden", dir.to_string_lossy()),
            r"\\server\share\folder".to_string(),
            "//server/share/folder".to_string(),
            "relative/folder".to_string(),
            missing.to_string_lossy().into_owned(),
            file_path.to_string_lossy().into_owned(),
        ];
        for bad in bad_inputs {
            assert!(
                validate_existing_local_dir(&bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn parse_glossary_and_terminal_event_helpers() -> Result<(), String> {
        let txt = "\u{FEFF}# comment\nCloud=Claude\n\nAntropik = Anthropic\nOpus -> Claude Opus\n  hiQ  ->  Haiku  \na=b -> c\n";
        let entries = parse_glossary_content(txt)?;
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].wrong, "Cloud");
        assert_eq!(entries[0].correct, "Claude");
        assert_eq!(entries[1].wrong, "Antropik");
        assert_eq!(entries[1].correct, "Anthropic");
        assert_eq!(entries[2].wrong, "Opus");
        assert_eq!(entries[2].correct, "Claude Opus");
        assert_eq!(entries[3].wrong, "hiQ");
        assert_eq!(entries[3].correct, "Haiku");
        // `->` takes precedence over `=` when both appear on the same line.
        assert_eq!(entries[4].wrong, "a=b");
        assert_eq!(entries[4].correct, "c");

        let json =
            r#"[{"wrong":"hiQ","correct":"Haiku","case_sensitive":false,"whole_word":true}]"#;
        let json_entries = parse_glossary_content(json)?;
        assert_eq!(json_entries.len(), 1);
        assert_eq!(json_entries[0].correct, "Haiku");

        for bad_line in [
            "invalid line without separator",
            "=Dogru",
            "yanlis=",
            "   =   ",
            "-> Dogru",
            "yanlis ->",
            "   ->   ",
        ] {
            assert!(
                parse_glossary_content(bad_line).is_err(),
                "expected rejection for glossary line: {bad_line:?}"
            );
        }

        assert!(is_terminal_event_for_job(
            &EngineEvent::Completed {
                job_id: "j1".to_string(),
                output_files: Vec::new(),
                word_count: 0,
                sentence_count: 0,
                duration_ms: 0,
            },
            "j1"
        ));
        assert!(!is_terminal_event_for_job(
            &EngineEvent::Cancelled {
                job_id: "other".to_string(),
            },
            "j1"
        ));
        assert!(!is_terminal_event_for_job(
            &EngineEvent::Warning {
                job_id: "j1".to_string(),
                code: "W".to_string(),
                message: "m".to_string(),
            },
            "j1"
        ));
        Ok(())
    }

    #[test]
    fn load_glossary_entries_rejects_unc_nul_and_oversized() -> Result<(), String> {
        assert!(load_glossary_entries_from_path(r"\\server\share\g.txt").is_err());
        assert!(load_glossary_entries_from_path("C:\\a\0b.txt").is_err());

        let dir = temp_test_dir("glossary_oversize")?;
        let path = dir.join("big.txt");
        let f = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        f.set_len(MAX_GLOSSARY_BYTES + 1)
            .map_err(|e| e.to_string())?;
        drop(f);
        let res = load_glossary_entries_from_path(&path.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
        Ok(())
    }

    fn test_app_paths(root: &Path) -> AppPaths {
        AppPaths {
            config_dir: root.join("config"),
            models_dir: root.join("models"),
            logs_dir: root.join("logs"),
            cache_dir: root.join("cache"),
            portable: true,
        }
    }

    #[test]
    fn export_reedit_uses_word_srt_branch_without_mutating_dmm_words() -> Result<(), String> {
        let dir = temp_test_dir("reedit_word_srt_branch")?;
        let mut doc = sample_doc();
        // 40 ms gap (< 50 ms video word_bridge_ms) so word_srt_words bridges word 1 end to 0.44 s,
        // while raw DMM JSON keeps word 1 end at 0.40 s.
        doc.words = vec![
            WordRecord::from_raw(1, "Merhaba".to_string(), Some(0.10), Some(0.40), Some(0.95)),
            WordRecord::from_raw(2, "dünya.".to_string(), Some(0.44), Some(0.80), Some(0.92)),
        ];

        let res = export_reedit_document(ReexportRequest {
            document: doc,
            edits: vec![WordEdit {
                word_id: 1,
                new_word: "Selam".to_string(),
                new_start: None,
                new_end: None,
            }],
            formats: vec![OutputFormat::DmmPackage, OutputFormat::WordSrt],
            output_dir: dir.to_string_lossy().to_string(),
            stem: "branch_test".to_string(),
        })?;

        let word_srt_path = res
            .written_files
            .iter()
            .find(|p| p.ends_with("branch_test_kelime.srt"))
            .ok_or_else(|| "missing _kelime.srt output".to_string())?;
        let word_srt_raw = std::fs::read_to_string(word_srt_path).map_err(|e| e.to_string())?;
        let dmm_path = res
            .written_files
            .iter()
            .find(|p| p.ends_with("branch_test_veri_timing.json"))
            .ok_or_else(|| "missing _veri_timing.json output".to_string())?;
        let dmm_raw = std::fs::read_to_string(dmm_path).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&dir);

        assert!(
            word_srt_raw.contains("00:00:00,440"),
            "expected bridged end time 00:00:00,440 in word SRT, got:\n{word_srt_raw}"
        );
        assert!(word_srt_raw.contains("Selam"));
        let parsed: DmmDocument = serde_json::from_str(&dmm_raw).map_err(|e| e.to_string())?;
        assert_eq!(parsed.words[0].end, Some(0.40));
        Ok(())
    }

    #[test]
    fn recent_history_enforces_cap_sanitizes_and_deletes_when_ram_only() -> Result<(), String> {
        let dir = temp_test_dir("recent_history")?;
        let paths = test_app_paths(&dir);

        let cfg_recent = AppConfig {
            history_mode: HistoryMode::LocalRecent20,
            ..AppConfig::default()
        };
        persist_app_cfg(&paths, &cfg_recent).map_err(|e| e.to_string())?;

        for i in 1..=25 {
            let _ = record_recent_history_at(
                &paths,
                RecentHistoryEntry {
                    id: format!("job-{i}"),
                    file_name: format!(r"D:\Gizli\Klasor\kayit_{i}.mp4"),
                    mode: ContentMode::Video,
                    status: "completed".to_string(),
                    duration_seconds: if i == 1 { -5.0 } else { i as f64 + 0.1234 },
                    word_count: i * 10,
                    created_at_utc: String::new(),
                    output_dir: Some(dir.to_string_lossy().into_owned()),
                },
            )?;
        }

        let loaded = load_recent_history_at(&paths)?;
        assert_eq!(loaded.len(), 20);
        assert_eq!(loaded[0].id, "job-25");
        assert_eq!(loaded[0].file_name, "kayit_25.mp4");
        assert_eq!(loaded[0].duration_seconds, 25.123);
        assert!(loaded[0].created_at_utc.ends_with('Z'));
        assert_eq!(loaded[19].id, "job-6");

        // Rejects unknown transcript fields strictly at deserialization boundary.
        let forged = serde_json::json!({
            "id": "bad",
            "file_name": "a.mp4",
            "mode": "video",
            "status": "completed",
            "duration_seconds": 1.0,
            "word_count": 1,
            "created_at_utc": "2026-12-29T06:00:00Z",
            "output_dir": null,
            "transcript": "secret"
        });
        assert!(serde_json::from_value::<RecentHistoryEntry>(forged).is_err());

        // Switching to SessionRamOnly deletes recent_history.json (and .bak) immediately.
        let cfg_ram = AppConfig {
            history_mode: HistoryMode::SessionRamOnly,
            ..AppConfig::default()
        };
        persist_app_cfg(&paths, &cfg_ram).map_err(|e| e.to_string())?;
        assert!(recent_history_path(&paths).exists());
        let after_ram = record_recent_history_at(
            &paths,
            RecentHistoryEntry {
                id: "should-not-persist".to_string(),
                file_name: "secret.mp4".to_string(),
                mode: ContentMode::Video,
                status: "completed".to_string(),
                duration_seconds: 1.0,
                word_count: 5,
                created_at_utc: "2026-12-29T06:00:00Z".to_string(),
                output_dir: None,
            },
        )?;
        assert!(after_ram.is_empty());
        assert!(!recent_history_path(&paths).exists());
        assert!(!paths.config_dir.join(RECENT_HISTORY_BAK_FILE).exists());

        // Re-enable, write, and verify explicit clear_recent_history_at.
        persist_app_cfg(&paths, &cfg_recent).map_err(|e| e.to_string())?;
        let _ = record_recent_history_at(
            &paths,
            RecentHistoryEntry {
                id: "job-clear".to_string(),
                file_name: "x.wav".to_string(),
                mode: ContentMode::Podcast,
                status: "cancelled".to_string(),
                duration_seconds: 0.0,
                word_count: 0,
                created_at_utc: "2026-12-29T06:00:00Z".to_string(),
                output_dir: Some(r"\\server\share\blocked".to_string()),
            },
        )?;
        let cleared_check = load_recent_history_at(&paths)?;
        assert_eq!(cleared_check.len(), 1);
        assert_eq!(cleared_check[0].output_dir, None);
        clear_recent_history_at(&paths)?;
        assert!(!recent_history_path(&paths).exists());

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn reset_app_config_restores_defaults_and_preserves_security_toml() -> Result<(), String> {
        let dir = temp_test_dir("reset_cfg")?;
        let paths = test_app_paths(&dir);

        let custom_cfg = AppConfig {
            ui_language: whixpi_core::UiLanguage::En,
            history_mode: HistoryMode::LocalRecent20,
            output_dir_override: Some(dir.to_string_lossy().into_owned()),
            ..AppConfig::default()
        };
        persist_app_cfg(&paths, &custom_cfg).map_err(|e| e.to_string())?;
        let _ = record_recent_history_at(
            &paths,
            RecentHistoryEntry {
                id: "job-1".to_string(),
                file_name: "demo.mp4".to_string(),
                mode: ContentMode::Video,
                status: "completed".to_string(),
                duration_seconds: 3.0,
                word_count: 10,
                created_at_utc: "2026-12-29T06:00:00Z".to_string(),
                output_dir: None,
            },
        )?;

        let security_cfg = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_config_glossary: true,
            allowed_roots: vec![dir.to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &security_cfg).map_err(|e| e.to_string())?;
        let sec_before = std::fs::read_to_string(paths.config_dir.join("security.toml"))
            .map_err(|e| e.to_string())?;

        let reset = reset_app_config_at(&paths)?;
        let reloaded_cfg = load_app_config(&paths).map_err(|e| e.to_string())?;
        let sec_after = std::fs::read_to_string(paths.config_dir.join("security.toml"))
            .map_err(|e| e.to_string())?;
        let history_exists = recent_history_path(&paths).exists();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(reset, AppConfig::default());
        assert_eq!(reloaded_cfg, AppConfig::default());
        assert_eq!(sec_after, sec_before);
        assert!(!history_exists);
        Ok(())
    }

    #[test]
    fn format_rfc3339_utc_formats_epoch_and_known_date() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
        // 2026-12-29T06:33:37Z
        assert_eq!(format_rfc3339_utc(1_798_526_017), "2026-12-29T06:33:37Z");
    }

    #[test]
    fn load_dmm_document_rejects_unc_empty_and_nul_paths() {
        for bad in [
            "",
            "   ",
            "C:\\valid\\doc\0.json",
            r"\\server\share\doc_veri_timing.json",
            "//server/share/doc_veri_timing.json",
        ] {
            let res = load_dmm_document(bad.to_string());
            assert!(res.is_err(), "expected error for DMM path={bad:?}");
        }
    }

    #[test]
    fn get_mcp_client_snippet_supports_gemini_cli() -> Result<(), String> {
        let raw = get_mcp_client_snippet("gemini-cli".to_string())?;
        let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let args = parsed
            .get("mcpServers")
            .and_then(|s| s.get("whixpi"))
            .and_then(|w| w.get("args"))
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "missing mcpServers.whixpi.args".to_string())?;
        assert_eq!(args.len(), 1);
        assert_eq!(args[0].as_str(), Some("mcp"));
        Ok(())
    }

    #[test]
    fn start_transcribe_request_and_command_preserve_optional_overrides() -> Result<(), String> {
        // Legacy payload without optional fields deserializes cleanly to None.
        let legacy: StartTranscribeRequest = serde_json::from_str(
            r#"{
                "input_path": "demo.mp4",
                "output_dir": null,
                "mode": "video",
                "formats": ["sentence_srt"]
            }"#,
        )
        .map_err(|e| e.to_string())?;
        let legacy_cmd = build_transcribe_command(
            "job-legacy".to_string(),
            "demo.mp4".to_string(),
            None,
            legacy,
        );
        assert!(matches!(
            legacy_cmd,
            EngineCommand::Transcribe {
                language: None,
                model_id: None,
                timing_overrides: None,
                ..
            }
        ));

        // Blank/NUL strings normalize to None; valid overrides pass straight through.
        let req = StartTranscribeRequest {
            input_path: "demo.mp4".to_string(),
            output_dir: Some("out".to_string()),
            mode: ContentMode::Video,
            formats: vec![OutputFormat::DmmPackage, OutputFormat::WordSrt],
            language: Some(" tr ".to_string()),
            model_id: Some("   ".to_string()),
            timing_overrides: Some(TimingOverrides {
                bridge_ms: Some(150),
                word_bridge_ms: Some(80),
                base_limit: Some(24),
                max_lines: Some(1),
                max_words: Some(4),
            }),
        };
        let cmd = build_transcribe_command(
            "job-full".to_string(),
            "demo.mp4".to_string(),
            Some("out".to_string()),
            req,
        );
        match cmd {
            EngineCommand::Transcribe {
                language,
                model_id,
                timing_overrides,
                ..
            } => {
                assert_eq!(language.as_deref(), Some("tr"));
                assert_eq!(model_id, None);
                assert_eq!(
                    timing_overrides,
                    Some(TimingOverrides {
                        bridge_ms: Some(150),
                        word_bridge_ms: Some(80),
                        base_limit: Some(24),
                        max_lines: Some(1),
                        max_words: Some(4),
                    })
                );
            }
            _ => return Err("expected EngineCommand::Transcribe".to_string()),
        }
        Ok(())
    }

    fn decode_base64_for_test(encoded: &str) -> Result<Vec<u8>, String> {
        fn val(b: u8) -> Result<u8, String> {
            match b {
                b'A'..=b'Z' => Ok(b - b'A'),
                b'a'..=b'z' => Ok(b - b'a' + 26),
                b'0'..=b'9' => Ok(b - b'0' + 52),
                b'+' => Ok(62),
                b'/' => Ok(63),
                _ => Err(format!("invalid base64 byte: {b}")),
            }
        }
        let bytes = encoded.as_bytes();
        if !bytes.len().is_multiple_of(4) {
            return Err("base64 length must be a multiple of 4".to_string());
        }
        let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
        let (chunks, _) = bytes.as_chunks::<4>();
        for chunk in chunks {
            let v0 = val(chunk[0])?;
            let v1 = val(chunk[1])?;
            out.push((v0 << 2) | (v1 >> 4));
            if chunk[2] != b'=' {
                let v2 = val(chunk[2])?;
                out.push(((v1 & 0x0F) << 4) | (v2 >> 2));
                if chunk[3] != b'=' {
                    let v3 = val(chunk[3])?;
                    out.push(((v2 & 0x03) << 6) | v3);
                }
            } else if chunk[3] != b'=' {
                return Err("invalid base64 padding".to_string());
            }
        }
        Ok(out)
    }

    #[test]
    fn base64_encoder_matches_rfc4648_and_roundtrips_binary() -> Result<(), String> {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");

        let sample: Vec<u8> = (0u8..=255u8).collect();
        let encoded = encode_base64(&sample);
        assert_eq!(decode_base64_for_test(&encoded)?, sample);
        Ok(())
    }

    #[test]
    fn export_reedit_preserves_reels_and_custom_timing_overrides() -> Result<(), String> {
        let dir = temp_test_dir("reedit_overrides")?;
        let mut reels_doc = sample_doc();
        reels_doc.processing.max_lines = "1".to_string();
        reels_doc.processing.max_words = "0".to_string();
        reels_doc.processing.base_limit = 75;
        reels_doc.words = [
            "Bugün",
            "altyazı",
            "zamanlamasını",
            "kesinlikle",
            "bozmadan",
            "yeniden",
            "dışa",
            "aktaracağız.",
        ]
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let start = 0.1 + (i as f64) * 0.4;
            WordRecord::from_raw(
                (i + 1) as u32,
                (*w).to_string(),
                Some(start),
                Some(start + 0.3),
                Some(0.95),
            )
        })
        .collect();

        let reels_res = export_reedit_document(ReexportRequest {
            document: reels_doc,
            edits: Vec::new(),
            formats: vec![OutputFormat::SentenceSrt],
            output_dir: dir.to_string_lossy().to_string(),
            stem: "reels_keep".to_string(),
        })?;
        assert_eq!(reels_res.document.processing.max_lines, "1");
        assert!(!reels_res.document.sentences.is_empty());
        for s in &reels_res.document.sentences {
            assert!(
                !s.text.contains('\n'),
                "Reels max_lines=1 must stay single-line on re-export, got: {:?}",
                s.text
            );
            assert!(
                s.text.chars().count() <= 42,
                "Default Reels document should retain 42 CPL ceiling, got {} chars: {:?}",
                s.text.chars().count(),
                s.text
            );
        }

        // Parse Sınırsız/Unlimited/0 -> Some(0), plus max_words=3 and bridge_ms=0.
        assert_eq!(parse_processing_limit("Sınırsız"), Some(0));
        assert_eq!(parse_processing_limit("sinirsiz"), Some(0));
        assert_eq!(parse_processing_limit("Unlimited"), Some(0));
        assert_eq!(parse_processing_limit("0"), Some(0));
        assert_eq!(parse_processing_limit("1"), Some(1));
        assert_eq!(parse_processing_limit(""), None);

        let mut capped_doc = sample_doc();
        capped_doc.processing.max_lines = "Sınırsız".to_string();
        capped_doc.processing.max_words = "3".to_string();
        capped_doc.processing.bridge_ms = 0;
        capped_doc.processing.word_bridge_ms = 0;
        capped_doc.processing.base_limit = 30;
        capped_doc.words = vec![
            WordRecord::from_raw(1, "Bir".to_string(), Some(0.10), Some(0.45), Some(0.95)),
            WordRecord::from_raw(2, "iki".to_string(), Some(0.50), Some(0.85), Some(0.95)),
            WordRecord::from_raw(3, "üç".to_string(), Some(0.90), Some(1.25), Some(0.95)),
            WordRecord::from_raw(4, "dört".to_string(), Some(1.37), Some(1.70), Some(0.95)),
            WordRecord::from_raw(5, "beş".to_string(), Some(1.75), Some(2.10), Some(0.95)),
            WordRecord::from_raw(6, "altı".to_string(), Some(2.15), Some(2.50), Some(0.95)),
        ];
        let mut bridged_doc = capped_doc.clone();
        bridged_doc.processing.bridge_ms = 200;
        let capped_res = export_reedit_document(ReexportRequest {
            document: capped_doc,
            edits: Vec::new(),
            formats: vec![OutputFormat::PlainTxt],
            output_dir: dir.to_string_lossy().to_string(),
            stem: "capped_keep".to_string(),
        });
        let bridged_res = export_reedit_document(ReexportRequest {
            document: bridged_doc,
            edits: Vec::new(),
            formats: vec![OutputFormat::PlainTxt],
            output_dir: dir.to_string_lossy().to_string(),
            stem: "bridged_keep".to_string(),
        });
        let _ = std::fs::remove_dir_all(&dir);
        let capped_res = capped_res?;
        let bridged_res = bridged_res?;
        assert!(capped_res.document.sentences.len() >= 2);
        for s in &capped_res.document.sentences {
            assert!(
                s.text.split_whitespace().count() <= 3,
                "max_words=3 must be preserved on re-export: {:?}",
                s.text
            );
        }
        // 120 ms gap (> 84 ms min_gap_ms): bridge_ms=0 leaves 1.25 untouched,
        // while bridge_ms=200 bridges forward to 1.37 - 0.084 = 1.286.
        assert_eq!(capped_res.document.sentences[0].end, Some(1.25));
        assert_eq!(capped_res.document.sentences[1].start, Some(1.37));
        assert_eq!(bridged_res.document.sentences[0].end, Some(1.286));
        Ok(())
    }

    #[test]
    fn read_preview_audio_validates_security_size_and_wav_roundtrip() -> Result<(), String> {
        let dir = temp_test_dir("preview_audio")?;
        let wav_path = dir.join("sample.wav");
        // Minimal valid 44-byte RIFF/WAVE header + 4 zero PCM bytes.
        let mut wav_bytes = b"RIFF0\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x04\x00\x00\x00".to_vec();
        wav_bytes.extend_from_slice(&[0u8, 1u8, 2u8, 3u8]);
        std::fs::write(&wav_path, &wav_bytes).map_err(|e| e.to_string())?;

        let dto = read_preview_audio_impl(&wav_path.to_string_lossy())?;
        assert_eq!(dto.mime, "audio/wav");
        assert_eq!(dto.byte_len, wav_bytes.len());
        assert_eq!(dto.file_name, "sample.wav");
        assert!(!dto.truncated);
        assert_eq!(dto.duration_secs, None);
        assert_eq!(decode_base64_for_test(&dto.base64_data)?, wav_bytes);

        // Backward-compatible deserialization when truncated/duration_secs are omitted.
        let legacy_dto: PreviewAudioDto = serde_json::from_str(
            r#"{"mime":"audio/wav","base64_data":"","byte_len":0,"file_name":"old.wav"}"#,
        )
        .map_err(|e| e.to_string())?;
        assert!(!legacy_dto.truncated);
        assert_eq!(legacy_dto.duration_secs, None);

        // Smart 2-path routing predicate.
        for audio_ext in ["wav", "mp3", "m4a", "aac", "ogg", "opus", "flac", "webm"] {
            let p = PathBuf::from(format!("clip.{audio_ext}"));
            assert!(
                !should_extract_preview_wav(&p, MAX_PREVIEW_AUDIO_BYTES),
                "small .{audio_ext} should use direct fast path"
            );
            assert!(
                should_extract_preview_wav(&p, MAX_PREVIEW_AUDIO_BYTES + 1),
                "large .{audio_ext} should route through extract_preview_wav"
            );
        }
        for video_ext in ["mp4", "MP4", "mov", "mkv"] {
            let p = PathBuf::from(format!("clip.{video_ext}"));
            assert!(
                should_extract_preview_wav(&p, 1024),
                "video container .{video_ext} should always route through extract_preview_wav"
            );
        }

        // Reject bad paths, control chars, UNC, traversal, ADS, reserved names, directory, and unsupported extension.
        let txt_path = dir.join("notes.txt");
        std::fs::write(&txt_path, b"nope").map_err(|e| e.to_string())?;
        let traversal = format!("{}\\..\\sample.wav", dir.to_string_lossy());
        let ads_path = format!("{}:hidden", wav_path.to_string_lossy());
        for bad in [
            "".to_string(),
            "   ".to_string(),
            format!("{}\n", wav_path.to_string_lossy()),
            format!("{}\0.wav", wav_path.to_string_lossy()),
            r"\\server\share\sample.wav".to_string(),
            "//server/share/sample.wav".to_string(),
            traversal,
            ads_path,
            dir.join("CON.wav").to_string_lossy().into_owned(),
            dir.join("NUL.mp4").to_string_lossy().into_owned(),
            dir.join("COM1.mp3").to_string_lossy().into_owned(),
            dir.join("COM\u{00B9}.wav").to_string_lossy().into_owned(),
            dir.join("AUX.flac").to_string_lossy().into_owned(),
            dir.join("sub")
                .join("LPT1.wav")
                .to_string_lossy()
                .into_owned(),
            dir.to_string_lossy().to_string(),
            txt_path.to_string_lossy().to_string(),
        ] {
            let err = read_preview_audio_impl(&bad).err().unwrap_or_default();
            assert!(
                err.starts_with("AUDIO_PATH_REJECTED"),
                "expected AUDIO_PATH_REJECTED for {bad:?}, got {err:?}"
            );
        }

        // Reject symlink when OS allows creating one in the temp directory.
        let link_path = dir.join("link_sample.wav");
        #[cfg(target_os = "windows")]
        let symlink_res = std::os::windows::fs::symlink_file(&wav_path, &link_path);
        #[cfg(not(target_os = "windows"))]
        let symlink_res = std::os::unix::fs::symlink(&wav_path, &link_path);
        if symlink_res.is_ok() {
            let err = read_preview_audio_impl(&link_path.to_string_lossy())
                .err()
                .unwrap_or_default();
            assert!(
                err.starts_with("AUDIO_PATH_REJECTED"),
                "expected AUDIO_PATH_REJECTED for symlink, got {err:?}"
            );
        }

        // Corrupt/sparse > 24 MiB file routes to extract_preview_wav (fails cleanly without OOM).
        let huge_path = dir.join("huge.wav");
        let huge_file = std::fs::File::create(&huge_path).map_err(|e| e.to_string())?;
        huge_file
            .set_len(MAX_PREVIEW_AUDIO_BYTES + 1)
            .map_err(|e| e.to_string())?;
        drop(huge_file);
        let huge_err = read_preview_audio_impl(&huge_path.to_string_lossy())
            .err()
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            huge_err.starts_with("AUDIO_PREVIEW_EXTRACT_FAILED"),
            "expected AUDIO_PREVIEW_EXTRACT_FAILED, got {huge_err:?}"
        );
        Ok(())
    }

    #[test]
    fn read_preview_audio_extracts_large_wav_with_truncation_metadata() -> Result<(), String> {
        let dir = temp_test_dir("preview_audio_large_wav")?;
        let large_wav = dir.join("long_16k.wav");
        // 16 kHz mono PCM16: 32,000 bytes/sec. 24 MiB + 32,000 bytes ≈ 787.4 s (> 600 s cap).
        let data_bytes: u32 = (MAX_PREVIEW_AUDIO_BYTES as u32) + 32_000;
        let riff_size: u32 = 36 + data_bytes;
        let mut header = [0_u8; 44];
        header[0..4].copy_from_slice(b"RIFF");
        header[4..8].copy_from_slice(&riff_size.to_le_bytes());
        header[8..12].copy_from_slice(b"WAVE");
        header[12..16].copy_from_slice(b"fmt ");
        header[16..20].copy_from_slice(&16_u32.to_le_bytes());
        header[20..22].copy_from_slice(&1_u16.to_le_bytes());
        header[22..24].copy_from_slice(&1_u16.to_le_bytes());
        header[24..28].copy_from_slice(&16_000_u32.to_le_bytes());
        header[28..32].copy_from_slice(&32_000_u32.to_le_bytes());
        header[32..34].copy_from_slice(&2_u16.to_le_bytes());
        header[34..36].copy_from_slice(&16_u16.to_le_bytes());
        header[36..40].copy_from_slice(b"data");
        header[40..44].copy_from_slice(&data_bytes.to_le_bytes());

        {
            let mut f = std::fs::File::create(&large_wav).map_err(|e| e.to_string())?;
            f.write_all(&header).map_err(|e| e.to_string())?;
            f.set_len(44 + u64::from(data_bytes))
                .map_err(|e| e.to_string())?;
        }

        let res = read_preview_audio_impl(&large_wav.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
        let dto = res?;

        assert_eq!(dto.mime, "audio/wav");
        assert_eq!(dto.file_name, "long_16k.wav");
        assert!(dto.truncated);
        assert!(dto.byte_len <= 22 * 1024 * 1024);
        let dur = dto
            .duration_secs
            .ok_or_else(|| "expected duration_secs on extracted preview WAV".to_string())?;
        assert!(
            (dur - 600.0).abs() < 0.5,
            "expected ~600s preview slice, got {dur}"
        );
        Ok(())
    }

    #[test]
    fn canonical_skill_markdown_and_client_aliases_are_consistent() -> Result<(), String> {
        let skill = get_canonical_skill_markdown();
        assert!(!skill.trim().is_empty());
        assert!(skill.contains("whixpi_reexport"));
        assert!(skill.contains("whixpi_batch_transcribe"));

        let cc_dash = get_mcp_client_snippet("claude-code".to_string())?;
        let cc_under = get_mcp_client_snippet("claude_code".to_string())?;
        assert_eq!(cc_dash, cc_under);
        assert!(cc_dash.starts_with("# CLI\nclaude mcp add whixpi -- "));
        let (_, json_part) = cc_dash
            .split_once("\n\n# .mcp.json\n")
            .ok_or_else(|| "missing .mcp.json section in claude-code snippet".to_string())?;
        let parsed_cc: serde_json::Value =
            serde_json::from_str(json_part).map_err(|e| e.to_string())?;
        assert!(parsed_cc["mcpServers"]["whixpi"]["args"].is_array());

        let cd_dash = get_mcp_client_snippet("claude-desktop".to_string())?;
        let cd_under = get_mcp_client_snippet("claude_desktop".to_string())?;
        assert_eq!(cd_dash, cd_under);
        assert!(cd_dash.contains("\"mcpServers\""));

        let update = check_for_updates();
        assert_eq!(update.release_url, OFFICIAL_RELEASE_URL_PREFIX);
        assert_eq!(update.allow_downgrades, ALLOW_DOWNGRADES);
        assert!(!update.allow_downgrades);
        assert_eq!(
            update.pubkey_pinned,
            is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY)
        );
        Ok(())
    }

    #[test]
    fn model_status_dto_forwards_pinned_flag_verbatim() {
        let unpinned_with_bytes = ModelStatus {
            id: "test-unpinned".to_string(),
            display_name: "Test Unpinned".to_string(),
            kind: "vocal".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            installed: false,
            verified: false,
            total_bytes: 1234,
            pinned: false,
        };
        let pinned_dto = ModelStatusDto::from(ModelStatus {
            id: "test-pinned".to_string(),
            display_name: "Test Pinned".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            installed: true,
            verified: true,
            total_bytes: 0,
            pinned: true,
        });
        assert!(!ModelStatusDto::from(unpinned_with_bytes).pinned);
        assert!(pinned_dto.pinned);
    }

    #[test]
    fn f1_mixed_slash_unc_glossary_and_config_validators_fail_closed() -> Result<(), String> {
        let dir = temp_test_dir("f1_security_validators")?;

        // Mixed-slash UNC & device paths rejected.
        for bad in [
            r"/\192.168.1.5\share\a.wav",
            r"\/server/share/a.wav",
            r"\/.\pipe\x",
        ] {
            assert!(validate_local_file_path(bad, "test").is_err());
            assert!(read_preview_audio_impl(bad).is_err());
        }

        // Glossary import rejects non-.txt/.json extensions (e.g. .env) and never leaks raw line text.
        let env_file = dir.join("secrets.env");
        std::fs::write(&env_file, "API_KEY=SUPER_SECRET_VALUE\n").map_err(|e| e.to_string())?;
        assert!(load_glossary_entries_from_path(&env_file.to_string_lossy()).is_err());

        let bad_glossary = dir.join("bad.txt");
        std::fs::write(&bad_glossary, "SECRET_RAW_LINE_SHOULD_NOT_ECHO\n")
            .map_err(|e| e.to_string())?;
        let glossary_err = load_glossary_entries_from_path(&bad_glossary.to_string_lossy())
            .err()
            .unwrap_or_default();
        assert!(glossary_err.contains("line 1"));
        assert!(!glossary_err.contains("SECRET_RAW_LINE_SHOULD_NOT_ECHO"));

        // AppConfig validator rejects http:// override, empty formats, UNC dir, invalid model.
        let bad_cfg = AppConfig {
            hf_endpoint_override: Some("http://insecure.example.com".to_string()),
            ..Default::default()
        };
        assert!(validate_and_normalize_app_config(bad_cfg).is_err());

        let empty_fmt = AppConfig {
            default_formats: Vec::new(),
            ..Default::default()
        };
        assert!(validate_and_normalize_app_config(empty_fmt).is_err());

        let unc_models = AppConfig {
            models_dir: Some(r"/\192.168.1.10\share".to_string()),
            ..Default::default()
        };
        assert!(validate_and_normalize_app_config(unc_models).is_err());

        let auto_model = AppConfig {
            default_model: Some("auto".to_string()),
            ..Default::default()
        };
        assert_eq!(
            validate_and_normalize_app_config(auto_model)?.default_model,
            None
        );

        let bad_model = AppConfig {
            default_model: Some("nonexistent-model".to_string()),
            ..Default::default()
        };
        assert!(validate_and_normalize_app_config(bad_model).is_err());

        // SecurityConfig validator rejects UNC root and unpinned update_apply.
        let bad_sec = SecurityConfig {
            allowed_roots: vec![r"\/server\share".to_string()],
            ..Default::default()
        };
        assert!(validate_security_config_for_save(&bad_sec).is_err());

        let bad_upd = SecurityConfig {
            mcp_allow_update_apply: true,
            ..Default::default()
        };
        if !is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY) {
            assert!(validate_security_config_for_save(&bad_upd).is_err());
        }

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn f2_avi_preview_support_and_active_download_removal_guards() -> Result<(), String> {
        let avi = Path::new("sample.avi");
        assert_eq!(preview_media_mime(avi), Some("video/x-msvideo"));
        assert!(is_video_preview_container(avi));
        assert!(should_extract_preview_wav(avi, 1024));
        assert!(MEDIA_EXTENSIONS.contains(&"avi"));
        assert!(MEDIA_EXTENSIONS.contains(&"aac"));
        assert!(MEDIA_EXTENSIONS.contains(&"opus"));

        let active_jobs = Arc::new(Mutex::new(HashMap::new()));
        let active_downloads = Arc::new(Mutex::new(HashSet::new()));
        assert!(
            ensure_no_active_jobs_or_downloads(&active_jobs, &active_downloads, "bitig").is_ok()
        );

        {
            let _guard = ActiveDownloadGuard::acquire(&active_downloads, "bitig")?;
            assert!(ActiveDownloadGuard::acquire(&active_downloads, "bitig").is_err());
            assert!(
                ensure_no_active_jobs_or_downloads(&active_jobs, &active_downloads, "bitig")
                    .is_err()
            );
        }
        assert!(
            ensure_no_active_jobs_or_downloads(&active_jobs, &active_downloads, "bitig").is_ok()
        );
        Ok(())
    }
}
