use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use chrono::Utc;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use whixpi_align::build_turkish_phonetic_proxies;
use whixpi_asr::stitch_overlapping_chunks_for_language;
use whixpi_core::{
    AppConfig, AudioChunk, ContentMode, DMM_SCHEMA_VERSION, DiarizerEngine, DmmDocument,
    EngineCommand, EngineEvent, GlossaryEntry, HistoryMode, JobProgress, LanguageCode, LogLevel,
    OutputFormat, ProcessingMetadata, Result, SecurityConfig, SentenceRecord, SourceMetadata,
    SpeechSegment, StageRecord, TimingOverrides, UiLanguage, UiTheme, VadEngine, ValidationSummary,
    VocalSeparator, WarningRecord, WhixpiError, WordEdit, WordRecord,
};
use whixpi_diarize::{DisabledDiarizer, assign_speakers_to_sentences};
use whixpi_models::{LicenseBadge, ModelManager, ModelStatus};
use whixpi_nlp::TurkishNlpEngine;
use whixpi_platform::{
    AppPaths, EngineMutexGuard, ExecutionKeepAwake, SystemHardwareInfo, atomic_write_with_retry,
    check_free_disk_space, query_system_info, save_app_config,
};
use whixpi_security::sanitize_output_stem;
use whixpi_vad::{EnergyVad, HallucinationShield};
use whixpi_vocal::PassthroughVocalSeparator;

use crate::live_engine::{
    RuntimeAvailability, detect_runtime_availability_with_policy, resolve_effective_models_dir,
};

/// Minimum free disk space required before writing transcription outputs (32 MiB).
const MIN_FREE_DISK_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum bytes accepted per single stdio IPC / MCP JSON line (1 MiB, OOM protection).
pub const MAX_STDIO_LINE_BYTES: usize = 1_048_576;

/// Maximum bytes read when loading a DMM timing JSON document (64 MiB).
pub const MAX_TIMING_JSON_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum bytes read when loading an edits JSON or glossary file (4 MiB).
pub const MAX_AUX_TEXT_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Maximum results returned by a single `query_timing_doc` call.
pub const MAX_QUERY_LIMIT: usize = 5_000;

/// Default window length (seconds) for chunked ASR progress emission on CPU engines.
const PIPELINE_CHUNK_WINDOW_SEC: u64 = 120;
/// Window length (seconds) for GPU GGML engines: long enough to avoid repeated model reloads
/// while short enough to start pipelined CPU alignment quickly (~15s warm-up latency).
pub(crate) const PIPELINE_GPU_CHUNK_WINDOW_SEC: u64 = 180;
/// Overlap (seconds) between consecutive long-recording ASR chunks when no clean silence split is found.
const PIPELINE_CHUNK_OVERLAP_SEC: u64 = 2;
/// Maximum search radius (seconds) around the target window boundary when looking for a natural pause.
const SILENCE_SPLIT_SEARCH_RADIUS_SEC: u64 = 15;
/// Duration (milliseconds) of the quiet window required for a zero-overlap clean boundary cut.
const SILENCE_SPLIT_WINDOW_MS: u64 = 300;
/// RMS amplitude ceiling (`≈ -36 dBFS`) below which a 300 ms window is treated as a natural pause.
const SILENCE_SPLIT_RMS_THRESHOLD: f64 = 0.015;
/// Minimum tail length (seconds) worth splitting into a separate final chunk.
const SILENCE_SPLIT_MIN_TAIL_SEC: u64 = 20;
/// Maximum overlap words inspected when stitching consecutive pipeline chunks.
const PIPELINE_STITCH_MAX_OVERLAP_WORDS: usize = 24;

/// Result of reading one line from a bounded stdio stream.
#[derive(Debug, PartialEq, Eq)]
pub enum BoundedLine {
    Eof,
    Line(String),
    TooLong,
    InvalidUtf8,
}

pub(crate) fn push_bounded_segment(
    buf: &mut Vec<u8>,
    exceeded: &mut bool,
    segment: &[u8],
    max_bytes: usize,
) {
    if *exceeded || segment.is_empty() {
        return;
    }
    // Permit one extra trailing '\r' so a CRLF line of exact content length `max_bytes`
    // is not falsely rejected before '\n' (or EOF) strips the '\r'.
    let limit_with_cr = max_bytes.saturating_add(1);
    let new_len = buf.len().saturating_add(segment.len());
    if new_len <= max_bytes || (new_len == limit_with_cr && segment.last() == Some(&b'\r')) {
        buf.extend_from_slice(segment);
    } else {
        buf.clear();
        *exceeded = true;
    }
}

pub(crate) fn finalize_bounded_line(
    mut buf: Vec<u8>,
    exceeded: bool,
    max_bytes: usize,
) -> BoundedLine {
    if exceeded {
        return BoundedLine::TooLong;
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if buf.len() > max_bytes {
        return BoundedLine::TooLong;
    }
    match String::from_utf8(buf) {
        Ok(line) => BoundedLine::Line(line),
        Err(_) => BoundedLine::InvalidUtf8,
    }
}

/// Reads a single UTF-8 line capped at `max_bytes` (excluding `\r`/`\n`).
/// When a line exceeds `max_bytes`, the buffered prefix is immediately discarded and the
/// remaining bytes are drained through the next `\n` (or EOF) without unbounded allocation.
/// Invalid UTF-8 returns [`BoundedLine::InvalidUtf8`] so callers can recover and continue.
pub fn read_line_bounded<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<BoundedLine> {
    let mut buf: Vec<u8> = Vec::new();
    let mut exceeded = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(slice) => slice,
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            push_bounded_segment(&mut buf, &mut exceeded, &available[..pos], max_bytes);
            reader.consume(pos + 1);
            return Ok(finalize_bounded_line(buf, exceeded, max_bytes));
        }
        let avail_len = available.len();
        push_bounded_segment(&mut buf, &mut exceeded, available, max_bytes);
        reader.consume(avail_len);
    }

    if exceeded {
        Ok(BoundedLine::TooLong)
    } else if buf.is_empty() {
        Ok(BoundedLine::Eof)
    } else {
        Ok(finalize_bounded_line(buf, false, max_bytes))
    }
}

/// Plug-in seam allowing Dalga C AI ASR/Aligner engines to slot cleanly into the single pipeline.
pub trait PipelineEngine: Send {
    fn model_name(&self) -> &'static str;
    fn alignment_engine_name(&self) -> &'static str;
    fn device_label(&self) -> &'static str;
    fn cuda_available(&self) -> bool;
    fn compute_type(&self) -> Option<&'static str>;
    fn models_dir(&self) -> Option<&Path> {
        None
    }
    fn ort_dylib(&self) -> Option<&Path> {
        None
    }
    fn allow_unverified_local_models(&self) -> bool {
        false
    }
    fn allow_env_override(&self) -> bool {
        false
    }
    /// Preferred chunk window length in seconds for long recordings.
    fn preferred_chunk_window_sec(&self) -> u64 {
        PIPELINE_CHUNK_WINDOW_SEC
    }
    /// Returns `true` when ASR (GPU) and alignment (CPU) use independent hardware and can safely
    /// overlap across consecutive chunks via [`Self::create_pipelined_asr_worker`] and
    /// [`Self::align_pipelined_words`].
    fn supports_pipelined_align(&self) -> bool {
        false
    }
    /// Optionally pre-warms the CPU aligner session while the GPU worker transcribes chunk 1.
    fn warm_up_aligner(&mut self) -> Result<()> {
        Ok(())
    }
    /// Builds a `Send`-safe per-chunk ASR closure for pipelined GPU+CPU execution.
    #[allow(clippy::type_complexity)]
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
        Ok(None)
    }
    /// Runs only the alignment stage on the main thread for words produced by the ASR worker.
    fn align_pipelined_words(
        &mut self,
        chunk: &AudioChunk,
        words: Vec<WordRecord>,
    ) -> Result<Vec<WordRecord>> {
        let _ = chunk;
        Ok(words)
    }
    fn run_asr_and_align(
        &mut self,
        chunk: &AudioChunk,
        speech_segments: &[SpeechSegment],
        language: LanguageCode,
        mode: ContentMode,
    ) -> Result<(Vec<WordRecord>, Option<f32>)>;
}

/// Default engine placeholder until Dalga C connects live ASR/Aligner implementations.
/// Strictly never fabricates transcript text or word timestamps.
#[derive(Debug, Default)]
pub struct PendingWaveCEngine;

impl PipelineEngine for PendingWaveCEngine {
    fn model_name(&self) -> &'static str {
        "none_wave_c_pending"
    }

    fn alignment_engine_name(&self) -> &'static str {
        "none_wave_c_pending"
    }

    fn device_label(&self) -> &'static str {
        "cpu"
    }

    fn cuda_available(&self) -> bool {
        false
    }

    fn compute_type(&self) -> Option<&'static str> {
        None
    }

    fn run_asr_and_align(
        &mut self,
        _chunk: &AudioChunk,
        _speech_segments: &[SpeechSegment],
        _language: LanguageCode,
        _mode: ContentMode,
    ) -> Result<(Vec<WordRecord>, Option<f32>)> {
        Ok((Vec::new(), None))
    }
}

#[derive(Debug, Clone)]
pub struct TranscribeRequest {
    pub job_id: String,
    pub input_path: PathBuf,
    pub output_dir: Option<PathBuf>,
    pub mode: ContentMode,
    pub language: LanguageCode,
    pub formats: Vec<OutputFormat>,
    pub glossary: Vec<GlossaryEntry>,
    pub timing_overrides: TimingOverrides,
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TranscribeSummary {
    pub job_id: String,
    pub status: String,
    pub mode: ContentMode,
    pub duration_seconds: Option<f64>,
    pub speech_segment_count: usize,
    pub word_count: usize,
    pub sentence_count: usize,
    pub warning_count: usize,
    pub output_files: Vec<String>,
    pub elapsed_ms: u64,
    pub warnings: Vec<WarningRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscribeResult {
    pub summary: TranscribeSummary,
    pub document: DmmDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct QueryResult {
    pub total_words: usize,
    pub total_sentences: usize,
    pub total_matching_words: usize,
    pub total_matching_sentences: usize,
    pub truncated: bool,
    pub words: Vec<WordRecord>,
    pub sentences: Vec<SentenceRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReexportResult {
    pub status: String,
    pub applied_edits: usize,
    pub word_count: usize,
    pub sentence_count: usize,
    pub output_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HardwareSummary {
    pub os_version: String,
    pub cpu_cores: usize,
    pub total_ram_mb: u64,
    pub gpu_name: Option<String>,
    pub free_vram_mb: u64,
    pub total_vram_mb: u64,
    pub is_portable_mode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelStatusView {
    pub id: String,
    pub display_name: String,
    pub kind: String,
    pub license_id: String,
    pub badge: String,
    pub installed: bool,
    pub verified: bool,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SecuritySummary {
    pub mcp_enabled: bool,
    pub mcp_allow_read: bool,
    pub mcp_allow_transcribe: bool,
    pub mcp_allow_config_glossary: bool,
    pub mcp_allow_model_manage: bool,
    pub mcp_allow_batch_queue: bool,
    pub mcp_allow_update_check: bool,
    pub mcp_allow_update_apply: bool,
    pub allowed_root_count: usize,
    pub allow_unverified_local_models: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DoctorReport {
    pub timestamp_utc: String,
    pub version: String,
    pub hardware: HardwareSummary,
    pub ffmpeg_source: String,
    pub portable_mode: bool,
    pub default_mode: ContentMode,
    pub models: Vec<ModelStatusView>,
    pub runtimes: RuntimeAvailability,
    pub security: SecuritySummary,
}

/// Turkish-aware lowercase helper (`İ -> i`, `I -> ı`).
#[must_use]
pub fn tr_lowercase(input: &str) -> String {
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

#[must_use]
pub fn new_job_id() -> String {
    Uuid::new_v4().to_string()
}

#[must_use]
pub fn model_status_view(status: &ModelStatus) -> ModelStatusView {
    let badge = match status.badge {
        LicenseBadge::Green => "green",
        LicenseBadge::Yellow => "yellow",
    };
    ModelStatusView {
        id: status.id.clone(),
        display_name: status.display_name.clone(),
        kind: status.kind.clone(),
        license_id: status.license_id.clone(),
        badge: badge.to_string(),
        installed: status.installed,
        verified: status.verified,
        total_bytes: status.total_bytes,
    }
}

#[must_use]
pub fn hardware_summary(info: &SystemHardwareInfo) -> HardwareSummary {
    HardwareSummary {
        os_version: info.os_version.clone(),
        cpu_cores: info.cpu_cores,
        total_ram_mb: info.total_ram_mb,
        gpu_name: info.gpu_name.clone(),
        free_vram_mb: info.free_vram_mb.unwrap_or(0),
        total_vram_mb: info.total_vram_mb.unwrap_or(0),
        is_portable_mode: info.is_portable_mode,
    }
}

#[must_use]
pub fn security_summary(sec: &SecurityConfig) -> SecuritySummary {
    SecuritySummary {
        mcp_enabled: sec.mcp_enabled,
        mcp_allow_read: sec.mcp_allow_read,
        mcp_allow_transcribe: sec.mcp_allow_transcribe,
        mcp_allow_config_glossary: sec.mcp_allow_config_glossary,
        mcp_allow_model_manage: sec.mcp_allow_model_manage,
        mcp_allow_batch_queue: sec.mcp_allow_batch_queue,
        mcp_allow_update_check: sec.mcp_allow_update_check,
        mcp_allow_update_apply: sec.mcp_allow_update_apply,
        allowed_root_count: sec.allowed_roots.len(),
        allow_unverified_local_models: sec.allow_unverified_local_models,
    }
}

/// Resolves the active models directory, matching `src-tauri`: uses `cfg.models_dir`
/// when configured and non-empty, otherwise falls back to `paths.models_dir`.
#[must_use]
pub fn resolve_models_dir(paths: &AppPaths, cfg: &AppConfig) -> PathBuf {
    cfg.models_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| paths.models_dir.clone(), PathBuf::from)
}

pub fn build_doctor_report(
    paths: &AppPaths,
    cfg: &AppConfig,
    sec: &SecurityConfig,
) -> DoctorReport {
    build_doctor_report_with_policy(paths, cfg, sec, true)
}

/// Builds a [`DoctorReport`] applying `allow_env_override` when probing runtime availability
/// (`false` disables `PATH` and env var inspection for locked MCP contexts).
#[must_use]
pub fn build_doctor_report_with_policy(
    paths: &AppPaths,
    cfg: &AppConfig,
    sec: &SecurityConfig,
    allow_env_override: bool,
) -> DoctorReport {
    let hw = query_system_info();
    let (ffmpeg_source, _) = whixpi_audio::detect_ffmpeg_source();
    let effective_models_dir = if allow_env_override {
        resolve_effective_models_dir(paths, cfg)
    } else {
        resolve_models_dir(paths, cfg)
    };
    let manager = ModelManager::new(
        effective_models_dir.clone(),
        cfg.hf_endpoint_override.clone(),
    );
    let models = manager
        .list_status()
        .iter()
        .map(model_status_view)
        .collect();
    let runtime_paths = AppPaths {
        config_dir: paths.config_dir.clone(),
        models_dir: effective_models_dir,
        logs_dir: paths.logs_dir.clone(),
        cache_dir: paths.cache_dir.clone(),
        portable: paths.portable,
    };
    let runtimes = detect_runtime_availability_with_policy(
        &runtime_paths,
        sec.allow_unverified_local_models,
        allow_env_override,
    );

    DoctorReport {
        timestamp_utc: Utc::now().to_rfc3339(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        hardware: hardware_summary(&hw),
        ffmpeg_source: ProcessingMetadata::safe_ffmpeg_label(ffmpeg_source),
        portable_mode: paths.portable,
        default_mode: cfg.default_mode,
        models,
        runtimes,
        security: security_summary(sec),
    }
}

#[must_use]
pub fn build_schema_json() -> serde_json::Value {
    let modes: Vec<serde_json::Value> = [
        ContentMode::Video,
        ContentMode::Film,
        ContentMode::Music,
        ContentMode::Podcast,
    ]
    .into_iter()
    .map(|m| {
        serde_json::json!({
            "mode": m.as_str(),
            "preset": m.preset(),
        })
    })
    .collect();

    serde_json::json!({
        "generated_at_utc": Utc::now().to_rfc3339(),
        "version": env!("CARGO_PKG_VERSION"),
        "dmm_schema_version": DMM_SCHEMA_VERSION,
        "content_modes": modes,
        "output_formats": [
            "dmm_package",
            "sentence_srt",
            "word_srt",
            "plain_txt",
            "timed_txt",
            "vtt",
            "ass_karaoke",
            "lrc",
            "markdown",
            "docx",
            "odt"
        ],
        "exit_codes": {
            "0": "ok",
            "2": "invalid_input_or_config",
            "3": "security_or_permission_denied",
            "4": "model_resource_or_engine_busy",
            "5": "engine_or_runtime_error",
            "130": "cancelled"
        },
        "dmm_document_schema": schemars::schema_for!(DmmDocument),
        "word_edit_schema": schemars::schema_for!(WordEdit),
        "engine_command_schema": schemars::schema_for!(EngineCommand),
        "engine_event_schema": schemars::schema_for!(EngineEvent),
        "app_config_schema": schemars::schema_for!(AppConfig),
        "security_config_schema": schemars::schema_for!(SecurityConfig),
    })
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(WhixpiError::Cancelled);
    }
    Ok(())
}

fn job_hash_8hex(job_id: &str) -> String {
    let mut out = String::with_capacity(8);
    for ch in job_id.chars() {
        if ch.is_ascii_hexdigit() {
            out.push(ch.to_ascii_lowercase());
            if out.len() == 8 {
                break;
            }
        }
    }
    if out.is_empty() {
        "00000000".to_string()
    } else {
        out
    }
}

/// Splits a chunk into fixed overlapping sample windows `[start, end)` (legacy helper kept for tests).
#[cfg(test)]
#[must_use]
pub(crate) fn plan_pipeline_chunks(
    total_samples: usize,
    sample_rate: u32,
    window_sec: u64,
    overlap_sec: u64,
) -> Vec<(usize, usize)> {
    let sr = u64::from(sample_rate);
    let window_samples = usize::try_from(window_sec.saturating_mul(sr)).unwrap_or(usize::MAX);
    if total_samples == 0
        || sample_rate == 0
        || window_samples == 0
        || total_samples <= window_samples
    {
        return vec![(0, total_samples)];
    }
    let overlap_samples = usize::try_from(overlap_sec.saturating_mul(sr))
        .unwrap_or(0)
        .min(window_samples.saturating_sub(1));
    let stride = window_samples.saturating_sub(overlap_samples).max(1);

    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < total_samples {
        let end = start.saturating_add(window_samples).min(total_samples);
        chunks.push((start, end));
        if end == total_samples {
            break;
        }
        start = start.saturating_add(stride);
    }
    chunks
}

/// Splits a long recording into sample windows `[start, end)`, preferring natural low-energy
/// pauses (`>= 300 ms` below `-36 dBFS`) near each target boundary so chunks never bisect a word
/// (zero-overlap clean split). Falls back to `overlap_sec` overlap when no quiet pause exists.
#[must_use]
pub(crate) fn plan_pipeline_chunks_at_silence(
    samples: &[f32],
    sample_rate: u32,
    window_sec: u64,
    overlap_sec: u64,
) -> Vec<(usize, usize)> {
    let total_samples = samples.len();
    let sr = u64::from(sample_rate);
    let window_samples = usize::try_from(window_sec.saturating_mul(sr)).unwrap_or(usize::MAX);
    if total_samples == 0
        || sample_rate == 0
        || window_samples == 0
        || total_samples <= window_samples
    {
        return vec![(0, total_samples)];
    }

    let overlap_samples = usize::try_from(overlap_sec.saturating_mul(sr))
        .unwrap_or(0)
        .min(window_samples.saturating_sub(1));
    let search_radius = usize::try_from(SILENCE_SPLIT_SEARCH_RADIUS_SEC.saturating_mul(sr))
        .unwrap_or(0)
        .min(window_samples / 3);
    let silence_win = usize::try_from(SILENCE_SPLIT_WINDOW_MS.saturating_mul(sr) / 1000)
        .unwrap_or(0)
        .max(1);
    let step = usize::try_from((20_u64.saturating_mul(sr)) / 1000)
        .unwrap_or(1)
        .max(1);
    let min_tail = usize::try_from(SILENCE_SPLIT_MIN_TAIL_SEC.saturating_mul(sr))
        .unwrap_or(0)
        .min(window_samples / 2);
    let threshold_sq_sum =
        SILENCE_SPLIT_RMS_THRESHOLD * SILENCE_SPLIT_RMS_THRESHOLD * (silence_win as f64);

    let mut chunks = Vec::new();
    let mut start = 0usize;

    while start < total_samples {
        let target = start.saturating_add(window_samples);
        if target >= total_samples || total_samples.saturating_sub(target) <= min_tail {
            chunks.push((start, total_samples));
            break;
        }

        // Search [target - search_radius .. target + search_radius] for the quietest 300 ms pause.
        let search_lo = target
            .saturating_sub(search_radius)
            .max(start.saturating_add(silence_win));
        let search_hi = target
            .saturating_add(search_radius)
            .min(total_samples.saturating_sub(min_tail.max(silence_win)));

        let mut best_cut: Option<(usize, f64)> = None;
        if search_hi > search_lo + silence_win {
            // Compute prefix energy inside [search_lo .. search_hi] in O(search_span).
            let span = search_hi - search_lo;
            let mut prefix_sq = Vec::with_capacity(span + 1);
            prefix_sq.push(0.0_f64);
            let mut acc = 0.0_f64;
            for &s in &samples[search_lo..search_hi] {
                let v = if s.is_finite() { f64::from(s) } else { 0.0 };
                acc += v * v;
                prefix_sq.push(acc);
            }

            let max_rel = span.saturating_sub(silence_win);
            let mut rel = 0usize;
            while rel <= max_rel {
                let energy = prefix_sq[rel + silence_win] - prefix_sq[rel];
                if energy <= threshold_sq_sum {
                    let mid = search_lo + rel + silence_win / 2;
                    let is_better = match best_cut {
                        None => true,
                        Some((prev_mid, prev_energy)) => {
                            // Prefer noticeably quieter pauses; break ties closer to target.
                            if energy < prev_energy * 0.85 {
                                true
                            } else if prev_energy < energy * 0.85 {
                                false
                            } else {
                                mid.abs_diff(target) < prev_mid.abs_diff(target)
                            }
                        }
                    };
                    if is_better {
                        best_cut = Some((mid, energy));
                    }
                }
                rel = rel.saturating_add(step);
            }
        }

        if let Some((cut_mid, _)) = best_cut {
            chunks.push((start, cut_mid));
            start = cut_mid;
        } else {
            let end = target.min(total_samples);
            chunks.push((start, end));
            if end == total_samples {
                break;
            }
            let next_start = end.saturating_sub(overlap_samples);
            start = if next_start <= start { end } else { next_start };
        }
    }

    chunks
}

fn asr_chunk_percent(chunk_idx: usize, total_chunks: usize) -> f32 {
    if total_chunks == 0 {
        return 32.0;
    }
    let ratio = (chunk_idx as f32 / total_chunks as f32).clamp(0.0, 1.0);
    (32.0 + 44.0 * ratio).clamp(32.0, 76.0)
}

struct ChunkedAsrParams<'a> {
    job_id: &'a str,
    language: LanguageCode,
    mode: ContentMode,
    cancel: Option<&'a AtomicBool>,
    window_sec: u64,
    overlap_sec: u64,
}

struct PipelinedAsrOutput {
    chunk_idx: usize,
    sub_chunk: AudioChunk,
    words: Vec<WordRecord>,
    no_speech_prob: Option<f32>,
}

fn run_chunked_asr_and_align<F>(
    params: &ChunkedAsrParams<'_>,
    working_chunk: &AudioChunk,
    speech_segments: &[SpeechSegment],
    engine: &mut dyn PipelineEngine,
    on_event: &mut F,
) -> Result<(Vec<WordRecord>, Option<f32>)>
where
    F: FnMut(EngineEvent),
{
    let chunks = plan_pipeline_chunks_at_silence(
        &working_chunk.samples,
        working_chunk.sample_rate,
        params.window_sec,
        params.overlap_sec,
    );
    let total_chunks = chunks.len();
    let mut chunk_words: Vec<whixpi_asr::ChunkWords> = Vec::with_capacity(total_chunks);
    let mut prob_with_words_sum = 0.0_f64;
    let mut prob_with_words_count = 0_usize;
    let mut prob_all_sum = 0.0_f64;
    let mut prob_all_count = 0_usize;
    let mut last_single_prob: Option<f32> = None;
    let mut invoked_count = 0_usize;

    // Collect chunks that contain speech when multi-chunk mode is active so we can safely
    // overlap GPU ASR (chunk N+1) with CPU alignment (chunk N) without changing chunk order.
    let active_chunks: Vec<(usize, usize, usize, Vec<SpeechSegment>)> = if total_chunks > 1 {
        chunks
            .iter()
            .enumerate()
            .filter_map(|(chunk_idx, &(start, end))| {
                let abs_start = working_chunk.start_sample.saturating_add(start as u64);
                let abs_end = working_chunk.start_sample.saturating_add(end as u64);
                let chunk_segs: Vec<SpeechSegment> = speech_segments
                    .iter()
                    .filter(|seg| seg.end_sample > abs_start && seg.start_sample < abs_end)
                    .map(|seg| SpeechSegment {
                        start_sample: seg.start_sample.max(abs_start),
                        end_sample: seg.end_sample.min(abs_end),
                        avg_speech_prob: seg.avg_speech_prob,
                    })
                    .collect();
                (!chunk_segs.is_empty()).then_some((chunk_idx, start, end, chunk_segs))
            })
            .collect()
    } else {
        Vec::new()
    };

    if total_chunks > 1 && active_chunks.len() > 1 && engine.supports_pipelined_align() {
        check_cancelled(params.cancel)?;
        if let Some(mut asr_worker) = engine.create_pipelined_asr_worker()? {
            let active_ranges: Vec<(usize, usize, usize)> = active_chunks
                .iter()
                .map(|&(chunk_idx, start, end, _)| (chunk_idx, start, end))
                .collect();
            let first_chunk_idx = active_ranges[0].0;
            on_event(EngineEvent::Progress(JobProgress {
                job_id: params.job_id.to_string(),
                stage: "asr_align".to_string(),
                percent: asr_chunk_percent(first_chunk_idx, total_chunks),
                message: format!(
                    "[ASR_ALIGN] Processing chunk {}/{}",
                    first_chunk_idx + 1,
                    total_chunks
                ),
            }));

            let language = params.language;
            let mode = params.mode;
            let cancel = params.cancel;
            let stop_worker = AtomicBool::new(false);
            // Bounded capacity = 1 keeps GPU at most 1 chunk ahead (~19 MB RAM for 300s 16kHz f32).
            let (tx, rx) = std::sync::mpsc::sync_channel::<Result<PipelinedAsrOutput>>(1);

            let pipeline_res: Result<()> = thread::scope(|scope| {
                let stop_ref = &stop_worker;
                scope.spawn(move || {
                    for (chunk_idx, start, end) in active_ranges {
                        if stop_ref.load(Ordering::Acquire) {
                            break;
                        }
                        if let Err(err) = check_cancelled(cancel) {
                            let _ = tx.send(Err(err));
                            break;
                        }
                        let abs_start = working_chunk.start_sample.saturating_add(start as u64);
                        let sub_chunk = AudioChunk {
                            start_sample: abs_start,
                            sample_rate: working_chunk.sample_rate,
                            samples: working_chunk.samples[start..end].to_vec(),
                        };
                        let res = asr_worker(&sub_chunk, language, mode).map(
                            |(words, no_speech_prob)| PipelinedAsrOutput {
                                chunk_idx,
                                sub_chunk,
                                words,
                                no_speech_prob,
                            },
                        );
                        let is_err = res.is_err();
                        if tx.send(res).is_err() || is_err {
                            break;
                        }
                    }
                });

                // Pre-warm CPU aligner session while GPU transcribes chunk 1 (zero extra VRAM).
                if let Err(err) = engine.warm_up_aligner() {
                    stop_worker.store(true, Ordering::Release);
                    drop(rx);
                    return Err(err);
                }

                let mut last_percent = asr_chunk_percent(first_chunk_idx, total_chunks);
                while let Ok(item) = rx.recv() {
                    if let Err(err) = check_cancelled(cancel) {
                        stop_worker.store(true, Ordering::Release);
                        drop(rx);
                        return Err(err);
                    }
                    let produced = match item {
                        Ok(out) => out,
                        Err(err) => {
                            stop_worker.store(true, Ordering::Release);
                            drop(rx);
                            return Err(err);
                        }
                    };
                    if produced.chunk_idx > first_chunk_idx {
                        let next_pct =
                            asr_chunk_percent(produced.chunk_idx, total_chunks).max(last_percent);
                        last_percent = next_pct;
                        on_event(EngineEvent::Progress(JobProgress {
                            job_id: params.job_id.to_string(),
                            stage: "asr_align".to_string(),
                            percent: next_pct,
                            message: format!(
                                "[ASR_ALIGN] Processing chunk {}/{}",
                                produced.chunk_idx + 1,
                                total_chunks
                            ),
                        }));
                    }

                    let aligned_words =
                        match engine.align_pipelined_words(&produced.sub_chunk, produced.words) {
                            Ok(w) => w,
                            Err(err) => {
                                stop_worker.store(true, Ordering::Release);
                                drop(rx);
                                return Err(err);
                            }
                        };
                    invoked_count += 1;

                    if let Some(p) = produced.no_speech_prob
                        && p.is_finite()
                    {
                        prob_all_sum += f64::from(p);
                        prob_all_count += 1;
                        if !aligned_words.is_empty() {
                            prob_with_words_sum += f64::from(p);
                            prob_with_words_count += 1;
                        }
                    }
                    if !aligned_words.is_empty() {
                        chunk_words.push(whixpi_asr::ChunkWords {
                            chunk_start_sec: produced.sub_chunk.start_seconds(),
                            words: aligned_words,
                        });
                    }
                }

                check_cancelled(cancel)
            });
            pipeline_res?;

            on_event(EngineEvent::Progress(JobProgress {
                job_id: params.job_id.to_string(),
                stage: "asr_align".to_string(),
                percent: 76.0,
                message: format!("[ASR_ALIGN] Completed alignment ({total_chunks}/{total_chunks})"),
            }));

            let stitched_words = if chunk_words.is_empty() {
                Vec::new()
            } else {
                stitch_overlapping_chunks_for_language(
                    &chunk_words,
                    PIPELINE_STITCH_MAX_OVERLAP_WORDS,
                    params.language,
                )
            };
            let aggregated_no_speech = if invoked_count == 0 {
                Some(1.0)
            } else if prob_with_words_count > 0 {
                Some((prob_with_words_sum / (prob_with_words_count as f64)) as f32)
            } else if prob_all_count > 0 {
                Some((prob_all_sum / (prob_all_count as f64)) as f32)
            } else {
                None
            };
            return Ok((stitched_words, aggregated_no_speech));
        }
    }

    for (chunk_idx, &(start, end)) in chunks.iter().enumerate() {
        check_cancelled(params.cancel)?;
        let percent = asr_chunk_percent(chunk_idx, total_chunks);
        on_event(EngineEvent::Progress(JobProgress {
            job_id: params.job_id.to_string(),
            stage: "asr_align".to_string(),
            percent,
            message: format!(
                "[ASR_ALIGN] Processing chunk {}/{}",
                chunk_idx + 1,
                total_chunks
            ),
        }));

        let abs_start = working_chunk.start_sample.saturating_add(start as u64);
        let abs_end = working_chunk.start_sample.saturating_add(end as u64);

        let (words, no_speech_prob, chunk_start_sec) = if total_chunks == 1 {
            invoked_count += 1;
            let (w, nsp) = engine.run_asr_and_align(
                working_chunk,
                speech_segments,
                params.language,
                params.mode,
            )?;
            last_single_prob = nsp;
            (w, nsp, working_chunk.start_seconds())
        } else {
            let chunk_segs: Vec<SpeechSegment> = speech_segments
                .iter()
                .filter(|seg| seg.end_sample > abs_start && seg.start_sample < abs_end)
                .map(|seg| SpeechSegment {
                    start_sample: seg.start_sample.max(abs_start),
                    end_sample: seg.end_sample.min(abs_end),
                    avg_speech_prob: seg.avg_speech_prob,
                })
                .collect();
            if chunk_segs.is_empty() {
                continue;
            }
            let sub_chunk = AudioChunk {
                start_sample: abs_start,
                sample_rate: working_chunk.sample_rate,
                samples: working_chunk.samples[start..end].to_vec(),
            };
            invoked_count += 1;
            let start_sec = sub_chunk.start_seconds();
            let (w, nsp) =
                engine.run_asr_and_align(&sub_chunk, &chunk_segs, params.language, params.mode)?;
            (w, nsp, start_sec)
        };

        if let Some(p) = no_speech_prob
            && p.is_finite()
        {
            prob_all_sum += f64::from(p);
            prob_all_count += 1;
            if !words.is_empty() {
                prob_with_words_sum += f64::from(p);
                prob_with_words_count += 1;
            }
        }
        if !words.is_empty() {
            chunk_words.push(whixpi_asr::ChunkWords {
                chunk_start_sec,
                words,
            });
        }
    }

    on_event(EngineEvent::Progress(JobProgress {
        job_id: params.job_id.to_string(),
        stage: "asr_align".to_string(),
        percent: 76.0,
        message: format!("[ASR_ALIGN] Completed alignment ({total_chunks}/{total_chunks})"),
    }));

    let stitched_words = if chunk_words.is_empty() {
        Vec::new()
    } else {
        stitch_overlapping_chunks_for_language(
            &chunk_words,
            PIPELINE_STITCH_MAX_OVERLAP_WORDS,
            params.language,
        )
    };
    let aggregated_no_speech = if invoked_count == 0 {
        Some(1.0)
    } else if total_chunks == 1 {
        last_single_prob
    } else if prob_with_words_count > 0 {
        Some((prob_with_words_sum / (prob_with_words_count as f64)) as f32)
    } else if prob_all_count > 0 {
        Some((prob_all_sum / (prob_all_count as f64)) as f32)
    } else {
        None
    };

    Ok((stitched_words, aggregated_no_speech))
}

/// Runs the end-to-end transcription, timing, validation, and export pipeline.
pub fn run_transcribe_pipeline<F>(
    req: &TranscribeRequest,
    engine: &mut dyn PipelineEngine,
    cancel: Option<&AtomicBool>,
    mut on_event: F,
) -> Result<TranscribeResult>
where
    F: FnMut(EngineEvent),
{
    let started = Instant::now();
    check_cancelled(cancel)?;

    let mut warnings: Vec<WarningRecord> = Vec::new();
    let mut stages: BTreeMap<String, StageRecord> = BTreeMap::new();

    let _keep_awake = match ExecutionKeepAwake::acquire("whixpi transcription") {
        Ok(guard) => Some(guard),
        Err(err) => {
            warnings.push(WarningRecord {
                code: "KEEP_AWAKE_UNAVAILABLE".to_string(),
                message: format!(
                    "[KEEP_AWAKE] {}",
                    whixpi_log::sanitize_line(&err.to_string())
                ),
                stage: Some("startup".to_string()),
            });
            None
        }
    };

    let _engine_lock = EngineMutexGuard::try_acquire()?;

    let out_dir = match &req.output_dir {
        Some(dir) => dir.clone(),
        None => req
            .input_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
    };
    std::fs::create_dir_all(&out_dir)?;
    let _free_bytes = check_free_disk_space(&out_dir, MIN_FREE_DISK_BYTES)?;

    let raw_stem = req
        .input_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            WhixpiError::InvalidInput("input file name is not valid UTF-8".to_string())
        })?;
    let safe_stem = sanitize_output_stem(raw_stem)?;
    let output_stem_path = out_dir.join(&safe_stem);

    let file_ext = req
        .input_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let has_non_ascii_path = !req.input_path.to_string_lossy().is_ascii();
    let job_tag = job_hash_8hex(&req.job_id);

    on_event(EngineEvent::Started {
        job_id: req.job_id.clone(),
        mode: req.mode,
    });

    // Stage 1: Decode to 16 kHz mono PCM
    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "audio_decode".to_string(),
        percent: 10.0,
        message: "[AUDIO_DECODE] Decoding audio to 16 kHz mono".to_string(),
    }));
    let decode_start = Instant::now();
    let (chunk, probe) = whixpi_audio::decode_to_16k_mono(&req.input_path, req.mode)?;
    stages.insert(
        "audio_decode".to_string(),
        StageRecord {
            status: "ok".to_string(),
            code: None,
            message: None,
            duration_ms: Some(
                u64::try_from(decode_start.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
        },
    );
    check_cancelled(cancel)?;

    let (ffmpeg_source, _) = whixpi_audio::detect_ffmpeg_source();
    let safe_ffmpeg_source = ProcessingMetadata::safe_ffmpeg_label(ffmpeg_source);
    let preset = req.mode.preset();

    // Stage 1.5: Optional vocal separation (passthrough for speech modes; Demucs hook for Music).
    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "vocal_sep".to_string(),
        percent: 18.0,
        message: "[VOCAL_SEP] Preparing vocal track".to_string(),
    }));
    let vocal_start = Instant::now();
    let mut vocal_sep = PassthroughVocalSeparator;
    let working_chunk = vocal_sep.separate_vocals(&chunk)?;
    stages.insert(
        "vocal_sep".to_string(),
        StageRecord {
            status: "ok".to_string(),
            code: None,
            message: Some(format!("separator={}", vocal_sep.name())),
            duration_ms: Some(u64::try_from(vocal_start.elapsed().as_millis()).unwrap_or(u64::MAX)),
        },
    );

    // Stage 2: VAD
    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "vad".to_string(),
        percent: 28.0,
        message: "[VAD] Detecting speech segments".to_string(),
    }));
    let vad_start = Instant::now();
    let effective_models_dir = engine.models_dir().map(Path::to_path_buf).or_else(|| {
        if engine.allow_env_override() {
            crate::live_engine::env_models_dir()
        } else {
            None
        }
    });
    let silero_opt = effective_models_dir.as_deref().and_then(|dir| {
        crate::live_engine::try_load_silero_vad_checked(
            dir,
            engine.ort_dylib(),
            engine.allow_unverified_local_models(),
            engine.allow_env_override(),
        )
    });
    let (vad_engine_name, speech_segments) = if let Some(mut silero) = silero_opt {
        let segs = silero.detect_speech(&working_chunk.samples, &preset)?;
        drop(silero);
        ("silero_vad", segs)
    } else {
        let mut vad = EnergyVad;
        let segs = vad.detect_speech(&working_chunk.samples, &preset)?;
        ("energy_vad", segs)
    };
    stages.insert(
        "vad".to_string(),
        StageRecord {
            status: "ok".to_string(),
            code: None,
            message: Some(format!(
                "engine={vad_engine_name},segments={}",
                speech_segments.len()
            )),
            duration_ms: Some(u64::try_from(vad_start.elapsed().as_millis()).unwrap_or(u64::MAX)),
        },
    );
    check_cancelled(cancel)?;

    // Stage 3: Chunked ASR & Alignment (32..=76% real intermediate progress)
    let asr_start = Instant::now();
    let asr_params = ChunkedAsrParams {
        job_id: &req.job_id,
        language: req.language,
        mode: req.mode,
        cancel,
        window_sec: engine.preferred_chunk_window_sec(),
        overlap_sec: PIPELINE_CHUNK_OVERLAP_SEC,
    };
    let (stitched_words, no_speech_prob) = run_chunked_asr_and_align(
        &asr_params,
        &working_chunk,
        &speech_segments,
        engine,
        &mut on_event,
    )?;
    let proxy_count = if stitched_words.is_empty() || matches!(req.language, LanguageCode::En) {
        0
    } else {
        let display_words: Vec<String> = stitched_words.iter().map(|w| w.word.clone()).collect();
        let joined = display_words.join(" ");
        let resolved_for_proxies = match req.language {
            LanguageCode::Auto => whixpi_nlp::detect_text_language(&joined),
            other => other,
        };
        if matches!(resolved_for_proxies, LanguageCode::En) {
            0
        } else {
            build_turkish_phonetic_proxies(&display_words).len()
        }
    };
    let asr_status = if engine.model_name() == "none_wave_c_pending" {
        warnings.push(WarningRecord {
            code: "ASR_ENGINE_PENDING_WAVE_C".to_string(),
            message: "[ASR_PENDING] No live ASR/Aligner model attached yet; produced zero fabricated words"
                .to_string(),
            stage: Some("asr_align".to_string()),
        });
        "pending_engine"
    } else {
        "ok"
    };
    stages.insert(
        "asr_align".to_string(),
        StageRecord {
            status: asr_status.to_string(),
            code: None,
            message: Some(format!(
                "model={},aligner={},raw_words={},phonetic_proxies={}",
                engine.model_name(),
                engine.alignment_engine_name(),
                stitched_words.len(),
                proxy_count
            )),
            duration_ms: Some(u64::try_from(asr_start.elapsed().as_millis()).unwrap_or(u64::MAX)),
        },
    );
    check_cancelled(cancel)?;

    // Stage 4: Hallucination Shield
    let (shielded_words, shield_warnings) =
        HallucinationShield::filter_words(stitched_words, &speech_segments, no_speech_prob);
    for w in &shield_warnings {
        on_event(EngineEvent::Warning {
            job_id: req.job_id.clone(),
            code: w.code.clone(),
            message: w.message.clone(),
        });
    }
    warnings.extend(shield_warnings);
    check_cancelled(cancel)?;

    // Stage 5+6: Language-aware NLP normalization & isolated timing branches
    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "nlp_timing".to_string(),
        percent: 82.0,
        message: "[NLP_TIMING] Normalizing text and building isolated timing branches".to_string(),
    }));
    let timing_start = Instant::now();
    let nlp = TurkishNlpEngine::new();
    let normalized_words = nlp.normalize_word_records_for_language(
        &shielded_words,
        req.language,
        req.mode,
        &req.glossary,
    );
    check_cancelled(cancel)?;

    let effective_preset = preset.with_overrides(&req.timing_overrides);
    let mut branches = whixpi_timing::build_isolated_branches_with_overrides(
        &normalized_words,
        &working_chunk.samples,
        &preset,
        &req.timing_overrides,
    );
    let mut diarizer = DisabledDiarizer;
    let speaker_turns = diarizer.diarize(&working_chunk)?;
    assign_speakers_to_sentences(&mut branches.sentences, &speaker_turns);
    stages.insert(
        "nlp_timing".to_string(),
        StageRecord {
            status: "ok".to_string(),
            code: None,
            message: Some(format!(
                "lang={},dmm_words={},sentences={}",
                req.language.as_iso(),
                branches.dmm_words.len(),
                branches.sentences.len()
            )),
            duration_ms: Some(
                u64::try_from(timing_start.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
        },
    );
    check_cancelled(cancel)?;

    let hw = query_system_info();
    let mut doc = DmmDocument {
        schema_version: DMM_SCHEMA_VERSION.to_string(),
        source: SourceMetadata {
            file_name: probe.file_name,
            language: req.language.as_iso().to_string(),
            duration_seconds: probe
                .duration_seconds
                .or_else(|| Some(chunk.duration_seconds())),
        },
        status: "success".to_string(),
        warnings,
        stages,
        processing: ProcessingMetadata {
            language: req.language.as_iso().to_string(),
            model_name: engine.model_name().to_string(),
            content_mode: req.mode.as_str().to_string(),
            vram_profile: None,
            bridge_ms: effective_preset.sentence_bridge_ms,
            word_bridge_ms: effective_preset.word_bridge_ms,
            max_lines: effective_preset.subtitle_max_lines.to_string(),
            max_words: req.timing_overrides.max_words.unwrap_or(0).to_string(),
            base_limit: effective_preset.base_char_limit,
            alignment_engine: engine.alignment_engine_name().to_string(),
            device: engine.device_label().to_string(),
            cuda_available: engine.cuda_available(),
            ffmpeg_source: safe_ffmpeg_source.clone(),
            ffmpeg_executable: safe_ffmpeg_source,
            gpu_name: hw.gpu_name,
            compute_type: engine.compute_type().map(str::to_string),
        },
        sentences: branches.sentences,
        words: branches.dmm_words,
        validation: ValidationSummary::default(),
    };

    doc.validate_and_finalize()?;
    check_cancelled(cancel)?;

    // Stage 7: Export
    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "export".to_string(),
        percent: 92.0,
        message: "[EXPORT] Exporting requested formats".to_string(),
    }));
    let export_start = Instant::now();
    let written_paths = whixpi_export::export_all_with_word_srt(
        &doc,
        Some(&branches.word_srt_words),
        &req.formats,
        &output_stem_path,
    )?;
    doc.stages.insert(
        "export".to_string(),
        StageRecord {
            status: "ok".to_string(),
            code: None,
            message: Some(format!("files={}", written_paths.len())),
            duration_ms: Some(
                u64::try_from(export_start.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
        },
    );

    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let output_files: Vec<String> = written_paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    // Allowlist-only structured log (zero transcript text, zero full paths, zero file names).
    tracing::info!(
        event_code = "TRANSCRIBE_DONE",
        job_hash_8hex = %job_tag,
        mode = %req.mode.as_str(),
        file_ext = %file_ext,
        has_non_ascii_path = has_non_ascii_path,
        audio_duration_s = doc.source.duration_seconds.unwrap_or(0.0),
        word_count = doc.words.len(),
        sentence_count = doc.sentences.len(),
        warning_count = doc.warnings.len(),
        duration_ms = elapsed_ms,
        exit_code = 0,
        "pipeline completed"
    );

    let summary = TranscribeSummary {
        job_id: req.job_id.clone(),
        status: doc.status.clone(),
        mode: req.mode,
        duration_seconds: doc.source.duration_seconds,
        speech_segment_count: speech_segments.len(),
        word_count: doc.words.len(),
        sentence_count: doc.sentences.len(),
        warning_count: doc.warnings.len(),
        output_files: output_files.clone(),
        elapsed_ms,
        warnings: doc.warnings.clone(),
    };

    on_event(EngineEvent::Progress(JobProgress {
        job_id: req.job_id.clone(),
        stage: "done".to_string(),
        percent: 100.0,
        message: "[DONE] Transcription completed".to_string(),
    }));

    on_event(EngineEvent::Completed {
        job_id: req.job_id.clone(),
        output_files,
        word_count: doc.words.len(),
        sentence_count: doc.sentences.len(),
        duration_ms: elapsed_ms,
    });

    Ok(TranscribeResult {
        summary,
        document: doc,
    })
}

/// Parses a `start:end` time window in seconds.
pub fn parse_range(raw: &str) -> Result<(f64, f64)> {
    let mut parts = raw.split(':');
    let start_s = parts
        .next()
        .ok_or_else(|| WhixpiError::InvalidInput("range must be start:end".to_string()))?;
    let end_s = parts
        .next()
        .ok_or_else(|| WhixpiError::InvalidInput("range must be start:end".to_string()))?;
    if parts.next().is_some() {
        return Err(WhixpiError::InvalidInput(
            "range must contain exactly one ':' separator".to_string(),
        ));
    }
    let start: f64 = start_s
        .trim()
        .parse()
        .map_err(|_| WhixpiError::InvalidInput(format!("invalid range start '{start_s}'")))?;
    let end: f64 = end_s
        .trim()
        .parse()
        .map_err(|_| WhixpiError::InvalidInput(format!("invalid range end '{end_s}'")))?;
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end < start {
        return Err(WhixpiError::InvalidInput(
            "range requires finite non-negative start <= end".to_string(),
        ));
    }
    Ok((start, end))
}

fn read_bounded_utf8_file(path: &Path, max_bytes: u64, label: &str) -> Result<String> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(WhixpiError::InvalidInput(format!(
            "{label} must be a regular file"
        )));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if (bytes.len() as u64) > max_bytes {
        return Err(WhixpiError::InvalidInput(format!(
            "{label} exceeds maximum allowed size of {max_bytes} bytes"
        )));
    }
    String::from_utf8(bytes)
        .map_err(|_| WhixpiError::InvalidInput(format!("{label} is not valid UTF-8")))
}

/// Loads a DMM timing JSON file (stripping an unexpected leading BOM on read only).
pub fn load_timing_doc(path: &Path) -> Result<DmmDocument> {
    let raw = read_bounded_utf8_file(path, MAX_TIMING_JSON_BYTES, "timing JSON file")?;
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    let mut doc: DmmDocument = serde_json::from_str(trimmed)
        .map_err(|e| WhixpiError::Serialization(format!("invalid DMM timing JSON: {e}")))?;
    doc.validate_and_finalize()?;
    Ok(doc)
}

fn overlaps_range(start: Option<f64>, end: Option<f64>, range: (f64, f64)) -> bool {
    let (rs, re) = range;
    match (start, end) {
        (Some(s), Some(e)) => e >= rs && s <= re,
        (Some(s), None) => s >= rs && s <= re,
        (None, Some(e)) => e >= rs && e <= re,
        (None, None) => false,
    }
}

/// Queries a DMM timing document by substring, alignment_score threshold, and time window.
pub fn query_timing_doc(
    doc: &DmmDocument,
    search: Option<&str>,
    low_confidence: Option<f64>,
    range: Option<(f64, f64)>,
    limit: usize,
) -> Result<QueryResult> {
    if let Some(threshold) = low_confidence
        && (!threshold.is_finite() || !(0.0..=1.0).contains(&threshold))
    {
        return Err(WhixpiError::InvalidInput(
            "low_confidence must be a finite value between 0.0 and 1.0".to_string(),
        ));
    }
    if let Some((s, e)) = range
        && (!s.is_finite() || !e.is_finite() || s < 0.0 || e < s)
    {
        return Err(WhixpiError::InvalidInput(
            "range requires finite non-negative start <= end".to_string(),
        ));
    }

    let needle = search
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(tr_lowercase);

    let matched_words: Vec<WordRecord> = doc
        .words
        .iter()
        .filter(|w| {
            if let Some(r) = range
                && !overlaps_range(w.start, w.end, r)
            {
                return false;
            }
            if let Some(threshold) = low_confidence {
                let is_low = w.alignment_score.is_some_and(|score| score < threshold);
                if !is_low {
                    return false;
                }
            }
            if let Some(ref q) = needle
                && !tr_lowercase(&w.word).contains(q)
            {
                return false;
            }
            true
        })
        .cloned()
        .collect();

    let matched_sentences: Vec<SentenceRecord> = doc
        .sentences
        .iter()
        .filter(|s| {
            if let Some(r) = range
                && !overlaps_range(s.start, s.end, r)
            {
                return false;
            }
            if let Some(ref q) = needle
                && !tr_lowercase(&s.text).contains(q)
            {
                return false;
            }
            if low_confidence.is_some() {
                return match (s.start, s.end) {
                    (Some(ss), Some(se)) if ss.is_finite() && se.is_finite() && se >= ss => {
                        matched_words
                            .iter()
                            .any(|w| overlaps_range(w.start, w.end, (ss, se)))
                    }
                    _ => false,
                };
            }
            true
        })
        .cloned()
        .collect();

    if limit == 0 || limit > MAX_QUERY_LIMIT {
        return Err(WhixpiError::InvalidInput(format!(
            "limit must be between 1 and {MAX_QUERY_LIMIT}"
        )));
    }
    let effective_limit = limit;
    let total_matching_words = matched_words.len();
    let total_matching_sentences = matched_sentences.len();
    let truncated =
        total_matching_words > effective_limit || total_matching_sentences > effective_limit;

    Ok(QueryResult {
        total_words: doc.words.len(),
        total_sentences: doc.sentences.len(),
        total_matching_words,
        total_matching_sentences,
        truncated,
        words: matched_words.into_iter().take(effective_limit).collect(),
        sentences: matched_sentences
            .into_iter()
            .take(effective_limit)
            .collect(),
    })
}

fn derive_stem_from_timing_path(timing_path: &Path) -> Result<String> {
    let raw_stem = timing_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| {
            WhixpiError::InvalidInput("timing file name is not valid UTF-8".to_string())
        })?;
    let stripped = raw_stem
        .strip_suffix("_veri_timing")
        .or_else(|| raw_stem.strip_suffix("_veri"))
        .unwrap_or(raw_stem);
    sanitize_output_stem(stripped)
}

fn timing_overrides_from_processing(
    processing: &ProcessingMetadata,
    preset: &whixpi_core::ModePreset,
) -> TimingOverrides {
    let base_limit = (processing.base_limit > 0 && processing.base_limit != preset.base_char_limit)
        .then_some(processing.base_limit);
    let max_lines = processing.max_lines.trim().parse::<usize>().ok();
    let max_words = processing
        .max_words
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|&n| n > 0);
    TimingOverrides {
        bridge_ms: Some(processing.bridge_ms),
        word_bridge_ms: Some(processing.word_bridge_ms),
        base_limit,
        max_lines,
        max_words,
    }
}

/// Applies word edits to an in-memory DMM document, rebuilds isolated sentence and
/// word-SRT timing branches preserving `doc.processing` timing overrides, and exports
/// all requested formats.
pub fn apply_edits_and_reexport(
    mut doc: DmmDocument,
    edits: &[WordEdit],
    formats: &[OutputFormat],
    output_stem: &Path,
) -> Result<ReexportResult> {
    let applied_edits = doc.apply_word_edits(edits)?;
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
    doc.validate_and_finalize()?;
    let written = whixpi_export::export_all_with_word_srt(
        &doc,
        Some(&branches.word_srt_words),
        formats,
        output_stem,
    )?;
    Ok(ReexportResult {
        status: doc.status,
        applied_edits,
        word_count: doc.words.len(),
        sentence_count: doc.sentences.len(),
        output_files: written
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
    })
}

/// Loads timing JSON and WordEdit JSON from disk, applies edits, and re-exports outputs.
pub fn reexport_timing_doc(
    timing_path: &Path,
    edits_path: &Path,
    formats: &[OutputFormat],
    out_dir: Option<&Path>,
) -> Result<ReexportResult> {
    let doc = load_timing_doc(timing_path)?;
    let raw_edits = read_bounded_utf8_file(edits_path, MAX_AUX_TEXT_FILE_BYTES, "edits JSON file")?;
    let trimmed = raw_edits.strip_prefix('\u{FEFF}').unwrap_or(&raw_edits);
    let edits: Vec<WordEdit> = serde_json::from_str(trimmed)
        .map_err(|e| WhixpiError::Serialization(format!("invalid edits JSON: {e}")))?;

    let target_dir = match out_dir {
        Some(dir) => dir.to_path_buf(),
        None => timing_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
    };
    std::fs::create_dir_all(&target_dir)?;
    let stem = derive_stem_from_timing_path(timing_path)?;
    apply_edits_and_reexport(doc, &edits, formats, &target_dir.join(stem))
}

/// Loads a glossary file from JSON (`Vec<GlossaryEntry>`) or `wrong=correct` plain lines.
pub fn load_glossary_file(path: &Path) -> Result<Vec<GlossaryEntry>> {
    let raw = read_bounded_utf8_file(path, MAX_AUX_TEXT_FILE_BYTES, "glossary file")?;
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw).trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.starts_with('[') {
        let entries: Vec<GlossaryEntry> = serde_json::from_str(trimmed)
            .map_err(|e| WhixpiError::Config(format!("invalid glossary JSON: {e}")))?;
        return Ok(entries);
    }
    let mut entries = Vec::new();
    for (idx, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((wrong, correct)) = line.split_once('=') else {
            return Err(WhixpiError::Config(format!(
                "invalid glossary line {} (expected wrong=correct)",
                idx + 1
            )));
        };
        entries.push(GlossaryEntry {
            wrong: wrong.trim().to_string(),
            correct: correct.trim().to_string(),
            case_sensitive: false,
            whole_word: true,
        });
    }
    Ok(entries)
}

/// Returns true if `key` targets `security.toml` or any privileged policy setting.
#[must_use]
pub fn is_security_locked_key(key: &str) -> bool {
    let norm = key.trim().to_ascii_lowercase().replace('-', "_");
    norm == "mcp"
        || norm.starts_with("mcp_")
        || norm.starts_with("mcp.")
        || norm == "allowed_roots"
        || norm == "allowed_root"
        || norm.starts_with("allowed_roots")
        || norm == "security"
        || norm.starts_with("security_")
        || norm.starts_with("security.")
        || norm == "allow_unverified_local_models"
        || norm == "require_signed_version"
        || norm == "enable_unsafe_trace"
        || norm.contains("redaction")
        || norm.contains("redact")
}

/// Returns true if `key` modifies folder paths, logging/history policy, or network update behavior disallowed from MCP.
#[must_use]
pub fn is_mcp_restricted_key(key: &str) -> bool {
    let norm = key.trim().to_ascii_lowercase().replace('-', "_");
    is_security_locked_key(&norm)
        || matches!(
            norm.as_str(),
            "output_dir_override"
                | "models_dir"
                | "hf_endpoint_override"
                | "check_updates_on_start"
                | "log_level"
                | "history_mode"
        )
}

fn parse_bool(raw: &str) -> Result<bool> {
    let lowered = raw.trim().to_lowercase().replace('\u{0307}', "");
    match lowered.as_str() {
        "true" | "1" | "yes" | "on" | "evet" | "acik" | "açık" | "açik" => Ok(true),
        "false" | "0" | "no" | "off" | "hayir" | "hayır" | "kapali" | "kapalı" => Ok(false),
        other => Err(WhixpiError::InvalidInput(format!(
            "invalid boolean value '{other}' (expected true or false)"
        ))),
    }
}

fn parse_optional_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("none")
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Gets a single `AppConfig` key as JSON (rejects reading hidden fields outside `AppConfig`).
pub fn get_app_config_value(cfg: &AppConfig, key: Option<&str>) -> Result<serde_json::Value> {
    let Some(raw_key) = key else {
        return serde_json::to_value(cfg)
            .map_err(|e| WhixpiError::Serialization(format!("failed to serialize config: {e}")));
    };
    let norm = raw_key.trim().to_ascii_lowercase().replace('-', "_");
    if is_security_locked_key(&norm) {
        return Err(WhixpiError::PrivilegeEscalationBlocked(format!(
            "'{raw_key}' belongs to security.toml and cannot be accessed through config command"
        )));
    }
    let val = serde_json::to_value(cfg)
        .map_err(|e| WhixpiError::Serialization(format!("failed to serialize config: {e}")))?;
    val.get(&norm)
        .cloned()
        .ok_or_else(|| WhixpiError::InvalidInput(format!("unknown config key '{raw_key}'")))
}

/// Mutates a non-security `AppConfig` key and persists `config.toml`.
/// Strictly blocks all `security.toml` keys with `WhixpiError::PrivilegeEscalationBlocked`.
pub fn set_app_config_key(
    paths: &AppPaths,
    cfg: &mut AppConfig,
    key: &str,
    value: &str,
    from_mcp: bool,
) -> Result<()> {
    let norm = key.trim().to_ascii_lowercase().replace('-', "_");
    if is_security_locked_key(&norm) || (from_mcp && is_mcp_restricted_key(&norm)) {
        return Err(WhixpiError::PrivilegeEscalationBlocked(format!(
            "refusing to modify protected policy key '{key}'"
        )));
    }

    match norm.as_str() {
        "ui_language" => {
            let lowered = value.trim().to_lowercase().replace('\u{0307}', "");
            cfg.ui_language = match lowered.as_str() {
                "tr" | "turkish" | "türkçe" => UiLanguage::Tr,
                "en" | "english" => UiLanguage::En,
                other => {
                    return Err(WhixpiError::InvalidInput(format!(
                        "invalid ui_language '{other}' (expected tr or en)"
                    )));
                }
            };
        }
        "ui_theme" => {
            cfg.ui_theme = match value.trim().to_ascii_lowercase().as_str() {
                "dark" => UiTheme::Dark,
                "light" => UiTheme::Light,
                "system" => UiTheme::System,
                other => {
                    return Err(WhixpiError::InvalidInput(format!(
                        "invalid ui_theme '{other}' (expected dark, light, or system)"
                    )));
                }
            };
        }
        "default_mode" => {
            cfg.default_mode = value.parse::<ContentMode>()?;
        }
        "default_model" => {
            let opt = parse_optional_string(value);
            if let Some(ref model_id) = opt {
                if model_id.eq_ignore_ascii_case("auto") {
                    cfg.default_model = None;
                } else {
                    let catalog = whixpi_models::builtin_catalog();
                    let found_asr = catalog.iter().any(|entry| {
                        entry.id == model_id.as_str()
                            && entry.kind.to_ascii_lowercase().contains("asr")
                    });
                    if !found_asr {
                        return Err(WhixpiError::InvalidInput(format!(
                            "unknown or non-ASR default_model '{model_id}'"
                        )));
                    }
                    cfg.default_model = Some(model_id.clone());
                }
            } else {
                cfg.default_model = None;
            }
        }
        "default_formats" => {
            let trimmed = value.trim();
            if trimmed.starts_with('[') {
                let parsed: Vec<OutputFormat> = serde_json::from_str(trimmed).map_err(|e| {
                    WhixpiError::InvalidInput(format!("invalid default_formats JSON: {e}"))
                })?;
                if parsed.is_empty() {
                    return Err(WhixpiError::InvalidInput(
                        "default_formats cannot be empty".to_string(),
                    ));
                }
                cfg.default_formats = parsed;
            } else {
                let tokens: Vec<String> = trimmed
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                cfg.default_formats = crate::cli::parse_output_formats(&tokens, &[])?;
                if cfg.default_formats.is_empty() {
                    return Err(WhixpiError::InvalidInput(
                        "default_formats cannot be empty".to_string(),
                    ));
                }
            }
        }
        "output_dir_override" => {
            cfg.output_dir_override = parse_optional_string(value);
        }
        "models_dir" => {
            cfg.models_dir = parse_optional_string(value);
        }
        "log_level" => {
            cfg.log_level = match value.trim().to_ascii_lowercase().as_str() {
                "off" => LogLevel::Off,
                "error_only" | "error" => LogLevel::ErrorOnly,
                "normal" => LogLevel::Normal,
                "verbose" => LogLevel::Verbose,
                other => {
                    return Err(WhixpiError::InvalidInput(format!(
                        "invalid log_level '{other}' (expected off, error_only, normal, or verbose)"
                    )));
                }
            };
        }
        "history_mode" => {
            cfg.history_mode = match value.trim().to_ascii_lowercase().as_str() {
                "session_ram_only" | "ram" => HistoryMode::SessionRamOnly,
                "local_recent20" | "local_recent_20" | "recent20" => HistoryMode::LocalRecent20,
                other => {
                    return Err(WhixpiError::InvalidInput(format!(
                        "invalid history_mode '{other}' (expected session_ram_only or local_recent20)"
                    )));
                }
            };
        }
        "check_updates_on_start" => {
            cfg.check_updates_on_start = parse_bool(value)?;
        }
        "enable_diarization" => {
            cfg.enable_diarization = parse_bool(value)?;
        }
        "hf_endpoint_override" => {
            let opt = parse_optional_string(value);
            if let Some(ref url) = opt
                && !url.starts_with("https://")
            {
                return Err(WhixpiError::SecurityViolation(
                    "hf_endpoint_override must use https://".to_string(),
                ));
            }
            cfg.hf_endpoint_override = opt;
        }
        "glossary" => {
            let entries: Vec<GlossaryEntry> = serde_json::from_str(value)
                .map_err(|e| WhixpiError::InvalidInput(format!("invalid glossary JSON: {e}")))?;
            cfg.glossary = entries;
        }
        "glossary_add" => {
            let entry = if value.trim().starts_with('{') {
                serde_json::from_str::<GlossaryEntry>(value).map_err(|e| {
                    WhixpiError::InvalidInput(format!("invalid glossary_add JSON: {e}"))
                })?
            } else {
                let Some((wrong, correct)) = value.split_once('=') else {
                    return Err(WhixpiError::InvalidInput(
                        "glossary_add expects JSON object or wrong=correct".to_string(),
                    ));
                };
                GlossaryEntry {
                    wrong: wrong.trim().to_string(),
                    correct: correct.trim().to_string(),
                    case_sensitive: false,
                    whole_word: true,
                }
            };
            if entry.wrong.trim().is_empty() || entry.correct.trim().is_empty() {
                return Err(WhixpiError::InvalidInput(
                    "glossary entry wrong and correct fields must be non-empty".to_string(),
                ));
            }
            let target = tr_lowercase(&entry.wrong);
            cfg.glossary.retain(|e| tr_lowercase(&e.wrong) != target);
            cfg.glossary.push(entry);
        }
        "glossary_remove" => {
            let target = tr_lowercase(value.trim());
            let before = cfg.glossary.len();
            cfg.glossary.retain(|e| tr_lowercase(&e.wrong) != target);
            if cfg.glossary.len() == before {
                return Err(WhixpiError::InvalidInput(format!(
                    "glossary entry '{value}' not found"
                )));
            }
        }
        other => {
            return Err(WhixpiError::InvalidInput(format!(
                "unknown config key '{other}'"
            )));
        }
    }

    save_app_config(paths, cfg)
}

/// Writes UTF-8 (no BOM) text using the platform AV-retry atomic writer.
pub fn write_text_atomic(path: &Path, content: &str) -> Result<()> {
    atomic_write_with_retry(path, content.as_bytes())
}

fn emit_json_line(stdout: &mut impl Write, event: &EngineEvent) -> Result<()> {
    let json = serde_json::to_string(event)
        .map_err(|e| WhixpiError::Serialization(format!("failed to serialize EngineEvent: {e}")))?;
    writeln!(stdout, "{json}")?;
    stdout.flush()?;
    Ok(())
}

fn emit_json_line_locked<W: Write>(stdout: &Arc<Mutex<W>>, event: &EngineEvent) -> Result<()> {
    let mut guard = stdout
        .lock()
        .map_err(|_| WhixpiError::Platform("IPC stdout mutex poisoned".to_string()))?;
    emit_json_line(&mut *guard, event)
}

struct ActiveIpcJob {
    job_id: String,
    cancel_flag: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

fn serve_ipc_with_runner<R, W, F>(
    paths: &AppPaths,
    mut reader: R,
    writer: W,
    runner: F,
) -> Result<()>
where
    R: BufRead,
    W: Write + Send + 'static,
    F: Fn(&TranscribeRequest, &AtomicBool, &mut dyn FnMut(EngineEvent)) -> Result<()>
        + Send
        + Sync
        + 'static,
{
    let stdout = Arc::new(Mutex::new(writer));
    let runner = Arc::new(runner);
    let mut active_job: Option<ActiveIpcJob> = None;

    loop {
        let line = match read_line_bounded(&mut reader, MAX_STDIO_LINE_BYTES)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLong => {
                emit_json_line_locked(
                    &stdout,
                    &EngineEvent::Failed {
                        job_id: "unknown".to_string(),
                        exit_code: 2,
                        error: format!(
                            "[IPC_LIMIT] request line exceeds maximum allowed size of {MAX_STDIO_LINE_BYTES} bytes"
                        ),
                    },
                )?;
                continue;
            }
            BoundedLine::InvalidUtf8 => {
                emit_json_line_locked(
                    &stdout,
                    &EngineEvent::Failed {
                        job_id: "unknown".to_string(),
                        exit_code: 2,
                        error: "[IPC_UTF8] request line contains invalid UTF-8".to_string(),
                    },
                )?;
                continue;
            }
            BoundedLine::Line(l) => l,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd: EngineCommand = match serde_json::from_str(trimmed) {
            Ok(c) => c,
            Err(err) => {
                emit_json_line_locked(
                    &stdout,
                    &EngineEvent::Failed {
                        job_id: "unknown".to_string(),
                        exit_code: 2,
                        error: whixpi_log::sanitize_line(&format!(
                            "[IPC_PARSE] invalid EngineCommand: {err}"
                        )),
                    },
                )?;
                continue;
            }
        };

        match cmd {
            EngineCommand::Ping => {
                emit_json_line_locked(
                    &stdout,
                    &EngineEvent::Pong {
                        version: env!("CARGO_PKG_VERSION").to_string(),
                    },
                )?;
            }
            EngineCommand::Cancel { job_id } => {
                let matched_active = active_job.as_ref().is_some_and(|job| job.job_id == job_id);
                if matched_active {
                    if let Some(ref job) = active_job {
                        job.cancel_flag.store(true, Ordering::Release);
                    }
                    if active_job.as_ref().is_some_and(|job| {
                        job.done.load(Ordering::Acquire) || job.handle.is_finished()
                    }) && let Some(finished) = active_job.take()
                    {
                        let _ = finished.handle.join();
                    }
                } else {
                    emit_json_line_locked(&stdout, &EngineEvent::Cancelled { job_id })?;
                }
            }
            EngineCommand::Transcribe {
                job_id,
                input_path,
                output_dir,
                mode,
                formats,
                language,
                model_id,
                timing_overrides,
            } => {
                if active_job
                    .as_ref()
                    .is_some_and(|job| job.done.load(Ordering::Acquire) || job.handle.is_finished())
                    && let Some(finished) = active_job.take()
                {
                    let _ = finished.handle.join();
                }

                if active_job.is_some() {
                    emit_json_line_locked(
                        &stdout,
                        &EngineEvent::Failed {
                            job_id,
                            exit_code: WhixpiError::EngineBusy.exit_code(),
                            error: WhixpiError::EngineBusy.to_string(),
                        },
                    )?;
                    continue;
                }

                let resolved_language =
                    match language.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(raw) => match crate::cli::parse_language_code(raw) {
                            Ok(code) => code,
                            Err(err) => {
                                emit_json_line_locked(
                                    &stdout,
                                    &EngineEvent::Failed {
                                        job_id,
                                        exit_code: err.exit_code(),
                                        error: whixpi_log::sanitize_line(&err.to_string()),
                                    },
                                )?;
                                continue;
                            }
                        },
                        None => LanguageCode::Tr,
                    };
                let resolved_model_id = model_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                let cfg = whixpi_platform::load_app_config(paths).unwrap_or_default();
                let req = TranscribeRequest {
                    job_id: job_id.clone(),
                    input_path: PathBuf::from(input_path),
                    output_dir: output_dir.map(PathBuf::from),
                    mode,
                    language: resolved_language,
                    formats,
                    glossary: cfg.glossary,
                    timing_overrides: timing_overrides.unwrap_or_default(),
                    model_id: resolved_model_id,
                };

                let cancel_flag = Arc::new(AtomicBool::new(false));
                let done = Arc::new(AtomicBool::new(false));

                let worker_stdout = Arc::clone(&stdout);
                let worker_runner = Arc::clone(&runner);
                let worker_cancel = Arc::clone(&cancel_flag);
                let worker_done = Arc::clone(&done);
                let worker_cancelled_emitted = AtomicBool::new(false);
                let worker_job_id = job_id.clone();

                let handle = thread::spawn(move || {
                    let mut on_event = |ev: EngineEvent| {
                        if matches!(ev, EngineEvent::Cancelled { .. }) {
                            worker_cancelled_emitted.store(true, Ordering::Release);
                        }
                        let _ = emit_json_line_locked(&worker_stdout, &ev);
                    };
                    let result = worker_runner(&req, &worker_cancel, &mut on_event);
                    match result {
                        Ok(()) => {}
                        Err(WhixpiError::Cancelled) => {
                            if !worker_cancelled_emitted.swap(true, Ordering::AcqRel) {
                                let _ = emit_json_line_locked(
                                    &worker_stdout,
                                    &EngineEvent::Cancelled {
                                        job_id: worker_job_id,
                                    },
                                );
                            }
                        }
                        Err(err) => {
                            let _ = emit_json_line_locked(
                                &worker_stdout,
                                &EngineEvent::Failed {
                                    job_id: worker_job_id,
                                    exit_code: err.exit_code(),
                                    error: whixpi_log::sanitize_line(&err.to_string()),
                                },
                            );
                        }
                    }
                    worker_done.store(true, Ordering::Release);
                });

                active_job = Some(ActiveIpcJob {
                    job_id,
                    cancel_flag,
                    done,
                    handle,
                });
            }
        }
    }

    // Shutdown (stdin EOF): cancel any active job and wait cleanly for it to exit.
    if let Some(active) = active_job.take() {
        active.cancel_flag.store(true, Ordering::Release);
        let _ = active.handle.join();
    }

    Ok(())
}

/// Runs the Tauri GUI <-> engine stdin/stdout JSON Lines loop (zero listening network ports).
/// Transcription runs on a dedicated worker thread so `Ping` and `Cancel` stay responsive.
pub fn serve_ipc_stdio(paths: &AppPaths) -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let worker_paths = paths.clone();
    serve_ipc_with_runner(paths, stdin.lock(), stdout, move |req, cancel, on_event| {
        let cfg = whixpi_platform::load_app_config(&worker_paths).unwrap_or_default();
        let sec = whixpi_platform::load_security_config(&worker_paths).unwrap_or_default();
        let mut engine = crate::live_engine::auto_select_engine_checked(
            &worker_paths,
            &cfg,
            &sec,
            req.model_id.as_deref(),
            true,
        )?;
        run_transcribe_pipeline(req, engine.as_mut(), Some(cancel), on_event).map(|_| ())
    })
}

#[cfg(test)]
pub(crate) static PIPELINE_TEST_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::TimingStatus;

    fn sample_doc() -> DmmDocument {
        DmmDocument {
            schema_version: DMM_SCHEMA_VERSION.to_string(),
            source: SourceMetadata {
                file_name: "ornek.mp4".to_string(),
                language: "tr".to_string(),
                duration_seconds: Some(10.0),
            },
            status: "success".to_string(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".to_string(),
                model_name: "test-model".to_string(),
                content_mode: "video".to_string(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".to_string(),
                max_words: "0".to_string(),
                base_limit: 75,
                alignment_engine: "test-align".to_string(),
                device: "cpu".to_string(),
                cuda_available: false,
                ffmpeg_source: "symphonia_native".to_string(),
                ffmpeg_executable: "symphonia_native".to_string(),
                gpu_name: None,
                compute_type: None,
            },
            sentences: vec![
                SentenceRecord {
                    id: 1,
                    text: "İstanbul bugün çok sakin.".to_string(),
                    start: Some(0.0),
                    end: Some(2.4),
                    speaker: None,
                },
                SentenceRecord {
                    id: 2,
                    text: "Işıklar akşam açıldı.".to_string(),
                    start: Some(5.0),
                    end: Some(7.2),
                    speaker: None,
                },
            ],
            words: vec![
                WordRecord::from_raw(1, "İstanbul".to_string(), Some(0.0), Some(0.6), Some(0.95)),
                WordRecord::from_raw(2, "bugün".to_string(), Some(0.7), Some(1.1), Some(0.61)),
                WordRecord::from_raw(3, "ışıklar".to_string(), Some(5.0), Some(5.8), Some(0.45)),
                WordRecord::from_raw(4, "açıldı.".to_string(), Some(6.0), Some(7.2), Some(0.92)),
            ],
            validation: ValidationSummary::default(),
        }
    }

    #[test]
    fn query_timing_doc_filters_search_confidence_and_range()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = sample_doc();
        doc.validate_and_finalize()?;

        let q_tr = query_timing_doc(&doc, Some("istanbul"), None, None, 50)?;
        assert_eq!(q_tr.total_matching_words, 1);
        assert_eq!(q_tr.words.first().map(|w| w.id), Some(1));

        let q_low = query_timing_doc(&doc, None, Some(0.7), None, 50)?;
        assert_eq!(q_low.total_matching_words, 2);

        let q_rng = query_timing_doc(&doc, None, None, Some((4.5, 6.2)), 50)?;
        assert_eq!(q_rng.total_matching_words, 2);
        assert_eq!(q_rng.total_matching_sentences, 1);

        let q_tr_i = query_timing_doc(&doc, Some("IŞIK"), None, None, 50)?;
        assert_eq!(q_tr_i.total_matching_words, 1);
        assert_eq!(q_tr_i.words.first().map(|w| w.id), Some(3));
        Ok(())
    }

    #[test]
    fn query_timing_doc_truncates_and_rejects_bad_params()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut doc = sample_doc();
        doc.validate_and_finalize()?;
        let limited = query_timing_doc(&doc, None, None, None, 1)?;
        assert!(limited.truncated);
        assert_eq!(limited.words.len(), 1);
        assert_eq!(limited.total_matching_words, 4);

        assert!(matches!(
            query_timing_doc(&doc, None, Some(1.5), None, 10),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_range("10:2"),
            Err(WhixpiError::InvalidInput(_))
        ));
        Ok(())
    }

    #[test]
    fn reexport_timing_doc_applies_edits_and_writes_outputs()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut doc = sample_doc();
        doc.validate_and_finalize()?;

        let timing_path = dir.path().join("demo_veri_timing.json");
        let edits_path = dir.path().join("edits.json");
        std::fs::write(&timing_path, serde_json::to_string_pretty(&doc)?)?;
        let edits = vec![WordEdit {
            word_id: 2,
            new_word: "yarın".to_string(),
            new_start: Some(0.68),
            new_end: Some(1.12),
        }];
        std::fs::write(&edits_path, serde_json::to_string_pretty(&edits)?)?;

        let result = reexport_timing_doc(
            &timing_path,
            &edits_path,
            &[
                OutputFormat::DmmPackage,
                OutputFormat::PlainTxt,
                OutputFormat::SentenceSrt,
                OutputFormat::WordSrt,
            ],
            Some(dir.path()),
        )?;
        assert_eq!(result.applied_edits, 1);
        assert_eq!(result.word_count, 4);
        assert!(!result.output_files.is_empty());

        let reloaded = load_timing_doc(&timing_path)?;
        assert_eq!(
            reloaded.words.get(1).map(|w| w.word.as_str()),
            Some("yarın")
        );
        assert_eq!(
            reloaded.words.get(1).map(|w| w.timing_status),
            Some(TimingStatus::Timed)
        );
        assert!(
            reloaded.sentences.iter().any(|s| s.text.contains("yarın")),
            "expected rebuilt sentences to contain updated word 'yarın'"
        );
        assert!(
            reloaded.sentences.iter().all(|s| !s.text.contains("bugün")),
            "expected rebuilt sentences not to contain stale word 'bugün'"
        );

        let cumle_srt = std::fs::read_to_string(dir.path().join("demo_cumle.srt"))?;
        assert!(
            cumle_srt.contains("yarın"),
            "expected demo_cumle.srt to contain updated word 'yarın': {cumle_srt}"
        );
        assert!(
            !cumle_srt.contains("bugün"),
            "expected demo_cumle.srt not to contain stale word 'bugün': {cumle_srt}"
        );
        let kelime_srt = std::fs::read_to_string(dir.path().join("demo_kelime.srt"))?;
        assert!(
            kelime_srt.contains("yarın"),
            "expected demo_kelime.srt to contain updated word 'yarın': {kelime_srt}"
        );
        Ok(())
    }

    #[test]
    fn security_locked_keys_are_blocked_in_cli_and_mcp()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let mut cfg = AppConfig::default();

        for key in [
            "mcp_enabled",
            "mcp_allow_config_glossary",
            "mcp.enabled",
            "allowed_roots",
            "security_version",
            "security.toml",
            "log_redaction",
            "allow_unverified_local_models",
        ] {
            let err = set_app_config_key(&paths, &mut cfg, key, "true", false);
            assert!(matches!(
                err,
                Err(WhixpiError::PrivilegeEscalationBlocked(_))
            ));
        }

        // Folder, logging/history policy, and update-check overrides are blocked from MCP specifically.
        for key in [
            "models_dir",
            "output_dir_override",
            "hf_endpoint_override",
            "check_updates_on_start",
            "log_level",
            "history_mode",
        ] {
            let err = set_app_config_key(&paths, &mut cfg, key, "true", true);
            assert!(matches!(
                err,
                Err(WhixpiError::PrivilegeEscalationBlocked(_))
            ));
        }

        set_app_config_key(&paths, &mut cfg, "default_mode", "podcast", true)?;
        assert_eq!(cfg.default_mode, ContentMode::Podcast);

        // Local CLI (from_mcp = false) can still configure history_mode cleanly.
        set_app_config_key(&paths, &mut cfg, "history_mode", "local_recent20", false)?;
        assert_eq!(cfg.history_mode, HistoryMode::LocalRecent20);
        let serialized_hm = get_app_config_value(&cfg, Some("history_mode"))?;
        assert_eq!(serialized_hm, serde_json::json!("local_recent20"));
        set_app_config_key(&paths, &mut cfg, "history_mode", "local_recent_20", false)?;
        assert_eq!(cfg.history_mode, HistoryMode::LocalRecent20);
        set_app_config_key(&paths, &mut cfg, "history_mode", "session_ram_only", false)?;
        assert_eq!(cfg.history_mode, HistoryMode::SessionRamOnly);

        let custom_models = dir.path().join("custom_models");
        cfg.models_dir = Some(custom_models.to_string_lossy().into_owned());
        assert_eq!(resolve_models_dir(&paths, &cfg), custom_models);
        cfg.models_dir = Some("   ".to_string());
        assert_eq!(resolve_models_dir(&paths, &cfg), paths.models_dir);
        cfg.models_dir = None;
        assert_eq!(resolve_models_dir(&paths, &cfg), paths.models_dir);
        Ok(())
    }

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| io::Error::other("buffer mutex poisoned"))?;
            guard.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn serve_ipc_cancels_running_job_without_blocking_stdin()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let input = [
            r#"{"type":"transcribe","job_id":"job-1","input_path":"sample.wav","output_dir":null,"mode":"video","formats":["plain_txt"]}"#,
            r#"{"type":"ping"}"#,
            r#"{"type":"cancel","job_id":"job-1"}"#,
        ]
        .join("\n");

        let out_buf = SharedBuf::default();
        let out_reader = out_buf.clone();
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_worker = Arc::clone(&saw_cancel);

        serve_ipc_with_runner(
            &paths,
            io::Cursor::new(input),
            out_buf,
            move |req, cancel, on_event| {
                on_event(EngineEvent::Started {
                    job_id: req.job_id.clone(),
                    mode: req.mode,
                });
                let deadline = Instant::now() + std::time::Duration::from_secs(3);
                while !cancel.load(Ordering::Acquire) {
                    if Instant::now() >= deadline {
                        return Ok(());
                    }
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                saw_cancel_worker.store(true, Ordering::Release);
                Err(WhixpiError::Cancelled)
            },
        )?;

        assert!(
            saw_cancel.load(Ordering::Acquire),
            "worker thread must observe live Cancel flag"
        );
        let raw_bytes = out_reader
            .0
            .lock()
            .map_err(|_| "buffer mutex poisoned")?
            .clone();
        let text = String::from_utf8(raw_bytes)?;
        let events: Vec<EngineEvent> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;

        assert!(events.iter().any(|e| matches!(e, EngineEvent::Pong { .. })));
        let cancelled_count = events
            .iter()
            .filter(|e| matches!(e, EngineEvent::Cancelled { job_id } if job_id == "job-1"))
            .count();
        assert_eq!(cancelled_count, 1, "expected exactly one Cancelled event");
        Ok(())
    }

    #[test]
    fn serve_ipc_eof_cancels_and_joins_active_job()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let input = r#"{"type":"transcribe","job_id":"job-eof","input_path":"a.wav","output_dir":null,"mode":"video","formats":["plain_txt"]}"#;
        let out_buf = SharedBuf::default();
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let saw_cancel_worker = Arc::clone(&saw_cancel);

        serve_ipc_with_runner(
            &paths,
            io::Cursor::new(input),
            out_buf,
            move |_req, cancel, _on_event| {
                let deadline = Instant::now() + std::time::Duration::from_secs(3);
                while !cancel.load(Ordering::Acquire) {
                    if Instant::now() >= deadline {
                        return Ok(());
                    }
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                saw_cancel_worker.store(true, Ordering::Release);
                Err(WhixpiError::Cancelled)
            },
        )?;

        assert!(
            saw_cancel.load(Ordering::Acquire),
            "shutdown on EOF must cancel and join active job"
        );
        Ok(())
    }

    struct MockMultiWordEngine {
        words: Vec<WordRecord>,
    }

    impl PipelineEngine for MockMultiWordEngine {
        fn model_name(&self) -> &'static str {
            "mock-multiword-asr"
        }

        fn alignment_engine_name(&self) -> &'static str {
            "mock-align"
        }

        fn device_label(&self) -> &'static str {
            "cpu"
        }

        fn cuda_available(&self) -> bool {
            false
        }

        fn compute_type(&self) -> Option<&'static str> {
            None
        }

        fn run_asr_and_align(
            &mut self,
            _chunk: &AudioChunk,
            _speech_segments: &[SpeechSegment],
            _language: LanguageCode,
            _mode: ContentMode,
        ) -> Result<(Vec<WordRecord>, Option<f32>)> {
            Ok((self.words.clone(), Some(0.01)))
        }
    }

    fn write_test_tone_wav(path: &Path, duration_secs: f64) -> io::Result<()> {
        let sample_rate: u32 = 16_000;
        let num_samples = (duration_secs * f64::from(sample_rate)) as usize;
        let data_bytes = (num_samples * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16_u32.to_le_bytes());
        buf.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&1_u16.to_le_bytes()); // mono
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        buf.extend_from_slice(&2_u16.to_le_bytes());
        buf.extend_from_slice(&16_u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..num_samples {
            let t = (i as f64) / f64::from(sample_rate);
            let sample = (t * 440.0 * std::f64::consts::TAU).sin() * 12_000.0;
            buf.extend_from_slice(&(sample as i16).to_le_bytes());
        }
        std::fs::write(path, buf)
    }

    #[test]
    fn pipeline_stage5_multiword_nlp_and_timing_overrides_work_end_to_end()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _pipeline_guard = PIPELINE_TEST_LOCK.blocking_lock();
        let dir = tempfile::tempdir()?;
        let wav_path = dir.path().join("tone.wav");
        let out_dir = dir.path().join("out");
        write_test_tone_wav(&wav_path, 4.0)?;

        let mut engine = MockMultiWordEngine {
            words: vec![
                WordRecord::from_raw(1, "cloud".into(), Some(0.10), Some(0.40), Some(0.90)),
                WordRecord::from_raw(2, "desktop".into(), Some(0.45), Some(0.85), Some(0.92)),
                WordRecord::from_raw(3, "yüzde".into(), Some(0.90), Some(1.20), Some(0.88)),
                WordRecord::from_raw(4, "yirmi".into(), Some(1.22), Some(1.60), Some(0.85)),
                WordRecord::from_raw(5, "madem".into(), Some(1.65), Some(2.00), Some(0.91)),
                WordRecord::from_raw(6, "ki".into(), Some(2.02), Some(2.20), Some(0.87)),
                WordRecord::from_raw(7, "herşey".into(), Some(2.30), Some(2.90), Some(0.93)),
            ],
        };

        let req = TranscribeRequest {
            job_id: "job-nlp-01".to_string(),
            input_path: wav_path,
            output_dir: Some(out_dir),
            mode: ContentMode::Video,
            language: LanguageCode::Tr,
            formats: vec![OutputFormat::DmmPackage, OutputFormat::SentenceSrt],
            glossary: vec![GlossaryEntry {
                wrong: "cloud desktop".to_string(),
                correct: "Claude Desktop".to_string(),
                case_sensitive: false,
                whole_word: true,
            }],
            timing_overrides: TimingOverrides {
                bridge_ms: Some(60),
                word_bridge_ms: Some(25),
                base_limit: Some(40),
                max_lines: Some(1),
                max_words: Some(2),
            },
            model_id: None,
        };

        let result = run_transcribe_pipeline(&req, &mut engine, None, |_| {})?;
        let words: Vec<&str> = result
            .document
            .words
            .iter()
            .map(|w| w.word.as_str())
            .collect();
        assert_eq!(
            words,
            vec!["Claude", "Desktop", "%20", "mademki", "her", "şey"]
        );
        assert!(
            result.document.words.iter().all(|w| !w.word.contains(' ')),
            "no WordRecord may contain whitespace"
        );
        // Verify ProcessingMetadata reflects effective overrides honestly.
        let p = &result.document.processing;
        assert_eq!(p.bridge_ms, 60);
        assert_eq!(p.word_bridge_ms, 25);
        assert_eq!(p.base_limit, 40);
        assert_eq!(p.max_lines, "1");
        assert_eq!(p.max_words, "2");
        assert!(
            result
                .document
                .sentences
                .iter()
                .all(|s| s.text.split_whitespace().count() <= 2),
            "max_words=2 override must cap every sentence: {:?}",
            result.document.sentences
        );
        Ok(())
    }

    #[test]
    fn bounded_line_reader_rejects_oversized_lines_and_recovers()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let exact = format!("{}\n", "a".repeat(16));
        let mut cursor_exact = io::Cursor::new(exact.into_bytes());
        assert_eq!(
            read_line_bounded(&mut cursor_exact, 16)?,
            BoundedLine::Line("a".repeat(16))
        );
        assert_eq!(read_line_bounded(&mut cursor_exact, 16)?, BoundedLine::Eof);

        // Oversized line (> 1 MiB) followed by a valid ping command.
        let mut stream = Vec::with_capacity(MAX_STDIO_LINE_BYTES + 128);
        stream.extend(std::iter::repeat_n(b'x', MAX_STDIO_LINE_BYTES + 64));
        stream.extend_from_slice(b"\n{\"type\":\"ping\"}\n");

        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let out_buf = SharedBuf::default();
        let out_reader = out_buf.clone();

        serve_ipc_with_runner(&paths, io::Cursor::new(stream), out_buf, |_, _, _| Ok(()))?;

        let raw_bytes = out_reader
            .0
            .lock()
            .map_err(|_| "buffer mutex poisoned")?
            .clone();
        let text = String::from_utf8(raw_bytes)?;
        let events: Vec<EngineEvent> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0],
            EngineEvent::Failed { exit_code: 2, .. }
        ));
        assert!(matches!(events[1], EngineEvent::Pong { .. }));
        Ok(())
    }

    #[test]
    fn bounded_line_reader_handles_exact_crlf_and_invalid_utf8_recovery()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Exact max_bytes + CRLF must NOT falsely overflow by 1 byte.
        let exact_crlf = format!("{}\r\n", "b".repeat(16));
        let mut cursor_crlf = io::Cursor::new(exact_crlf.into_bytes());
        assert_eq!(
            read_line_bounded(&mut cursor_crlf, 16)?,
            BoundedLine::Line("b".repeat(16))
        );
        assert_eq!(read_line_bounded(&mut cursor_crlf, 16)?, BoundedLine::Eof);

        // One byte over max_bytes even with CRLF must still be TooLong.
        let over_crlf = format!("{}\r\n", "b".repeat(17));
        let mut cursor_over = io::Cursor::new(over_crlf.into_bytes());
        assert_eq!(
            read_line_bounded(&mut cursor_over, 16)?,
            BoundedLine::TooLong
        );

        // Double trailing CR where content + first CR exceeds max_bytes must be TooLong.
        let double_cr = format!("{}\r\r\n", "b".repeat(16));
        let mut cursor_dcr = io::Cursor::new(double_cr.into_bytes());
        assert_eq!(
            read_line_bounded(&mut cursor_dcr, 16)?,
            BoundedLine::TooLong
        );

        // Invalid UTF-8 line returns Failed and loop continues cleanly to next valid command.
        let mut stream = Vec::new();
        stream.extend_from_slice(b"{\"bad\":\xFF\xFE}\n");
        stream.extend_from_slice(b"{\"type\":\"ping\"}\r\n");

        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let out_buf = SharedBuf::default();
        let out_reader = out_buf.clone();
        serve_ipc_with_runner(&paths, io::Cursor::new(stream), out_buf, |_, _, _| Ok(()))?;

        let raw_bytes = out_reader
            .0
            .lock()
            .map_err(|_| "buffer mutex poisoned")?
            .clone();
        let text = String::from_utf8(raw_bytes)?;
        let events: Vec<EngineEvent> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events[0],
            EngineEvent::Failed { exit_code: 2, .. }
        ));
        assert!(matches!(events[1], EngineEvent::Pong { .. }));
        Ok(())
    }

    #[test]
    fn serve_ipc_parses_legacy_and_extended_transcribe_commands()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().to_path_buf(),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };

        let captured = Arc::new(Mutex::new(Vec::<TranscribeRequest>::new()));
        let captured_worker = Arc::clone(&captured);

        // 1. Legacy JSON (no language, model_id, timing_overrides).
        let legacy_input = r#"{"type":"transcribe","job_id":"job-legacy","input_path":"a.wav","output_dir":null,"mode":"video","formats":["plain_txt"]}"#;
        serve_ipc_with_runner(
            &paths,
            io::Cursor::new(legacy_input),
            SharedBuf::default(),
            move |req, _, _| {
                if let Ok(mut guard) = captured_worker.lock() {
                    guard.push(req.clone());
                }
                Ok(())
            },
        )?;

        // 2. Extended JSON (language, model_id, timing_overrides) + invalid language rejected cleanly.
        let captured_worker2 = Arc::clone(&captured);
        let extended_input = [
            r#"{"type":"transcribe","job_id":"job-bad-lang","input_path":"b.wav","output_dir":null,"mode":"podcast","formats":["plain_txt"],"language":"de"}"#,
            r#"{"type":"transcribe","job_id":"job-ext","input_path":"c.wav","output_dir":"out","mode":"podcast","formats":["sentence_srt"],"language":"en","model_id":"bitig-large-v1.0-q5_0","timing_overrides":{"bridge_ms":80,"word_bridge_ms":20,"base_limit":42,"max_lines":1,"max_words":4}}"#,
        ]
        .join("\n");
        let out_buf = SharedBuf::default();
        let out_reader = out_buf.clone();
        serve_ipc_with_runner(
            &paths,
            io::Cursor::new(extended_input),
            out_buf,
            move |req, _, _| {
                if let Ok(mut guard) = captured_worker2.lock() {
                    guard.push(req.clone());
                }
                Ok(())
            },
        )?;

        let reqs = captured.lock().map_err(|_| "captured mutex poisoned")?;
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].job_id, "job-legacy");
        assert_eq!(reqs[0].language, LanguageCode::Tr);
        assert_eq!(reqs[0].model_id, None);
        assert_eq!(reqs[0].timing_overrides, TimingOverrides::default());

        assert_eq!(reqs[1].job_id, "job-ext");
        assert_eq!(reqs[1].language, LanguageCode::En);
        assert_eq!(reqs[1].model_id.as_deref(), Some("bitig-large-v1.0-q5_0"));
        assert_eq!(reqs[1].timing_overrides.bridge_ms, Some(80));
        assert_eq!(reqs[1].timing_overrides.word_bridge_ms, Some(20));
        assert_eq!(reqs[1].timing_overrides.base_limit, Some(42));
        assert_eq!(reqs[1].timing_overrides.max_lines, Some(1));
        assert_eq!(reqs[1].timing_overrides.max_words, Some(4));

        let raw_bytes = out_reader
            .0
            .lock()
            .map_err(|_| "buffer mutex poisoned")?
            .clone();
        let events: Vec<EngineEvent> = String::from_utf8(raw_bytes)?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert!(matches!(
            events.first(),
            Some(EngineEvent::Failed { job_id, exit_code: 2, .. }) if job_id == "job-bad-lang"
        ));
        Ok(())
    }

    #[test]
    fn pipeline_canonical_stages_and_english_skips_turkish_nlp()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _pipeline_guard = PIPELINE_TEST_LOCK.blocking_lock();
        let dir = tempfile::tempdir()?;
        let wav_path = dir.path().join("en_tone.wav");
        let out_dir = dir.path().join("out");
        write_test_tone_wav(&wav_path, 4.0)?;

        let mut engine = MockMultiWordEngine {
            words: vec![
                WordRecord::from_raw(1, "Dr.".into(), Some(0.10), Some(0.30), Some(0.95)),
                WordRecord::from_raw(2, "v1.0".into(), Some(0.35), Some(0.65), Some(0.95)),
                WordRecord::from_raw(3, "don't".into(), Some(0.70), Some(0.95), Some(0.95)),
                WordRecord::from_raw(4, "it's".into(), Some(1.00), Some(1.25), Some(0.95)),
                WordRecord::from_raw(5, "yüzde".into(), Some(1.30), Some(1.55), Some(0.90)),
                WordRecord::from_raw(6, "yirmi".into(), Some(1.60), Some(1.85), Some(0.90)),
                WordRecord::from_raw(7, "madem".into(), Some(1.90), Some(2.15), Some(0.90)),
                WordRecord::from_raw(8, "ki".into(), Some(2.20), Some(2.35), Some(0.90)),
                WordRecord::from_raw(9, "herşey".into(), Some(2.40), Some(2.85), Some(0.90)),
            ],
        };

        let req = TranscribeRequest {
            job_id: "job-en-01".to_string(),
            input_path: wav_path,
            output_dir: Some(out_dir),
            mode: ContentMode::Video,
            language: LanguageCode::En,
            formats: vec![OutputFormat::DmmPackage],
            glossary: Vec::new(),
            timing_overrides: TimingOverrides::default(),
            model_id: None,
        };

        let mut events = Vec::new();
        let result = run_transcribe_pipeline(&req, &mut engine, None, |ev| events.push(ev))?;

        let words: Vec<&str> = result
            .document
            .words
            .iter()
            .map(|w| w.word.as_str())
            .collect();
        assert_eq!(
            words,
            vec![
                "Dr.", "v1.0", "don't", "it's", "yüzde", "yirmi", "madem", "ki", "herşey"
            ]
        );

        let progress_events: Vec<&JobProgress> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::Progress(p) => Some(p),
                _ => None,
            })
            .collect();
        let stages: Vec<&str> = progress_events.iter().map(|p| p.stage.as_str()).collect();
        assert_eq!(
            stages,
            vec![
                "audio_decode",
                "vocal_sep",
                "vad",
                "asr_align",
                "asr_align",
                "nlp_timing",
                "export",
                "done"
            ]
        );
        assert!(progress_events.iter().all(|p| p.message.starts_with('[')));
        let mut prev = -1.0_f32;
        for p in &progress_events {
            assert!(
                p.percent >= prev,
                "percent regressed: {prev} -> {}",
                p.percent
            );
            prev = p.percent;
        }
        assert_eq!(progress_events.last().map(|p| p.percent), Some(100.0));
        Ok(())
    }

    struct ChunkEchoEngine;

    impl PipelineEngine for ChunkEchoEngine {
        fn model_name(&self) -> &'static str {
            "mock-chunk-echo"
        }

        fn alignment_engine_name(&self) -> &'static str {
            "mock-align"
        }

        fn device_label(&self) -> &'static str {
            "cpu"
        }

        fn cuda_available(&self) -> bool {
            false
        }

        fn compute_type(&self) -> Option<&'static str> {
            None
        }

        fn run_asr_and_align(
            &mut self,
            chunk: &AudioChunk,
            _speech_segments: &[SpeechSegment],
            _language: LanguageCode,
            _mode: ContentMode,
        ) -> Result<(Vec<WordRecord>, Option<f32>)> {
            let s = chunk.start_seconds();
            let words = if s < 1.0 {
                vec![
                    WordRecord::from_raw(1, "bir".into(), Some(0.5), Some(1.0), Some(0.9)),
                    WordRecord::from_raw(2, "iki".into(), Some(3.2), Some(3.7), Some(0.9)),
                ]
            } else if s < 5.0 {
                vec![
                    WordRecord::from_raw(1, "iki".into(), Some(3.2), Some(3.7), Some(0.9)),
                    WordRecord::from_raw(2, "üç".into(), Some(6.2), Some(6.8), Some(0.9)),
                ]
            } else {
                vec![
                    WordRecord::from_raw(1, "üç".into(), Some(6.2), Some(6.8), Some(0.9)),
                    WordRecord::from_raw(2, "dört".into(), Some(7.5), Some(8.2), Some(0.9)),
                ]
            };
            Ok((words, Some(0.05)))
        }
    }

    #[test]
    fn plan_and_run_chunked_asr_emits_32_to_76_progress_and_stitches()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let chunks = plan_pipeline_chunks(10 * 16_000, 16_000, 4, 1);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0], (0, 4 * 16_000));
        assert_eq!(chunks[1], (3 * 16_000, 7 * 16_000));
        assert_eq!(chunks[2], (6 * 16_000, 10 * 16_000));

        let working = AudioChunk {
            start_sample: 0,
            sample_rate: 16_000,
            samples: vec![0.1_f32; 10 * 16_000],
        };
        let segs = vec![SpeechSegment {
            start_sample: 0,
            end_sample: 10 * 16_000,
            avg_speech_prob: 0.9,
        }];
        let mut engine = ChunkEchoEngine;
        let mut progress = Vec::new();
        let params = ChunkedAsrParams {
            job_id: "job-chunk",
            language: LanguageCode::Tr,
            mode: ContentMode::Video,
            cancel: None,
            window_sec: 4,
            overlap_sec: 1,
        };
        let (stitched, nsp) =
            run_chunked_asr_and_align(&params, &working, &segs, &mut engine, &mut |ev| {
                if let EngineEvent::Progress(p) = ev {
                    progress.push(p);
                }
            })?;

        assert_eq!(progress.len(), 4);
        assert!(progress.iter().all(|p| p.stage == "asr_align"));
        assert!(progress.iter().all(|p| (32.0..=76.0).contains(&p.percent)));
        assert_eq!(progress[0].percent, 32.0);
        assert!(progress[1].percent > progress[0].percent && progress[1].percent < 76.0);
        assert!(progress[2].percent > progress[1].percent && progress[2].percent < 76.0);
        assert_eq!(progress[3].percent, 76.0);

        let words: Vec<&str> = stitched.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(words, vec!["bir", "iki", "üç", "dört"]);
        assert_eq!(nsp, Some(0.05));

        // Cancellation stops cleanly before running chunks.
        let cancel = AtomicBool::new(true);
        let cancel_params = ChunkedAsrParams {
            job_id: "job-cancel",
            language: LanguageCode::Tr,
            mode: ContentMode::Video,
            cancel: Some(&cancel),
            window_sec: 4,
            overlap_sec: 1,
        };
        let cancelled =
            run_chunked_asr_and_align(&cancel_params, &working, &segs, &mut engine, &mut |_| {});
        assert!(matches!(cancelled, Err(WhixpiError::Cancelled)));
        Ok(())
    }

    #[test]
    fn doctor_report_includes_runtimes_field() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths {
            config_dir: dir.path().join("cfg"),
            models_dir: dir.path().join("models"),
            logs_dir: dir.path().join("logs"),
            cache_dir: dir.path().join("cache"),
            portable: true,
        };
        let cfg = AppConfig::default();
        let sec = SecurityConfig::default();
        let report = build_doctor_report_with_policy(&paths, &cfg, &sec, false);
        let json = serde_json::to_value(&report)?;
        assert!(json.get("runtimes").is_some());
        assert_eq!(
            json["runtimes"]["ort_dll_found"],
            serde_json::json!(report.runtimes.ort_dll_found)
        );
        Ok(())
    }

    #[test]
    fn reexport_preserves_processing_timing_overrides_for_reels()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut doc = sample_doc();
        doc.processing.bridge_ms = 0;
        doc.processing.word_bridge_ms = 0;
        doc.processing.base_limit = 36;
        doc.processing.max_lines = "1".to_string();
        doc.processing.max_words = "2".to_string();
        doc.words = vec![
            WordRecord::from_raw(1, "Bugün".to_string(), Some(0.0), Some(0.3), Some(0.95)),
            WordRecord::from_raw(2, "harika".to_string(), Some(0.35), Some(0.65), Some(0.95)),
            WordRecord::from_raw(3, "bir".to_string(), Some(0.70), Some(0.90), Some(0.95)),
            WordRecord::from_raw(4, "deneme".to_string(), Some(0.95), Some(1.30), Some(0.95)),
            WordRecord::from_raw(
                5,
                "yapıyoruz".to_string(),
                Some(1.35),
                Some(1.80),
                Some(0.95),
            ),
        ];
        doc.validate_and_finalize()?;

        let edits = vec![WordEdit {
            word_id: 4,
            new_word: "test".to_string(),
            new_start: None,
            new_end: None,
        }];
        let _res = apply_edits_and_reexport(
            doc,
            &edits,
            &[OutputFormat::DmmPackage, OutputFormat::SentenceSrt],
            &dir.path().join("reels"),
        )?;

        let reloaded = load_timing_doc(&dir.path().join("reels_veri_timing.json"))?;
        assert!(
            reloaded
                .sentences
                .iter()
                .all(|s| !s.text.contains('\n') && s.text.split_whitespace().count() <= 2),
            "expected single-line max_words=2 sentences after reexport: {:?}",
            reloaded.sentences
        );
        assert!(reloaded.sentences.iter().any(|s| s.text.contains("test")));
        assert_eq!(reloaded.processing.max_lines, "1");
        assert_eq!(reloaded.processing.max_words, "2");
        assert_eq!(reloaded.processing.base_limit, 36);
        assert_eq!(reloaded.processing.bridge_ms, 0);
        assert_eq!(reloaded.processing.word_bridge_ms, 0);

        // Default Video metadata (base_limit == preset.base_char_limit) leaves base_limit override None.
        let default_preset = ContentMode::Video.preset();
        let default_proc = sample_doc().processing;
        let default_ov = timing_overrides_from_processing(&default_proc, &default_preset);
        assert_eq!(default_ov.base_limit, None);
        assert_eq!(default_ov.max_lines, Some(2));
        assert_eq!(default_ov.max_words, None);
        Ok(())
    }

    struct SilentGapEchoEngine;

    impl PipelineEngine for SilentGapEchoEngine {
        fn model_name(&self) -> &'static str {
            "mock-silent-gap"
        }
        fn alignment_engine_name(&self) -> &'static str {
            "mock-align"
        }
        fn device_label(&self) -> &'static str {
            "cpu"
        }
        fn cuda_available(&self) -> bool {
            false
        }
        fn compute_type(&self) -> Option<&'static str> {
            None
        }
        fn run_asr_and_align(
            &mut self,
            chunk: &AudioChunk,
            _speech_segments: &[SpeechSegment],
            _language: LanguageCode,
            _mode: ContentMode,
        ) -> Result<(Vec<WordRecord>, Option<f32>)> {
            let s = chunk.start_seconds();
            let words = if s < 1.0 {
                vec![
                    WordRecord::from_raw(1, "evet".into(), Some(0.5), Some(1.0), Some(0.9)),
                    WordRecord::from_raw(2, "tamam".into(), Some(1.2), Some(1.7), Some(0.9)),
                ]
            } else {
                vec![
                    WordRecord::from_raw(1, "tamam".into(), Some(8.2), Some(8.7), Some(0.9)),
                    WordRecord::from_raw(2, "devam".into(), Some(8.8), Some(9.3), Some(0.9)),
                ]
            };
            Ok((words, Some(0.05)))
        }
    }

    #[test]
    fn run_chunked_asr_preserves_same_word_across_skipped_silent_chunk()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let working = AudioChunk {
            start_sample: 0,
            sample_rate: 16_000,
            samples: vec![0.1_f32; 10 * 16_000],
        };
        // Middle chunk (3..7s) has no speech segment and is skipped -> >4s gap between words.
        let segs = vec![
            SpeechSegment {
                start_sample: 0,
                end_sample: 2 * 16_000,
                avg_speech_prob: 0.9,
            },
            SpeechSegment {
                start_sample: 8 * 16_000,
                end_sample: 10 * 16_000,
                avg_speech_prob: 0.9,
            },
        ];
        let params = ChunkedAsrParams {
            job_id: "job-silent-gap",
            language: LanguageCode::Tr,
            mode: ContentMode::Video,
            cancel: None,
            window_sec: 4,
            overlap_sec: 1,
        };
        let mut engine = SilentGapEchoEngine;
        let (stitched, _) =
            run_chunked_asr_and_align(&params, &working, &segs, &mut engine, &mut |_| {})?;
        let words: Vec<&str> = stitched.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(words, vec!["evet", "tamam", "tamam", "devam"]);
        Ok(())
    }

    struct PipelinedEchoEngine {
        warmed_up: bool,
        aligned_chunks: usize,
        fail_on_chunk_start_sec: Option<f64>,
    }

    impl PipelineEngine for PipelinedEchoEngine {
        fn model_name(&self) -> &'static str {
            "mock-pipelined-gpu"
        }
        fn alignment_engine_name(&self) -> &'static str {
            "mock-cpu-align"
        }
        fn device_label(&self) -> &'static str {
            "gpu"
        }
        fn cuda_available(&self) -> bool {
            true
        }
        fn compute_type(&self) -> Option<&'static str> {
            Some("q5_0")
        }
        fn preferred_chunk_window_sec(&self) -> u64 {
            PIPELINE_GPU_CHUNK_WINDOW_SEC
        }
        fn supports_pipelined_align(&self) -> bool {
            true
        }
        fn warm_up_aligner(&mut self) -> Result<()> {
            self.warmed_up = true;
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
            let fail_at = self.fail_on_chunk_start_sec;
            Ok(Some(Box::new(move |chunk, _lang, _mode| {
                let s = chunk.start_seconds();
                if let Some(target) = fail_at
                    && (s - target).abs() < 0.5
                {
                    return Err(WhixpiError::ExternalProcess {
                        program: "mock-gpu".to_string(),
                        reason: "injected worker failure".to_string(),
                    });
                }
                let words = if s < 1.0 {
                    vec![
                        WordRecord::from_raw(1, "bir".into(), Some(0.5), Some(1.0), Some(0.9)),
                        WordRecord::from_raw(2, "iki".into(), Some(3.2), Some(3.7), Some(0.9)),
                    ]
                } else if s < 5.0 {
                    vec![
                        WordRecord::from_raw(1, "iki".into(), Some(3.2), Some(3.7), Some(0.9)),
                        WordRecord::from_raw(2, "üç".into(), Some(6.2), Some(6.8), Some(0.9)),
                    ]
                } else {
                    vec![
                        WordRecord::from_raw(1, "üç".into(), Some(6.2), Some(6.8), Some(0.9)),
                        WordRecord::from_raw(2, "dört".into(), Some(7.5), Some(8.2), Some(0.9)),
                    ]
                };
                Ok((words, Some(0.05)))
            })))
        }
        fn align_pipelined_words(
            &mut self,
            _chunk: &AudioChunk,
            words: Vec<WordRecord>,
        ) -> Result<Vec<WordRecord>> {
            self.aligned_chunks += 1;
            Ok(words)
        }
        fn run_asr_and_align(
            &mut self,
            _chunk: &AudioChunk,
            _speech_segments: &[SpeechSegment],
            _language: LanguageCode,
            _mode: ContentMode,
        ) -> Result<(Vec<WordRecord>, Option<f32>)> {
            unreachable!("pipelined multi-chunk run should use worker + align_pipelined_words")
        }
    }

    #[test]
    fn pipelined_chunked_asr_matches_sequential_output_and_handles_cancel_and_error()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let working = AudioChunk {
            start_sample: 0,
            sample_rate: 16_000,
            samples: vec![0.1_f32; 10 * 16_000],
        };
        let segs = vec![SpeechSegment {
            start_sample: 0,
            end_sample: 10 * 16_000,
            avg_speech_prob: 0.9,
        }];
        let params = ChunkedAsrParams {
            job_id: "job-pipe",
            language: LanguageCode::Tr,
            mode: ContentMode::Video,
            cancel: None,
            window_sec: 4,
            overlap_sec: 1,
        };

        let mut seq_engine = ChunkEchoEngine;
        let (seq_words, seq_nsp) =
            run_chunked_asr_and_align(&params, &working, &segs, &mut seq_engine, &mut |_| {})?;

        let mut pipe_engine = PipelinedEchoEngine {
            warmed_up: false,
            aligned_chunks: 0,
            fail_on_chunk_start_sec: None,
        };
        let mut progress = Vec::new();
        let (pipe_words, pipe_nsp) =
            run_chunked_asr_and_align(&params, &working, &segs, &mut pipe_engine, &mut |ev| {
                if let EngineEvent::Progress(p) = ev {
                    progress.push(p);
                }
            })?;

        assert!(
            pipe_engine.warmed_up,
            "aligner warm-up should run during chunk 1 ASR"
        );
        assert_eq!(pipe_engine.aligned_chunks, 3);
        assert_eq!(
            pipe_words, seq_words,
            "pipelined words must be byte-identical to sequential"
        );
        assert_eq!(pipe_nsp, seq_nsp);
        assert_eq!(progress.first().map(|p| p.percent), Some(32.0));
        assert_eq!(progress.last().map(|p| p.percent), Some(76.0));
        let mut prev = 0.0_f32;
        for p in &progress {
            assert!(
                p.percent >= prev,
                "pipelined progress regressed: {prev} -> {}",
                p.percent
            );
            prev = p.percent;
        }

        // Worker error propagates cleanly without deadlock or hanging thread.
        let mut err_engine = PipelinedEchoEngine {
            warmed_up: false,
            aligned_chunks: 0,
            fail_on_chunk_start_sec: Some(3.0),
        };
        let err_res =
            run_chunked_asr_and_align(&params, &working, &segs, &mut err_engine, &mut |_| {});
        assert!(matches!(err_res, Err(WhixpiError::ExternalProcess { .. })));

        // Cancellation aborts cleanly before spawning.
        let cancel = AtomicBool::new(true);
        let cancel_params = ChunkedAsrParams {
            cancel: Some(&cancel),
            ..params
        };
        let mut cancel_engine = PipelinedEchoEngine {
            warmed_up: false,
            aligned_chunks: 0,
            fail_on_chunk_start_sec: None,
        };
        let cancel_res = run_chunked_asr_and_align(
            &cancel_params,
            &working,
            &segs,
            &mut cancel_engine,
            &mut |_| {},
        );
        assert!(matches!(cancel_res, Err(WhixpiError::Cancelled)));
        assert!(!cancel_engine.warmed_up);
        Ok(())
    }

    #[test]
    fn silence_aware_chunk_planner_cuts_at_quiet_pause_and_falls_back_on_continuous_audio() {
        let sr = 16_000_usize;
        // 100 s continuous loud audio with a 500 ms pause centered at 42.0 s (target = 40 s).
        let mut samples = vec![0.2_f32; 100 * sr];
        for s in &mut samples[(41_750 * 16)..(42_250 * 16)] {
            *s = 0.0005;
        }
        let chunks = plan_pipeline_chunks_at_silence(&samples, 16_000, 40, 2);
        assert!(chunks.len() >= 2, "expected multi-chunk split: {chunks:?}");
        // First boundary should snap cleanly inside the 41.75..42.25s silence with zero overlap.
        let first_end_sec = (chunks[0].1 as f64) / (sr as f64);
        assert!(
            (41.75..=42.25).contains(&first_end_sec),
            "expected cut inside 41.75..42.25s pause, got {first_end_sec:.3}s"
        );
        assert_eq!(
            chunks[1].0, chunks[0].1,
            "clean silence split should use zero overlap to prevent duplicate words"
        );

        // Continuous loud audio without pauses must fall back to overlap_sec = 2s.
        let loud = vec![0.2_f32; 100 * sr];
        let fallback = plan_pipeline_chunks_at_silence(&loud, 16_000, 40, 2);
        assert_eq!(fallback[0], (0, 40 * sr));
        assert_eq!(fallback[1].0, 38 * sr);
    }

    #[test]
    fn mcp_restricted_keys_include_log_level_and_history_mode() {
        assert!(is_mcp_restricted_key("log_level"));
        assert!(is_mcp_restricted_key("log-level"));
        assert!(is_mcp_restricted_key("history_mode"));
        assert!(is_mcp_restricted_key("history-mode"));
        assert!(is_mcp_restricted_key("models_dir"));
        assert!(is_mcp_restricted_key("mcp_enabled"));
        assert!(!is_mcp_restricted_key("default_mode"));
        assert!(!is_mcp_restricted_key("ui_theme"));
    }

    #[test]
    fn f2_bounded_file_reader_and_query_limit_guards_fail_closed()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let small = dir.path().join("small.txt");
        std::fs::write(&small, b"hello")?;
        assert_eq!(read_bounded_utf8_file(&small, 5, "test")?, "hello");
        assert!(matches!(
            read_bounded_utf8_file(&small, 4, "test"),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            read_bounded_utf8_file(dir.path(), 64, "test"),
            Err(WhixpiError::InvalidInput(_) | WhixpiError::Io(_))
        ));

        let doc = sample_doc();
        assert!(matches!(
            query_timing_doc(&doc, None, None, None, 0),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            query_timing_doc(&doc, None, None, None, MAX_QUERY_LIMIT + 1),
            Err(WhixpiError::InvalidInput(_))
        ));
        Ok(())
    }
}
