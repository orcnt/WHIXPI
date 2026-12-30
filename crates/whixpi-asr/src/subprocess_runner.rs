use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use whixpi_core::{
    AsrChunkOutput, AsrEngine, AudioChunk, ContentMode, LanguageCode, Result, WhixpiError,
    WordRecord,
};
use whixpi_platform::ChildJobObject;

pub const DEFAULT_SUBPROCESS_TIMEOUT_SECS: u64 = 20 * 60;
const MAX_CAPTURED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const UNIQUE_TEMP_ATTEMPTS: usize = 16;
static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GgmlBackendKind {
    #[default]
    WhisperCpp,
    TranscribeCpp,
}

impl GgmlBackendKind {
    #[must_use]
    pub const fn program_label(self) -> &'static str {
        match self {
            Self::WhisperCpp => "whisper-cli",
            Self::TranscribeCpp => "transcribe-cli",
        }
    }
}

#[derive(Debug, Clone)]
pub struct GgmlSubprocessConfig {
    pub runner_exe: PathBuf,
    pub model_path: PathBuf,
    pub use_gpu: bool,
    pub threads: usize,
}

struct TempFileGuard {
    paths: Vec<PathBuf>,
}

impl TempFileGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn track(&mut self, path: PathBuf) {
        self.paths.push(path);
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        for path in &self.paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn next_temp_stem(prefix: &str) -> String {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let rand_bits = RandomState::new().hash_one((std::process::id(), nanos, seq));
    format!(
        "{prefix}_{}_{nanos}_{seq}_{rand_bits:016x}",
        std::process::id()
    )
}

#[must_use]
pub fn has_non_ascii_path(path: &Path) -> bool {
    !path.as_os_str().to_string_lossy().is_ascii()
}

/// Resolves an existing Windows path to its 8.3 ASCII short path via Win32 `GetShortPathNameW`.
/// Returns `None` if the path does not exist, 8.3 short names are disabled on the volume, or the API fails.
#[cfg(windows)]
#[allow(unsafe_code)]
fn to_windows_short_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    unsafe extern "system" {
        fn GetShortPathNameW(
            lpsz_long_path: *const u16,
            lpsz_short_path: *mut u16,
            cch_buffer: u32,
        ) -> u32;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is NUL-terminated; passing null output buffer with size 0 queries required length.
    let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u16; needed as usize];
    // SAFETY: `buf` has capacity `needed` UTF-16 code units including the trailing NUL terminator.
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    buf.truncate(written as usize);
    let candidate = PathBuf::from(OsString::from_wide(&buf));
    if !candidate.as_os_str().is_empty() {
        Some(candidate)
    } else {
        None
    }
}

/// Converts a non-ASCII Windows path to its 8.3 ASCII short path when available (protects
/// `whisper.cpp` / `transcribe_cpp` under Turkish Windows usernames such as `C:\Users\Orçun\...`).
#[must_use]
pub fn resolve_windows_ascii_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if has_non_ascii_path(path)
            && let Some(short_path) = to_windows_short_path(path)
            && !has_non_ascii_path(&short_path)
        {
            return short_path;
        }
    }
    path.to_path_buf()
}

/// Returns actionable warnings for Windows non-ASCII GGML paths (`whisper.cpp#4018`).
#[must_use]
pub fn check_non_ascii_ggml_paths(model_path: &Path, wav_path: &Path) -> Vec<String> {
    let mut warnings = Vec::new();
    if cfg!(windows) {
        if has_non_ascii_path(model_path) {
            warnings.push(
                "GGML model path still contains non-ASCII characters on Windows (NTFS 8.3 short names unavailable; move WHIXPI or models folder to an ASCII path such as D:\\WHIXPI; see whisper.cpp#4018)"
                    .to_string(),
            );
        }
        if has_non_ascii_path(wav_path) {
            warnings.push(
                "GGML audio path still contains non-ASCII characters on Windows (NTFS 8.3 short names unavailable; move input/temp folder to an ASCII path; see whisper.cpp#4018)"
                    .to_string(),
            );
        }
    }
    warnings
}

fn select_user_temp_dir(default_tmp: &Path, local_app_data: Option<&OsStr>) -> PathBuf {
    if cfg!(windows)
        && let Some(local_dir) = local_app_data
        && !local_dir.is_empty()
    {
        let candidate = PathBuf::from(local_dir).join("whixpi_tmp");
        if !has_non_ascii_path(&candidate) {
            return candidate;
        }
    }
    default_tmp.join("whixpi_tmp")
}

fn pick_ascii_safe_temp_dir() -> PathBuf {
    let default_tmp = std::env::temp_dir();
    let local_app_data = std::env::var_os("LOCALAPPDATA");
    let candidate = select_user_temp_dir(&default_tmp, local_app_data.as_deref());
    if std::fs::create_dir_all(&candidate).is_ok() {
        return resolve_windows_ascii_path(&candidate);
    }
    let fallback = default_tmp.join("whixpi_tmp");
    if fallback != candidate && std::fs::create_dir_all(&fallback).is_ok() {
        return resolve_windows_ascii_path(&fallback);
    }
    resolve_windows_ascii_path(&default_tmp)
}

fn create_unique_temp_file(
    dir: &Path,
    prefix: &str,
    ext: &str,
) -> Result<(PathBuf, PathBuf, File)> {
    for _ in 0..UNIQUE_TEMP_ATTEMPTS {
        let stem = next_temp_stem(prefix);
        let out_prefix = dir.join(&stem);
        let path = if ext.is_empty() {
            out_prefix.clone()
        } else {
            dir.join(format!("{stem}.{ext}"))
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((out_prefix, path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(WhixpiError::ExternalProcess {
        program: "temp-file".to_string(),
        reason: "failed to allocate unique temporary file name".to_string(),
    })
}

fn copy_file_create_new(src: &Path, dir: &Path, prefix: &str, ext: &str) -> Result<PathBuf> {
    let mut input = File::open(src)?;
    let (_prefix, dst_path, mut output) = create_unique_temp_file(dir, prefix, ext)?;
    std::io::copy(&mut input, &mut output)?;
    output.flush()?;
    Ok(dst_path)
}

fn read_capped<R: Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = limit.saturating_sub(out.len());
                if remaining > 0 {
                    out.extend_from_slice(&buf[..n.min(remaining)]);
                }
                if out.len() >= limit {
                    // Keep draining so the child never stalls on a full pipe buffer.
                    continue;
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn run_command_with_job_and_timeout(
    cmd: &mut Command,
    program_label: &str,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let job = ChildJobObject::new()?;
    let mut child = cmd.spawn().map_err(|e| WhixpiError::ExternalProcess {
        program: program_label.to_string(),
        reason: e.to_string(),
    })?;

    if let Err(e) = job.assign_process(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        stdout_pipe.map_or_else(Vec::new, |r| read_capped(r, MAX_CAPTURED_OUTPUT_BYTES))
    });
    let stderr_handle = std::thread::spawn(move || {
        stderr_pipe.map_or_else(Vec::new, |r| read_capped(r, MAX_CAPTURED_OUTPUT_BYTES))
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(job);
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(WhixpiError::ExternalProcess {
                        program: program_label.to_string(),
                        reason: format!("timed out after {}s", timeout.as_secs()),
                    });
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(job);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(WhixpiError::ExternalProcess {
                    program: program_label.to_string(),
                    reason: e.to_string(),
                });
            }
        }
    };

    drop(job);
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok((status, stdout, stderr))
}

/// Short-lived subprocess runner for GGML ASR backends (`whisper-cli.exe` / `transcribe-cli.exe`).
/// Runs per-file/per-stage and exits cleanly so the OS frees 100% of GPU VRAM on Windows
/// (protecting 4–8 GB VRAM GPUs from arena retention).
pub struct GgmlSubprocessEngine {
    config: GgmlSubprocessConfig,
    backend_kind: GgmlBackendKind,
    timeout_secs: u64,
}

impl GgmlSubprocessEngine {
    pub fn new(config: GgmlSubprocessConfig) -> Result<Self> {
        Self::create_with_backend(config, GgmlBackendKind::WhisperCpp)
    }

    pub fn new_transcribe_cpp(config: GgmlSubprocessConfig) -> Result<Self> {
        Self::create_with_backend(config, GgmlBackendKind::TranscribeCpp)
    }

    fn create_with_backend(
        config: GgmlSubprocessConfig,
        backend_kind: GgmlBackendKind,
    ) -> Result<Self> {
        if !config.runner_exe.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "GGML ASR runner binary not found".to_string(),
            ));
        }
        if !config.model_path.is_file() {
            return Err(WhixpiError::ModelNotFound(
                "GGML model file not found".to_string(),
            ));
        }
        Ok(Self {
            config,
            backend_kind,
            timeout_secs: DEFAULT_SUBPROCESS_TIMEOUT_SECS,
        })
    }

    #[must_use]
    pub fn with_backend_kind(mut self, backend_kind: GgmlBackendKind) -> Self {
        self.backend_kind = backend_kind;
        self
    }

    #[must_use]
    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs.max(1);
        self
    }

    #[must_use]
    pub const fn backend_kind(&self) -> GgmlBackendKind {
        self.backend_kind
    }

    #[must_use]
    pub const fn timeout_secs(&self) -> u64 {
        self.timeout_secs
    }

    /// Builds deterministic CLI arguments for the selected GGML backend.
    ///
    /// Never passes `--max-context 0` (`whisper.cpp#4098`).
    #[must_use]
    pub fn build_args(
        &self,
        wav_path: &Path,
        model_path: &Path,
        out_prefix: &Path,
        language: LanguageCode,
    ) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("-m"),
            model_path.as_os_str().to_os_string(),
            OsString::from("-f"),
            wav_path.as_os_str().to_os_string(),
            OsString::from("-l"),
            OsString::from(language.as_iso()),
            OsString::from("-t"),
            OsString::from(self.config.threads.max(1).to_string()),
        ];

        match self.backend_kind {
            GgmlBackendKind::WhisperCpp => {
                args.push(OsString::from("-ojf"));
                args.push(OsString::from("-of"));
                args.push(out_prefix.as_os_str().to_os_string());
            }
            GgmlBackendKind::TranscribeCpp => {
                let json_out = PathBuf::from(format!("{}.json", out_prefix.display()));
                args.push(OsString::from("--format"));
                args.push(OsString::from("json"));
                args.push(OsString::from("-o"));
                args.push(json_out.into_os_string());
            }
        }

        if !self.config.use_gpu {
            args.push(OsString::from("-ng"));
        }

        args
    }

    /// Runs the GGML binary on a prepared 16 kHz mono WAV file with `LC_NUMERIC=C`,
    /// stripped `\\?\` paths (`dunce::canonicalize`), `ChildJobObject` containment, timeout,
    /// ASCII-safe temp outputs, and zero shell invocation.
    pub fn transcribe_wav_file(
        &self,
        wav_path: &std::path::Path,
        language: LanguageCode,
        chunk_start_sec: f64,
    ) -> Result<AsrChunkOutput> {
        let clean_wav = dunce::canonicalize(wav_path)?;
        let clean_model = dunce::canonicalize(&self.config.model_path)?;
        let runner_model = resolve_windows_ascii_path(&clean_model);
        let temp_dir = pick_ascii_safe_temp_dir();
        let mut guard = TempFileGuard::new();

        // On Windows, prefer 8.3 short paths first and otherwise copy non-ASCII WAV inputs into
        // an ASCII-safe temp file so whisper.cpp/transcribe_cpp can open them reliably (whisper.cpp#4018).
        let short_wav = resolve_windows_ascii_path(&clean_wav);
        let runner_wav =
            if cfg!(windows) && has_non_ascii_path(&short_wav) && !has_non_ascii_path(&temp_dir) {
                let copied_wav =
                    copy_file_create_new(&clean_wav, &temp_dir, "whixpi_asr_in", "wav")?;
                guard.track(copied_wav.clone());
                copied_wav
            } else {
                short_wav
            };

        let mut path_warnings = check_non_ascii_ggml_paths(&runner_model, &runner_wav);
        let (out_prefix, json_path, json_file) =
            create_unique_temp_file(&temp_dir, "whixpi_asr_out", "json")?;
        drop(json_file);
        guard.track(json_path.clone());
        if cfg!(windows) && has_non_ascii_path(&out_prefix) {
            path_warnings.push(
                "GGML temp output path still contains non-ASCII characters on Windows (NTFS 8.3 short names unavailable; set TEMP or portable folder to an ASCII path)"
                    .to_string(),
            );
        }

        let mut cmd = Command::new(&self.config.runner_exe);
        cmd.env("LC_NUMERIC", "C").args(self.build_args(
            &runner_wav,
            &runner_model,
            &out_prefix,
            language,
        ));

        let (status, stdout_bytes, _stderr_bytes) = run_command_with_job_and_timeout(
            &mut cmd,
            self.backend_kind.program_label(),
            Duration::from_secs(self.timeout_secs),
        )?;

        if !status.success() {
            let mut reason = format!("exit code {:?}", status.code());
            if !path_warnings.is_empty() {
                reason.push_str(" (");
                reason.push_str(&path_warnings.join("; "));
                reason.push(')');
            }
            return Err(WhixpiError::ExternalProcess {
                program: self.backend_kind.program_label().to_string(),
                reason,
            });
        }

        match self.backend_kind {
            GgmlBackendKind::WhisperCpp => {
                let raw = std::fs::read_to_string(&json_path)?;
                parse_whisper_cli_json(&raw, chunk_start_sec)
            }
            GgmlBackendKind::TranscribeCpp => {
                let has_json_content =
                    json_path.is_file() && std::fs::metadata(&json_path).is_ok_and(|m| m.len() > 0);
                if has_json_content {
                    let raw = std::fs::read_to_string(&json_path)?;
                    parse_transcribe_cpp_output(&raw, chunk_start_sec)
                } else {
                    let raw = String::from_utf8_lossy(&stdout_bytes);
                    parse_transcribe_cpp_output(&raw, chunk_start_sec)
                }
            }
        }
    }
}

impl AsrEngine for GgmlSubprocessEngine {
    fn name(&self) -> &'static str {
        match self.backend_kind {
            GgmlBackendKind::WhisperCpp => "ggml-whisper-cpp-asr",
            GgmlBackendKind::TranscribeCpp => "ggml-transcribe-cpp-asr",
        }
    }

    fn transcribe_chunk(
        &mut self,
        chunk: &AudioChunk,
        language: LanguageCode,
        _mode: ContentMode,
    ) -> Result<AsrChunkOutput> {
        if chunk.samples.is_empty() {
            return Ok(AsrChunkOutput {
                text: String::new(),
                words: Vec::new(),
                no_speech_prob: Some(1.0),
                avg_logprob: None,
            });
        }
        let temp_dir = pick_ascii_safe_temp_dir();
        let temp_wav = temp_dir.join(format!("{}.wav", next_temp_stem("whixpi_chunk")));
        let mut guard = TempFileGuard::new();
        guard.track(temp_wav.clone());
        write_pcm16_wav_new(&temp_wav, &chunk.samples, chunk.sample_rate)?;
        self.transcribe_wav_file(&temp_wav, language, chunk.start_seconds())
    }
}

#[derive(Debug, Deserialize)]
struct WhisperJsonRoot {
    #[serde(default)]
    transcription: Vec<WhisperSegment>,
}

#[derive(Debug, Deserialize)]
struct WhisperSegment {
    #[serde(default)]
    text: String,
    #[serde(default)]
    offsets: Option<WhisperOffsets>,
    #[serde(default)]
    tokens: Vec<WhisperToken>,
}

#[derive(Debug, Deserialize)]
struct WhisperOffsets {
    from: i64,
    to: i64,
}

#[derive(Debug, Deserialize)]
struct WhisperToken {
    text: String,
    #[serde(default)]
    offsets: Option<WhisperOffsets>,
    #[serde(default)]
    p: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct TranscribeCppJsonRoot {
    #[serde(default)]
    text: String,
    #[serde(default)]
    segments: Vec<TranscribeCppSegment>,
    #[serde(default)]
    words: Vec<TranscribeCppWord>,
}

#[derive(Debug, Deserialize)]
struct TranscribeCppSegment {
    #[serde(default)]
    text: String,
    #[serde(default)]
    words: Vec<TranscribeCppWord>,
}

#[derive(Debug, Deserialize)]
struct TranscribeCppWord {
    #[serde(alias = "text")]
    word: String,
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default, alias = "p", alias = "score")]
    probability: Option<f64>,
}

/// Parses `transcribe-cli` output from JSON (Whisper-compatible or generic `segments`/`words`),
/// SRT subtitles, or plain stdout text without ever fabricating missing word timestamps.
pub fn parse_transcribe_cpp_output(raw: &str, chunk_start_sec: f64) -> Result<AsrChunkOutput> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim();
    if trimmed.is_empty() {
        return Ok(AsrChunkOutput {
            text: String::new(),
            words: Vec::new(),
            no_speech_prob: Some(1.0),
            avg_logprob: None,
        });
    }

    if trimmed.starts_with('{') {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
            && value.get("transcription").is_some()
        {
            return parse_whisper_cli_json(trimmed, chunk_start_sec);
        }

        let parsed: TranscribeCppJsonRoot = serde_json::from_str(trimmed)
            .map_err(|e| WhixpiError::Serialization(format!("invalid transcribe_cpp JSON: {e}")))?;

        let mut full_text = String::new();
        let mut words: Vec<WordRecord> = Vec::new();

        if !parsed.segments.is_empty() {
            for seg in parsed.segments {
                let seg_text = seg.text.trim();
                if !seg_text.is_empty() {
                    if !full_text.is_empty() {
                        full_text.push(' ');
                    }
                    full_text.push_str(seg_text);
                }
                if !seg.words.is_empty() {
                    push_transcribe_words(&mut words, seg.words, chunk_start_sec);
                } else {
                    push_untimed_text_words(&mut words, seg_text);
                }
            }
        } else {
            full_text = parsed.text.trim().to_string();
            if !parsed.words.is_empty() {
                push_transcribe_words(&mut words, parsed.words, chunk_start_sec);
                if full_text.is_empty() {
                    full_text = words
                        .iter()
                        .map(|w| w.word.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                }
            } else {
                push_untimed_text_words(&mut words, &full_text);
            }
        }

        return Ok(AsrChunkOutput {
            text: full_text,
            words,
            no_speech_prob: None,
            avg_logprob: None,
        });
    }

    if trimmed.contains("-->") {
        let mut text_parts: Vec<String> = Vec::new();
        let mut words: Vec<WordRecord> = Vec::new();
        let lines: Vec<&str> = trimmed.lines().collect();
        for (idx, raw_line) in lines.iter().enumerate() {
            let l = raw_line.trim();
            if l.is_empty() || l.contains("-->") {
                continue;
            }
            let next_is_timestamp = lines
                .get(idx + 1)
                .is_some_and(|next| next.trim().contains("-->"));
            if next_is_timestamp && l.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            text_parts.push(l.to_string());
            // SRT only carries cue-level ranges: keep individual words untimed.
            push_untimed_text_words(&mut words, l);
        }
        return Ok(AsrChunkOutput {
            text: text_parts.join(" "),
            words,
            no_speech_prob: None,
            avg_logprob: None,
        });
    }

    // Plain stdout fallback: never fabricate timestamps.
    let mut words = Vec::new();
    push_untimed_text_words(&mut words, trimmed);
    Ok(AsrChunkOutput {
        text: trimmed.split_whitespace().collect::<Vec<_>>().join(" "),
        words,
        no_speech_prob: None,
        avg_logprob: None,
    })
}

fn push_transcribe_words(
    out: &mut Vec<WordRecord>,
    items: Vec<TranscribeCppWord>,
    chunk_start_sec: f64,
) {
    for item in items {
        let parts: Vec<&str> = item.word.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let start = item
            .start
            .filter(|v| v.is_finite())
            .map(|v| chunk_start_sec + v);
        let end = item
            .end
            .filter(|v| v.is_finite())
            .map(|v| chunk_start_sec + v);
        let score = item.probability.filter(|v| v.is_finite());

        if parts.len() == 1 {
            let id = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
            out.push(WordRecord::from_raw(
                id,
                parts[0].to_string(),
                start,
                end,
                score,
            ));
            continue;
        }

        let weights: Vec<usize> = parts.iter().map(|p| p.chars().count().max(1)).collect();
        let total_weight: usize = weights.iter().sum();
        let mut cum_weight = 0_usize;

        for (idx, part) in parts.iter().enumerate() {
            let is_first = idx == 0;
            let is_last = idx + 1 == parts.len();
            let (part_start, part_end) = match (start, end) {
                (Some(s), Some(e)) if e >= s => {
                    let span = e - s;
                    let ps = if is_first {
                        s
                    } else {
                        s + span * (cum_weight as f64) / (total_weight as f64)
                    };
                    let next_cum = cum_weight + weights[idx];
                    let pe = if is_last {
                        e
                    } else {
                        s + span * (next_cum as f64) / (total_weight as f64)
                    };
                    (Some(ps), Some(pe))
                }
                (Some(s), Some(e)) => {
                    if is_first {
                        (Some(s), Some(e))
                    } else {
                        (None, None)
                    }
                }
                (Some(s), None) => {
                    if is_first {
                        (Some(s), None)
                    } else {
                        (None, None)
                    }
                }
                (None, Some(e)) => {
                    if is_last {
                        (None, Some(e))
                    } else {
                        (None, None)
                    }
                }
                (None, None) => (None, None),
            };
            cum_weight += weights[idx];
            let id = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
            out.push(WordRecord::from_raw(
                id,
                (*part).to_string(),
                part_start,
                part_end,
                score,
            ));
        }
    }
}

fn push_untimed_text_words(out: &mut Vec<WordRecord>, text: &str) {
    for w in text.split_whitespace() {
        let id = u32::try_from(out.len() + 1).unwrap_or(u32::MAX);
        out.push(WordRecord::from_raw(id, w.to_string(), None, None, None));
    }
}

pub fn parse_whisper_cli_json(raw_json: &str, chunk_start_sec: f64) -> Result<AsrChunkOutput> {
    let parsed: WhisperJsonRoot = serde_json::from_str(raw_json)
        .map_err(|e| WhixpiError::Serialization(format!("invalid whisper JSON: {e}")))?;

    let mut full_text = String::new();
    let mut words: Vec<WordRecord> = Vec::new();

    for seg in parsed.transcription {
        let seg_text = seg.text.trim();
        if !seg_text.is_empty() {
            if !full_text.is_empty() {
                full_text.push(' ');
            }
            full_text.push_str(seg_text);
        }

        if !seg.tokens.is_empty() {
            let mut cur_word = String::new();
            let mut cur_start: Option<f64> = None;
            let mut cur_end: Option<f64> = None;
            let mut cur_prob_sum = 0.0f64;
            let mut cur_prob_cnt = 0usize;

            for tok in seg.tokens {
                if tok.text.starts_with("[_") && tok.text.ends_with(']') {
                    continue;
                }
                let starts_new = tok.text.starts_with(char::is_whitespace);
                let piece = tok.text.trim();
                if starts_new && !cur_word.is_empty() {
                    let id = u32::try_from(words.len() + 1).unwrap_or(u32::MAX);
                    let score = if cur_prob_cnt > 0 {
                        Some(cur_prob_sum / (cur_prob_cnt as f64))
                    } else {
                        None
                    };
                    words.push(WordRecord::from_raw(
                        id,
                        std::mem::take(&mut cur_word),
                        cur_start,
                        cur_end,
                        score,
                    ));
                    cur_start = None;
                    cur_end = None;
                    cur_prob_sum = 0.0;
                    cur_prob_cnt = 0;
                }
                if !piece.is_empty() {
                    let sub_parts: Vec<&str> = piece.split_whitespace().collect();
                    let tok_prob = tok.p.filter(|v| v.is_finite());
                    for (sub_idx, sub_part) in sub_parts.iter().enumerate() {
                        if sub_idx > 0 && !cur_word.is_empty() {
                            let id = u32::try_from(words.len() + 1).unwrap_or(u32::MAX);
                            let score = if cur_prob_cnt > 0 {
                                Some(cur_prob_sum / (cur_prob_cnt as f64))
                            } else {
                                None
                            };
                            words.push(WordRecord::from_raw(
                                id,
                                std::mem::take(&mut cur_word),
                                cur_start,
                                cur_end,
                                score,
                            ));
                            cur_start = None;
                            cur_end = None;
                            cur_prob_sum = 0.0;
                            cur_prob_cnt = 0;
                        }
                        if let Some(ref off) = tok.offsets {
                            // Guard whisper.cpp continuation sub-tokens emitted with synthetic
                            // (0, 0) offsets so `cur_end` never regresses backwards.
                            let is_zero_subtoken =
                                off.from == 0 && off.to == 0 && cur_start.is_some();
                            if !is_zero_subtoken {
                                let tok_start = chunk_start_sec + (off.from as f64) / 1000.0;
                                let tok_end = chunk_start_sec + (off.to as f64) / 1000.0;
                                if cur_start.is_none() {
                                    cur_start = Some(tok_start);
                                }
                                if off.to >= off.from {
                                    cur_end = Some(match cur_end {
                                        Some(prev) => prev.max(tok_end),
                                        None => tok_end,
                                    });
                                }
                            }
                        }
                        if let Some(p) = tok_prob {
                            cur_prob_sum += p;
                            cur_prob_cnt += 1;
                        }
                        cur_word.push_str(sub_part);
                    }
                }
            }

            if !cur_word.is_empty() {
                let id = u32::try_from(words.len() + 1).unwrap_or(u32::MAX);
                let score = if cur_prob_cnt > 0 {
                    Some(cur_prob_sum / (cur_prob_cnt as f64))
                } else {
                    None
                };
                words.push(WordRecord::from_raw(
                    id, cur_word, cur_start, cur_end, score,
                ));
            }
        } else if !seg_text.is_empty() {
            // Segment without token-level timestamps: keep words untimed (never fabricate!)
            let _ = seg.offsets;
            push_untimed_text_words(&mut words, seg_text);
        }
    }

    Ok(AsrChunkOutput {
        text: full_text,
        words,
        no_speech_prob: None,
        avg_logprob: None,
    })
}

fn write_pcm16_wav_new(path: &std::path::Path, samples: &[f32], sample_rate: u32) -> Result<()> {
    let data_bytes = u32::try_from(samples.len().saturating_mul(2))
        .map_err(|_| WhixpiError::AudioDecode("chunk too large for WAV header".to_string()))?;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate.saturating_mul(2)).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * 32767.0).round() as i16;
        buf.extend_from_slice(&q.to_le_bytes());
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&buf)?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::TimingStatus;

    fn make_dummy_file(label: &str) -> std::io::Result<PathBuf> {
        let path = std::env::temp_dir().join(format!("{}.tmp", next_temp_stem(label)));
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(b"stub")?;
        Ok(path)
    }

    #[test]
    fn parses_whisper_json_without_fabricating_missing_timestamps()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let sample = r#"{
            "transcription": [
                {
                    "text": "Merhaba dünya",
                    "tokens": [
                        {"text": " Mer", "offsets": {"from": 100, "to": 250}, "p": 0.9},
                        {"text": "haba", "offsets": {"from": 250, "to": 500}, "p": 0.8},
                        {"text": " dünya", "offsets": {"from": 600, "to": 1100}, "p": 0.95}
                    ]
                }
            ]
        }"#;
        let out = parse_whisper_cli_json(sample, 5.0)?;
        assert_eq!(out.words.len(), 2);
        assert_eq!(out.words[0].word, "Merhaba");
        assert_eq!(out.words[0].start, Some(5.1));
        assert_eq!(out.words[0].end, Some(5.5));
        assert_eq!(out.words[1].word, "dünya");
        assert_eq!(out.words[1].start, Some(5.6));
        Ok(())
    }

    #[test]
    fn builds_whisper_and_transcribe_cpp_args_without_max_context_zero()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let bin = make_dummy_file("whixpi_bin")?;
        let model = make_dummy_file("whixpi_model")?;
        let mut guard = TempFileGuard::new();
        guard.track(bin.clone());
        guard.track(model.clone());

        let cfg = GgmlSubprocessConfig {
            runner_exe: bin,
            model_path: model.clone(),
            use_gpu: false,
            threads: 6,
        };
        let whisper = GgmlSubprocessEngine::new(cfg.clone())?.with_timeout_secs(120);
        assert_eq!(whisper.backend_kind(), GgmlBackendKind::WhisperCpp);
        assert_eq!(whisper.timeout_secs(), 120);

        let w_args: Vec<String> = whisper
            .build_args(
                Path::new("a.wav"),
                &model,
                Path::new("out_p"),
                LanguageCode::Tr,
            )
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(w_args.contains(&"-ojf".to_string()));
        assert!(w_args.contains(&"-of".to_string()));
        assert!(w_args.contains(&"-ng".to_string()));
        assert!(!w_args.contains(&"--max-context".to_string()));
        assert!(!w_args.contains(&"-mc".to_string()));

        let transcribe = GgmlSubprocessEngine::new_transcribe_cpp(cfg)?;
        assert_eq!(transcribe.backend_kind(), GgmlBackendKind::TranscribeCpp);
        let t_args: Vec<String> = transcribe
            .build_args(
                Path::new("a.wav"),
                &model,
                Path::new("out_p"),
                LanguageCode::Tr,
            )
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(t_args.contains(&"--format".to_string()));
        assert!(t_args.contains(&"json".to_string()));
        assert!(t_args.contains(&"-o".to_string()));
        assert!(t_args.contains(&"out_p.json".to_string()));
        assert!(!t_args.contains(&"--max-context".to_string()));
        assert!(!t_args.contains(&"-mc".to_string()));
        Ok(())
    }

    #[test]
    fn parses_transcribe_cpp_generic_json_srt_and_plain_stdout()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let generic_json = r#"{
            "segments": [
                {
                    "text": "Bugün test yapıyoruz",
                    "words": [
                        {"word": "Bugün", "start": 0.2, "end": 0.6, "probability": 0.91},
                        {"word": "test", "start": 0.7, "end": 1.0, "score": 0.88},
                        {"word": "yapıyoruz"}
                    ]
                }
            ]
        }"#;
        let out_json = parse_transcribe_cpp_output(generic_json, 3.0)?;
        assert_eq!(out_json.text, "Bugün test yapıyoruz");
        assert_eq!(out_json.words.len(), 3);
        assert_eq!(out_json.words[0].start, Some(3.2));
        assert_eq!(out_json.words[0].end, Some(3.6));
        assert_eq!(out_json.words[1].alignment_score, Some(0.88));
        assert_eq!(out_json.words[2].timing_status, TimingStatus::MissingBoth);

        let srt = "1\n00:00:01,000 --> 00:00:02,500\nİstanbul güzeldir\n\n2\n00:00:03,000 --> 00:00:04,000\nçok";
        let out_srt = parse_transcribe_cpp_output(srt, 0.0)?;
        assert_eq!(out_srt.text, "İstanbul güzeldir çok");
        assert_eq!(out_srt.words.len(), 3);
        assert!(
            out_srt
                .words
                .iter()
                .all(|w| w.timing_status == TimingStatus::MissingBoth)
        );

        let plain = "  Merhaba   WHIXPI  ";
        let out_plain = parse_transcribe_cpp_output(plain, 0.0)?;
        assert_eq!(out_plain.text, "Merhaba WHIXPI");
        assert_eq!(out_plain.words.len(), 2);
        assert!(
            out_plain
                .words
                .iter()
                .all(|w| w.start.is_none() && w.end.is_none())
        );

        let invalid = parse_transcribe_cpp_output("{bad json", 0.0);
        assert!(matches!(invalid, Err(WhixpiError::Serialization(_))));
        Ok(())
    }

    #[test]
    fn temp_file_guard_and_unique_names_clean_up_properly()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let s1 = next_temp_stem("whixpi_u");
        let s2 = next_temp_stem("whixpi_u");
        assert_ne!(s1, s2);

        let p = make_dummy_file("whixpi_guard")?;
        assert!(p.is_file());
        {
            let mut g = TempFileGuard::new();
            g.track(p.clone());
        }
        assert!(!p.exists());
        Ok(())
    }

    #[test]
    fn rejects_missing_binary_or_model_for_both_backends()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let missing = PathBuf::from("definitely_missing_ggml_file_xyz");
        let existing = make_dummy_file("whixpi_existing")?;
        let mut guard = TempFileGuard::new();
        guard.track(existing.clone());

        assert!(matches!(
            GgmlSubprocessEngine::new_transcribe_cpp(GgmlSubprocessConfig {
                runner_exe: missing.clone(),
                model_path: existing.clone(),
                use_gpu: true,
                threads: 2,
            }),
            Err(WhixpiError::ModelNotFound(_))
        ));
        assert!(matches!(
            GgmlSubprocessEngine::new_transcribe_cpp(GgmlSubprocessConfig {
                runner_exe: existing,
                model_path: missing,
                use_gpu: true,
                threads: 2,
            }),
            Err(WhixpiError::ModelNotFound(_))
        ));
        Ok(())
    }

    #[test]
    fn detects_non_ascii_paths() {
        assert!(!has_non_ascii_path(Path::new(
            r"D:\Models\WHIXPI\model.bin"
        )));
        assert!(has_non_ascii_path(Path::new(r"C:\Users\Orçun\model.bin")));
        #[cfg(windows)]
        {
            let warnings = check_non_ascii_ggml_paths(
                Path::new(r"C:\Users\Orçun\model.bin"),
                Path::new(r"C:\Temp\a.wav"),
            );
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("4018"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn job_object_and_timeout_terminate_slow_subprocess() {
        let ping = Path::new(r"C:\Windows\System32\PING.EXE");
        if !ping.is_file() {
            return;
        }
        let mut cmd = Command::new(ping);
        cmd.args(["-n", "10", "127.0.0.1"]);
        let start = Instant::now();
        let res = run_command_with_job_and_timeout(&mut cmd, "ping-test", Duration::from_secs(1));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(matches!(
            res,
            Err(WhixpiError::ExternalProcess { ref reason, .. }) if reason.contains("timed out")
        ));
    }

    #[test]
    fn srt_fallback_preserves_numeric_only_spoken_lines()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\n2026\n\n2\n00:00:02,500 --> 00:00:03,500\nyılında\n\n3\n00:00:04,000 --> 00:00:05,000\n42\n";
        let out = parse_transcribe_cpp_output(srt, 0.0)?;
        assert_eq!(out.text, "2026 yılında 42");
        let texts: Vec<&str> = out.words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["2026", "yılında", "42"]);
        assert!(
            out.words
                .iter()
                .all(|w| w.timing_status == TimingStatus::MissingBoth)
        );
        Ok(())
    }

    #[test]
    fn push_transcribe_words_splits_multi_word_json_tokens_proportionally()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "words": [
                {"word": "bi şey", "start": 1.0, "end": 1.5, "probability": 0.9},
                {"word": "tek", "start": 2.0, "end": 2.4, "probability": 0.8},
                {"word": "iki üç", "start": null, "end": null}
            ]
        }"#;
        let out = parse_transcribe_cpp_output(json, 10.0)?;
        let texts: Vec<&str> = out.words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["bi", "şey", "tek", "iki", "üç"]);
        assert!(
            out.words
                .iter()
                .all(|w| !w.word.chars().any(char::is_whitespace))
        );
        assert_eq!(out.words[0].start, Some(11.0));
        assert_eq!(out.words[0].end, Some(11.2));
        assert_eq!(out.words[1].start, Some(11.2));
        assert_eq!(out.words[1].end, Some(11.5));
        assert_eq!(out.words[0].alignment_score, Some(0.9));
        assert_eq!(out.words[1].alignment_score, Some(0.9));
        assert_eq!(out.words[2].start, Some(12.0));
        assert_eq!(out.words[2].end, Some(12.4));
        assert_eq!(out.words[3].timing_status, TimingStatus::MissingBoth);
        assert_eq!(out.words[4].timing_status, TimingStatus::MissingBoth);
        Ok(())
    }

    #[test]
    fn select_user_temp_dir_never_uses_public_directory() {
        let ascii_tmp = Path::new(r"C:\Users\demo\AppData\Local\Temp");
        let chosen_ascii =
            select_user_temp_dir(ascii_tmp, Some(OsStr::new(r"C:\Users\demo\AppData\Local")));
        #[cfg(windows)]
        assert_eq!(
            chosen_ascii,
            PathBuf::from(r"C:\Users\demo\AppData\Local\whixpi_tmp")
        );
        #[cfg(not(windows))]
        assert_eq!(chosen_ascii, ascii_tmp.join("whixpi_tmp"));

        let non_ascii_tmp = Path::new(r"C:\Users\Orçun\AppData\Local\Temp");
        let chosen_fallback = select_user_temp_dir(
            non_ascii_tmp,
            Some(OsStr::new(r"C:\Users\Orçun\AppData\Local")),
        );
        assert_eq!(chosen_fallback, non_ascii_tmp.join("whixpi_tmp"));
        assert!(
            !chosen_fallback
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("public")
        );
    }

    #[test]
    fn create_unique_temp_file_and_copy_use_create_new()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = pick_ascii_safe_temp_dir();
        let (_p1, f1, h1) = create_unique_temp_file(&dir, "whixpi_test_cn", "json")?;
        drop(h1);
        let (_p2, f2, h2) = create_unique_temp_file(&dir, "whixpi_test_cn", "json")?;
        drop(h2);
        let mut guard = TempFileGuard::new();
        guard.track(f1.clone());
        guard.track(f2.clone());
        assert_ne!(f1, f2);
        assert!(f1.is_file() && f2.is_file());

        let copied = copy_file_create_new(&f1, &dir, "whixpi_test_cp", "wav")?;
        guard.track(copied.clone());
        assert!(copied.is_file());
        Ok(())
    }

    #[test]
    fn resolve_windows_ascii_path_handles_turkish_non_ascii_paths()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let base =
            std::env::temp_dir().join(format!("whixpi_f2_Orçun_ŞİĞÜÖÇ_{}", std::process::id()));
        std::fs::create_dir_all(&base)?;
        let file = base.join("örnek_model.bin");
        std::fs::write(&file, b"ggml")?;

        let resolved = resolve_windows_ascii_path(&file);
        assert!(
            resolved.is_file(),
            "resolved path must point to existing file"
        );
        assert_eq!(dunce::canonicalize(&resolved)?, dunce::canonicalize(&file)?);

        #[cfg(windows)]
        {
            if let Some(short) = to_windows_short_path(&file) {
                assert!(short.is_file());
                if !has_non_ascii_path(&short) {
                    assert!(!has_non_ascii_path(&resolved));
                }
            }
            let warnings = check_non_ascii_ggml_paths(&file, &file);
            assert_eq!(warnings.len(), 2);
            assert!(warnings[0].contains("8.3"));
        }

        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    }

    #[test]
    fn parse_whisper_cli_json_preserves_monotonic_end_on_zero_subtokens_and_whitespace()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "transcription": [
                {
                    "text": "merhaba\tdünya\nşimdi",
                    "tokens": [
                        { "text": " mer", "offsets": { "from": 1000, "to": 1250 }, "p": 0.9 },
                        { "text": "haba", "offsets": { "from": 1250, "to": 1600 }, "p": 0.95 },
                        { "text": ".", "offsets": { "from": 0, "to": 0 }, "p": 0.85 },
                        { "text": "\tdünya", "offsets": { "from": 1700, "to": 2100 }, "p": 0.92 },
                        { "text": "\nşimdi", "offsets": { "from": 2200, "to": 2600 }, "p": 0.91 }
                    ]
                }
            ]
        }"#;
        let out = parse_whisper_cli_json(json, 10.0)?;
        let texts: Vec<&str> = out.words.iter().map(|w| w.word.as_str()).collect();
        assert_eq!(texts, vec!["merhaba.", "dünya", "şimdi"]);
        assert_eq!(out.words[0].start, Some(11.0));
        assert_eq!(out.words[0].end, Some(11.6));
        assert_eq!(out.words[0].timing_status, TimingStatus::Timed);
        assert_eq!(out.words[1].start, Some(11.7));
        assert_eq!(out.words[1].end, Some(12.1));
        assert_eq!(out.words[2].start, Some(12.2));
        assert_eq!(out.words[2].end, Some(12.6));
        Ok(())
    }
}
