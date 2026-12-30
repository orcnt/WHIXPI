//! Safe FFmpeg / FFprobe discovery and shell-free subprocess fallback.
//!
//! Security invariants:
//! - Never invokes `cmd /c` or any shell interpreter.
//! - Calls `dunce::canonicalize` to strip Windows `\\?\` extended-length prefixes.
//! - Forces `LC_NUMERIC=C` and `-nostdin -hide_banner -loglevel error -protocol_whitelist file,pipe`.
//! - Never emits raw absolute paths into `MediaProbe.decoder_backend` or DMM JSON.

use std::env;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use whixpi_core::{AudioChunk, MediaProbe, Result, SAMPLE_RATE_HZ, WhixpiError};
use whixpi_platform::ChildJobObject;

/// Default wall-clock timeout for `ffprobe` metadata inspection.
pub const DEFAULT_FFPROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Default wall-clock timeout for `ffmpeg` PCM extraction.
pub const DEFAULT_FFMPEG_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// FFmpeg `pan` filter preserving the `FC` dialog channel on 5.1+ sources.
pub const FC_CENTER_PAN_FILTER: &str = "pan=mono|c0=0.5*FC+0.25*FL+0.25*FR";

const MAX_FFPROBE_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_FFMPEG_STDOUT_BYTES: usize = 1024 * 1024 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const PIPE_READ_CHUNK_BYTES: usize = 64 * 1024;
const SUBPROCESS_POLL_INTERVAL: Duration = Duration::from_millis(15);

/// Options controlling safe `ffmpeg` mono audio extraction.
#[derive(Debug, Clone, Copy)]
pub struct FfmpegDecodeOptions {
    /// Prefer center-channel (`FC`) dialog boost when input has 6+ channels.
    pub center_channel_boost: bool,
    /// Input audio channel count from `ffprobe` when available.
    pub input_channels: Option<u16>,
    /// Maximum allowed runtime before terminating the subprocess job.
    pub timeout: Duration,
}

impl Default for FfmpegDecodeOptions {
    fn default() -> Self {
        Self {
            center_channel_boost: false,
            input_channels: None,
            timeout: DEFAULT_FFMPEG_TIMEOUT,
        }
    }
}

struct BoundedOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[cfg(windows)]
const FFMPEG_EXE_NAME: &str = "ffmpeg.exe";
#[cfg(not(windows))]
const FFMPEG_EXE_NAME: &str = "ffmpeg";

#[cfg(windows)]
const FFPROBE_EXE_NAME: &str = "ffprobe.exe";
#[cfg(not(windows))]
const FFPROBE_EXE_NAME: &str = "ffprobe";

/// Windows `CREATE_NO_WINDOW` creation flag (avoids flashing console windows).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Detects the active media decoding backend without exposing full paths in metadata.
///
/// Search order:
/// 1. App-adjacent `bin/ffmpeg(.exe)` -> `("bundled", Some(path))`
/// 2. System `PATH` -> `("system_path", Some(path))`
/// 3. Fallback -> `("symphonia_native", None)`
#[must_use]
pub fn detect_ffmpeg_source() -> (&'static str, Option<PathBuf>) {
    if let Ok(exe_path) = env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let bundled = exe_dir.join("bin").join(FFMPEG_EXE_NAME);
        if bundled.is_file() {
            return ("bundled", Some(bundled));
        }
    }

    if let Some(in_path) = find_on_path(FFMPEG_EXE_NAME) {
        return ("system_path", Some(in_path));
    }

    ("symphonia_native", None)
}

/// Locates `ffprobe` alongside the resolved `ffmpeg` or on system `PATH`.
#[must_use]
pub fn detect_ffprobe_path(ffmpeg_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(ff) = ffmpeg_path
        && let Some(parent) = ff.parent()
    {
        let sibling = parent.join(FFPROBE_EXE_NAME);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    find_on_path(FFPROBE_EXE_NAME)
}

/// Probes audio stream metadata using `ffprobe` JSON output with default timeout.
pub fn probe_with_ffprobe(
    path: &Path,
    ffprobe_exe: &Path,
    backend_label: &str,
) -> Result<MediaProbe> {
    probe_with_ffprobe_timeout(path, ffprobe_exe, backend_label, DEFAULT_FFPROBE_TIMEOUT)
}

/// Probes audio stream metadata using `ffprobe` JSON output under a JobObject and timeout.
pub fn probe_with_ffprobe_timeout(
    path: &Path,
    ffprobe_exe: &Path,
    backend_label: &str,
    timeout: Duration,
) -> Result<MediaProbe> {
    let canonical = canonicalize_media_path(path)?;
    let mut cmd = Command::new(ffprobe_exe);
    cmd.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-select_streams",
        "a:0",
        "-show_entries",
        "format=format_name,duration:stream=codec_name,sample_rate,channels,channel_layout,duration",
        "-of",
        "json",
        "-i",
    ])
    .arg(&canonical)
    .env("LC_NUMERIC", "C")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    hide_console_window(&mut cmd);

    let output = run_command_with_timeout(
        &mut cmd,
        "ffprobe",
        timeout,
        MAX_FFPROBE_STDOUT_BYTES,
        MAX_STDERR_BYTES,
    )?;

    if !output.status.success() {
        return Err(WhixpiError::ExternalProcess {
            program: "ffprobe".to_string(),
            reason: format!(
                "ffprobe exited with status {:?}: {}",
                output.status.code(),
                sanitize_stderr(&output.stderr)
            ),
        });
    }

    let json: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to parse ffprobe JSON output: {err}"))
    })?;

    parse_ffprobe_json(path, &json, backend_label)
}

/// Decodes the first audio stream directly to 16 kHz mono `f32` PCM via safe `ffmpeg` stdout pipe.
pub fn decode_with_ffmpeg(path: &Path, ffmpeg_exe: &Path) -> Result<AudioChunk> {
    decode_with_ffmpeg_with_options(path, ffmpeg_exe, FfmpegDecodeOptions::default())
}

/// Decodes the first audio stream to 16 kHz mono `f32` PCM with optional 5.1+ `FC` dialog boost,
/// Windows `ChildJobObject` containment, bounded pipe draining, and wall-clock timeout.
pub fn decode_with_ffmpeg_with_options(
    path: &Path,
    ffmpeg_exe: &Path,
    options: FfmpegDecodeOptions,
) -> Result<AudioChunk> {
    let canonical = canonicalize_media_path(path)?;
    let (args, _used_fc_pan) = build_ffmpeg_decode_args(
        &canonical,
        options.center_channel_boost,
        options.input_channels,
    );

    let mut cmd = Command::new(ffmpeg_exe);
    cmd.args(args)
        .env("LC_NUMERIC", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut cmd);

    let output = run_command_with_timeout(
        &mut cmd,
        "ffmpeg",
        options.timeout,
        MAX_FFMPEG_STDOUT_BYTES,
        MAX_STDERR_BYTES,
    )?;

    if !output.status.success() {
        return Err(WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: format!(
                "ffmpeg exited with status {:?}: {}",
                output.status.code(),
                sanitize_stderr(&output.stderr)
            ),
        });
    }

    let samples = decode_f32le_bytes(&output.stdout);
    if samples.is_empty() {
        return Err(WhixpiError::AudioDecode(
            "ffmpeg decoded zero audio samples".to_string(),
        ));
    }

    Ok(AudioChunk {
        start_sample: 0,
        sample_rate: SAMPLE_RATE_HZ,
        samples,
    })
}

/// Builds shell-free `ffmpeg` arguments, selecting `FC_CENTER_PAN_FILTER` only when
/// center-channel boost is requested and the probed stream has at least 6 channels.
pub(crate) fn build_ffmpeg_decode_args(
    canonical_input: &Path,
    center_channel_boost: bool,
    input_channels: Option<u16>,
) -> (Vec<OsString>, bool) {
    let use_fc_pan = center_channel_boost && input_channels.is_some_and(|ch| ch >= 6);
    let mut args: Vec<OsString> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-protocol_whitelist".into(),
        "file,pipe".into(),
        "-i".into(),
        canonical_input.as_os_str().to_os_string(),
        "-vn".into(),
    ];

    if use_fc_pan {
        args.push("-af".into());
        args.push(FC_CENTER_PAN_FILTER.into());
    } else {
        args.push("-ac".into());
        args.push("1".into());
    }

    args.extend([
        "-ar".into(),
        "16000".into(),
        "-f".into(),
        "f32le".into(),
        "pipe:1".into(),
    ]);

    (args, use_fc_pan)
}

/// Returns `true` when an `ffmpeg` failure may be caused by an incompatible `pan` filter layout
/// (never retries on timeout, launch failure, or stdout overflow).
pub(crate) fn is_fc_filter_fallback_candidate(err: &WhixpiError) -> bool {
    let WhixpiError::ExternalProcess { program, reason } = err else {
        return false;
    };
    if program != "ffmpeg" {
        return false;
    }
    let lower = reason.to_ascii_lowercase();
    if lower.contains("timed out")
        || lower.contains("exceeded")
        || lower.contains("failed to launch")
    {
        return false;
    }
    lower.contains("exited with status")
        && (lower.contains("pan")
            || lower.contains("filter")
            || lower.contains("channel")
            || lower.contains("layout"))
}

fn read_pipe_bounded<R: Read>(
    mut reader: R,
    max_bytes: usize,
    abort_on_overflow: Option<Arc<AtomicBool>>,
) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; PIPE_READ_CHUNK_BYTES];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if n > remaining {
                    if let Some(flag) = abort_on_overflow {
                        flag.store(true, Ordering::Release);
                        break;
                    }
                    buf.extend_from_slice(&chunk[..remaining]);
                    // Keep draining stderr so the child never blocks on a full pipe.
                } else {
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(buf)
}

fn run_command_with_timeout(
    cmd: &mut Command,
    program: &str,
    timeout: Duration,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> Result<BoundedOutput> {
    let job = ChildJobObject::new()?;
    let mut child = cmd.spawn().map_err(|err| WhixpiError::ExternalProcess {
        program: program.to_string(),
        reason: format!("failed to launch {program}: {}", err.kind()),
    })?;

    if let Err(err) = job.assign_process(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("failed to attach {program} to job object: {err}"),
        });
    }

    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} stdout pipe unavailable"),
        })?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} stderr pipe unavailable"),
        })?;

    let overflow_flag = Arc::new(AtomicBool::new(false));
    let overflow_for_reader = Arc::clone(&overflow_flag);
    let stdout_handle = thread::spawn(move || {
        read_pipe_bounded(stdout_pipe, max_stdout_bytes, Some(overflow_for_reader))
    });
    let stderr_handle =
        thread::spawn(move || read_pipe_bounded(stderr_pipe, max_stderr_bytes, None));

    let started = Instant::now();
    let mut exit_status: Option<ExitStatus> = None;
    let mut timed_out = false;
    let mut stdout_overflow = false;

    loop {
        if overflow_flag.load(Ordering::Acquire) {
            stdout_overflow = true;
            let _ = child.kill();
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_status = Some(status);
                break;
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break;
                }
                thread::sleep(SUBPROCESS_POLL_INTERVAL);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(job);
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(WhixpiError::ExternalProcess {
                    program: program.to_string(),
                    reason: format!("failed waiting for {program}: {}", err.kind()),
                });
            }
        }
    }

    if exit_status.is_none() {
        let _ = child.wait();
    }
    // Dropping the JobObject closes the kill-on-close handle so any grandchild holding
    // stdout/stderr pipes exits before we join reader threads.
    drop(job);

    let stdout_res = stdout_handle
        .join()
        .map_err(|_| WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} stdout reader thread aborted"),
        })?;
    let stderr_res = stderr_handle
        .join()
        .map_err(|_| WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} stderr reader thread aborted"),
        })?;

    if stdout_overflow || overflow_flag.load(Ordering::Acquire) {
        return Err(WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} stdout exceeded limit of {max_stdout_bytes} bytes"),
        });
    }
    if timed_out {
        return Err(WhixpiError::ExternalProcess {
            program: program.to_string(),
            reason: format!("{program} timed out after {:.2}s", timeout.as_secs_f64()),
        });
    }

    let status = exit_status.ok_or_else(|| WhixpiError::ExternalProcess {
        program: program.to_string(),
        reason: format!("{program} exited without status"),
    })?;
    let stdout = stdout_res.map_err(|err| WhixpiError::ExternalProcess {
        program: program.to_string(),
        reason: format!("failed reading {program} stdout: {}", err.kind()),
    })?;
    let stderr = stderr_res.map_err(|err| WhixpiError::ExternalProcess {
        program: program.to_string(),
        reason: format!("failed reading {program} stderr: {}", err.kind()),
    })?;

    Ok(BoundedOutput {
        status,
        stdout,
        stderr,
    })
}

/// Returns only the safe file basename (never a full local directory path,
/// stripping both POSIX `/` and Windows `\` separators across platforms).
#[must_use]
pub(crate) fn safe_file_name(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(['/', '\\']);
    let tail = trimmed.rsplit(['/', '\\']).next().unwrap_or_default();
    if tail.is_empty() || tail.ends_with(':') {
        String::new()
    } else {
        tail.to_string()
    }
}

/// Maps a backend source tag to one of the contract-allowed non-path labels.
#[must_use]
pub(crate) fn safe_backend_label(source: &str) -> &'static str {
    match source {
        "bundled" => "bundled",
        "symphonia_native" => "symphonia_native",
        _ => "system_path",
    }
}

fn canonicalize_media_path(path: &Path) -> Result<PathBuf> {
    crate::decode::reject_unsafe_media_path(path)?;
    if !path.is_file() {
        return Err(WhixpiError::InvalidInput(
            "media input file does not exist".to_string(),
        ));
    }
    dunce::canonicalize(path).map_err(|err| {
        WhixpiError::AudioDecode(format!("failed to canonicalize media path: {}", err.kind()))
    })
}

fn find_on_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn decode_f32le_bytes(bytes: &[u8]) -> Vec<f32> {
    let mut samples = Vec::with_capacity(bytes.len() / 4);
    for &chunk in bytes.as_chunks::<4>().0 {
        let val = f32::from_le_bytes(chunk);
        samples.push(if val.is_finite() { val } else { 0.0 });
    }
    samples
}

fn parse_ffprobe_json(path: &Path, json: &Value, backend_label: &str) -> Result<MediaProbe> {
    let stream = json
        .get("streams")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| WhixpiError::AudioDecode("ffprobe found no audio stream".to_string()))?;

    let codec = stream
        .get("codec_name")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    let sample_rate = stream
        .get("sample_rate")
        .and_then(|v| {
            v.as_str()
                .and_then(|s| s.parse::<u32>().ok())
                .or_else(|| v.as_u64().and_then(|n| u32::try_from(n).ok()))
        })
        .unwrap_or(0);

    let channels_u64 = stream.get("channels").and_then(Value::as_u64).unwrap_or(0);
    let channels = u16::try_from(channels_u64).unwrap_or(u16::MAX);

    if sample_rate == 0 || channels == 0 {
        return Err(WhixpiError::AudioDecode(format!(
            "ffprobe reported invalid audio stream parameters (sample_rate={sample_rate}, channels={channels})"
        )));
    }

    let channel_layout = stream
        .get("channel_layout")
        .and_then(Value::as_str)
        .unwrap_or("");

    let has_center_channel = channels == 6
        || channel_layout.contains("5.1")
        || channel_layout.contains("7.1")
        || channel_layout.contains("FC")
        || channel_layout.contains("center")
        || channel_layout.contains("3.0")
        || channel_layout.contains("5.0");

    let format_obj = json.get("format");
    let container = format_obj
        .and_then(|f| f.get("format_name"))
        .and_then(Value::as_str)
        .and_then(|s| s.split(',').next())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            path.extension()
                .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|| "unknown".to_string())
        });

    let duration_seconds = parse_duration(stream.get("duration"))
        .or_else(|| format_obj.and_then(|f| parse_duration(f.get("duration"))))
        .filter(|d| d.is_finite() && *d >= 0.0);

    Ok(MediaProbe {
        file_name: safe_file_name(path),
        duration_seconds,
        sample_rate,
        channels,
        codec,
        container,
        has_center_channel,
        decoder_backend: safe_backend_label(backend_label).to_string(),
    })
}

fn parse_duration(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    v.as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| v.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0)
}

fn sanitize_stderr(stderr: &[u8]) -> String {
    let raw = String::from_utf8_lossy(stderr);
    let compact: String = raw
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join(" | ");
    let bounded: String = compact.chars().take(2048).collect();
    if bounded.is_empty() {
        "no stderr output".to_string()
    } else {
        // Strip quoted/unquoted Windows, UNC, and Unix paths before clipping so trailing reasons stay legible.
        redact_inline_paths(&bounded).chars().take(240).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlinePathKind {
    Win,
    Unc,
    Unix,
}

fn is_inline_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(ch) => matches!(
            ch,
            ' ' | '\t' | '"' | '\'' | '(' | '[' | '{' | ':' | '=' | ',' | ';'
        ),
    }
}

fn is_inline_delim(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '<' | '>' | '|' | ';' | ',' | ')' | '}' | ']' | '\r' | '\n' | '\t'
    )
}

fn match_inline_path_prefix(rest: &str) -> Option<InlinePathKind> {
    if rest.len() >= 8 && rest.is_char_boundary(8) && rest[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        return Some(InlinePathKind::Unc);
    }
    if rest.starts_with(r"\\?\") && rest.len() >= 7 {
        let bytes = rest.as_bytes();
        if bytes[4].is_ascii_alphabetic()
            && bytes[5] == b':'
            && (bytes[6] == b'\\' || bytes[6] == b'/')
        {
            return Some(InlinePathKind::Win);
        }
    }
    if let Some(after) = rest.strip_prefix(r"\\")
        && let Some((server, tail)) = after.split_once('\\')
        && !server.is_empty()
        && !tail.is_empty()
        && !server.chars().any(|c| c == ' ' || is_inline_delim(c))
        && tail
            .chars()
            .next()
            .is_some_and(|c| c != ' ' && !is_inline_delim(c))
    {
        return Some(InlinePathKind::Unc);
    }
    let bytes = rest.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
        && !(bytes[2] == b'/' && bytes.get(3) == Some(&b'/'))
    {
        return Some(InlinePathKind::Win);
    }
    for prefix in ["/Users/", "/home/", "/tmp/", "/var/", "/opt/"] {
        if let Some(after) = rest.strip_prefix(prefix)
            && after
                .chars()
                .next()
                .is_some_and(|c| c != ' ' && !is_inline_delim(c))
        {
            return Some(InlinePathKind::Unix);
        }
    }
    None
}

fn strip_inline_trailing_punct(raw: &str) -> (&str, &str) {
    let trimmed = raw.trim_end_matches(['.', ':', '!', '?']);
    let suffix = &raw[trimmed.len()..];
    (trimmed, suffix)
}

fn inline_has_sep(tok: &str, kind: InlinePathKind) -> bool {
    match kind {
        InlinePathKind::Unix => tok.contains('/'),
        InlinePathKind::Unc => tok.contains('\\'),
        InlinePathKind::Win => tok.contains('\\') || tok.contains('/'),
    }
}

fn inline_has_primary_sep(tok: &str, kind: InlinePathKind) -> bool {
    match kind {
        InlinePathKind::Unix => tok.contains('/'),
        InlinePathKind::Unc | InlinePathKind::Win => tok.contains('\\'),
    }
}

fn inline_has_terminal_ext(tok: &str) -> bool {
    let (clean, _) = strip_inline_trailing_punct(tok);
    let leaf = clean.rsplit(['\\', '/']).next().unwrap_or(clean);
    if let Some(dot_idx) = leaf.rfind('.')
        && dot_idx > 0
    {
        let ext = &leaf[dot_idx + 1..];
        return !ext.is_empty()
            && ext.len() <= 10
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            && ext.bytes().any(|b| b.is_ascii_alphabetic());
    }
    false
}

fn inline_token_breaks_path(tok: &str, kind: InlinePathKind) -> bool {
    tok.starts_with("<path>")
        || tok.contains("://")
        || match_inline_path_prefix(tok).is_some()
        || (!inline_has_sep(tok, kind) && tok.contains('='))
}

fn is_inline_stopword(tok: &str) -> bool {
    let lower = tok
        .trim_end_matches(['.', ':', '!', '?'])
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "failed"
            | "error"
            | "no"
            | "invalid"
            | "permission"
            | "denied"
            | "not"
            | "in"
            | "at"
            | "to"
            | "from"
            | "for"
            | "with"
            | "and"
            | "or"
            | "as"
            | "by"
            | "on"
            | "code"
    )
}

fn scan_inline_path_end(input: &str, start: usize, kind: InlinePathKind) -> usize {
    let clause_rel_end = input[start..]
        .char_indices()
        .find(|(_, ch)| is_inline_delim(*ch))
        .map_or(input.len() - start, |(offset, _)| offset);
    let clause = &input[start..start + clause_rel_end];

    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    let bytes = clause.as_bytes();
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos] == b' ' {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let tok_start = pos;
        while pos < bytes.len() && bytes[pos] != b' ' {
            pos += 1;
        }
        tokens.push((tok_start, pos));
    }

    if tokens.is_empty() {
        return start;
    }

    let tok_str = |idx: usize| -> &str { &clause[tokens[idx].0..tokens[idx].1] };
    let mut last_idx = 0usize;
    let mut saw_ext = inline_has_terminal_ext(tok_str(0));
    let mut k = 0usize;

    while k + 1 < tokens.len() {
        let cur = tok_str(k);
        if cur.ends_with(':') {
            break;
        }
        let next = tok_str(k + 1);
        if inline_token_breaks_path(next, kind) {
            break;
        }
        if inline_has_terminal_ext(cur) {
            if inline_has_primary_sep(next, kind) {
                k += 1;
                last_idx = k;
                saw_ext = inline_has_terminal_ext(tok_str(k));
                continue;
            }
            break;
        }

        let mut found_ahead = false;
        for j in (k + 1)..tokens.len() {
            let cand = tok_str(j);
            if inline_token_breaks_path(cand, kind) {
                break;
            }
            if inline_has_sep(cand, kind) || inline_has_terminal_ext(cand) {
                found_ahead = true;
                break;
            }
            if cand.ends_with(':') {
                break;
            }
        }

        if found_ahead {
            k += 1;
            last_idx = k;
            if inline_has_terminal_ext(tok_str(k)) {
                saw_ext = true;
            }
            continue;
        }

        if !saw_ext && !is_inline_stopword(next) {
            k += 1;
            last_idx = k;
            continue;
        }

        break;
    }

    start + tokens[last_idx].1
}

fn redact_inline_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut prev: Option<char> = None;

    while i < input.len() {
        let rest = &input[i..];

        // Handle quoted paths (single or double quotes, including spaces and truncated closing quote).
        if (rest.starts_with('\'') || rest.starts_with('"'))
            && let Some(quote) = rest.chars().next()
            && match_inline_path_prefix(&rest[quote.len_utf8()..]).is_some()
        {
            out.push(quote);
            out.push_str("<path>");
            let inner = &rest[quote.len_utf8()..];
            if let Some(close_rel) = inner.find(quote) {
                out.push(quote);
                prev = Some(quote);
                i += quote.len_utf8() + close_rel + quote.len_utf8();
            } else {
                // Truncated stderr without a closing quote: redact through the end of the line.
                break;
            }
            continue;
        }

        if is_inline_boundary(prev)
            && let Some(kind) = match_inline_path_prefix(rest)
        {
            let end = scan_inline_path_end(input, i, kind);
            let raw = &input[i..end];
            let (_, trailing) = strip_inline_trailing_punct(raw);
            out.push_str("<path>");
            out.push_str(trailing);
            prev = trailing.chars().last().or(Some('>'));
            i = end;
            continue;
        }

        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        prev = Some(ch);
        i += ch.len_utf8();
    }

    out
}

#[cfg(windows)]
fn hide_console_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console_window(_cmd: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_ffmpeg_source_never_emits_path_as_tag() {
        let (tag, path) = detect_ffmpeg_source();
        assert!(matches!(
            tag,
            "bundled" | "system_path" | "symphonia_native"
        ));
        assert!(!tag.contains('\\') && !tag.contains('/') && !tag.contains(':'));
        if tag == "symphonia_native" {
            assert!(path.is_none());
        } else {
            assert!(path.is_some());
        }
    }

    #[test]
    fn decode_f32le_sanitizes_non_finite_values() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0.25_f32.to_le_bytes());
        bytes.extend_from_slice(&f32::NAN.to_le_bytes());
        bytes.extend_from_slice(&(-0.5_f32).to_le_bytes());
        bytes.extend_from_slice(&f32::INFINITY.to_le_bytes());
        bytes.push(0xAA); // trailing incomplete byte ignored safely

        let samples = decode_f32le_bytes(&bytes);
        assert_eq!(samples, vec![0.25, 0.0, -0.5, 0.0]);
    }

    #[test]
    fn parse_ffprobe_json_extracts_5_1_and_safe_backend_label()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let payload: Value = serde_json::from_str(
            r#"{
                "streams": [{
                    "codec_name": "eac3",
                    "sample_rate": "48000",
                    "channels": 6,
                    "channel_layout": "5.1(side)",
                    "duration": "120.5"
                }],
                "format": {
                    "format_name": "matroska,webm",
                    "duration": "120.5"
                }
            }"#,
        )?;
        let probe = parse_ffprobe_json(Path::new(r"C:\secret\movie.mkv"), &payload, "system_path")?;
        assert_eq!(probe.file_name, "movie.mkv");
        assert_eq!(probe.sample_rate, 48_000);
        assert_eq!(probe.channels, 6);
        assert_eq!(probe.codec, "eac3");
        assert_eq!(probe.container, "matroska");
        assert!(probe.has_center_channel);
        assert_eq!(probe.duration_seconds, Some(120.5));
        assert_eq!(probe.decoder_backend, "system_path");
        Ok(())
    }

    #[test]
    fn redact_inline_paths_hides_windows_paths() {
        let cleaned = redact_inline_paths(r"Cannot open C:\Users\Secret\video.mp4: error");
        assert!(!cleaned.contains("Secret"));
        assert!(cleaned.contains("<path>"));
        assert!(cleaned.contains(": error"));
    }

    #[test]
    fn redact_inline_paths_hides_quoted_spaced_unc_and_unix_paths() {
        let cases = [
            (
                r"Error opening 'C:\Users\Ali\video.mp4': Permission denied",
                &["Ali", "video.mp4"][..],
                "Permission denied",
            ),
            (
                r#"Input "E:\My Folder\gizli kayit.mp4": Invalid data"#,
                &["My Folder", "gizli", "kayit"][..],
                "Invalid data",
            ),
            (
                r"Error opening input file C:\Users\Ali Yilmaz\a.mp4.",
                &["Ali", "Yilmaz", "a.mp4"][..],
                "Error opening input file",
            ),
            (
                r"Cannot stat \\server\share\a.mp4: failed",
                &["server", "share", "a.mp4"][..],
                "failed",
            ),
            (
                r"Cannot stat \\nas\My Share\gizli kayit.wav: failed",
                &["nas", "My Share", "gizli", "kayit"][..],
                "failed",
            ),
            (
                "Error opening /Users/ali/a.mp4: No such file",
                &["ali", "a.mp4"][..],
                "No such file",
            ),
            (
                "Error opening /home/ali/a.mp4: No such file",
                &["ali", "a.mp4"][..],
                "No such file",
            ),
            (
                "Error opening /tmp/a.mp4: No such file",
                &["tmp", "a.mp4"][..],
                "No such file",
            ),
            (
                "Error opening /var/data/secret.wav: No such file",
                &["var", "secret"][..],
                "No such file",
            ),
            (
                "Error opening /opt/media/secret clip.mp4: No such file",
                &["opt", "secret", "clip"][..],
                "No such file",
            ),
            (
                "Error opening /Users/Ali Yilmaz/My Videos/a.mp4: failed",
                &["Ali", "Yilmaz", "Videos", "a.mp4"][..],
                "failed",
            ),
            (
                r#"Truncated "C:\Users\Ali Yilmaz\unclosed path"#,
                &["Ali", "Yilmaz", "unclosed"][..],
                "Truncated",
            ),
        ];

        for (input, forbidden, expected_keep) in cases {
            let out = redact_inline_paths(input);
            for needle in forbidden {
                assert!(
                    !out.contains(needle),
                    "leaked `{needle}` in `{out}` (from `{input}`)"
                );
            }
            assert!(out.contains("<path>"), "missing <path> in `{out}`");
            assert!(
                out.contains(expected_keep),
                "lost `{expected_keep}` in `{out}`"
            );
        }
    }

    #[test]
    fn build_ffmpeg_decode_args_selects_fc_pan_only_for_6ch_plus_boost() {
        let input = Path::new("movie.mkv");

        let (args_6ch_boost, used_6ch) = build_ffmpeg_decode_args(input, true, Some(6));
        assert!(used_6ch);
        assert!(args_6ch_boost.iter().any(|a| a == "-af"));
        assert!(args_6ch_boost.iter().any(|a| a == FC_CENTER_PAN_FILTER));
        assert!(!args_6ch_boost.iter().any(|a| a == "-ac"));

        let (args_8ch_boost, used_8ch) = build_ffmpeg_decode_args(input, true, Some(8));
        assert!(used_8ch);
        assert!(args_8ch_boost.iter().any(|a| a == FC_CENTER_PAN_FILTER));

        for ch in [None, Some(1), Some(2), Some(4)] {
            let (args, used) = build_ffmpeg_decode_args(input, true, ch);
            assert!(!used, "unexpected FC pan for channels={ch:?}");
            assert!(args.iter().any(|a| a == "-ac"));
            assert!(!args.iter().any(|a| a == "-af"));
        }

        let (args_no_boost, used_no_boost) = build_ffmpeg_decode_args(input, false, Some(6));
        assert!(!used_no_boost);
        assert!(args_no_boost.iter().any(|a| a == "-ac"));
        assert!(!args_no_boost.iter().any(|a| a == "-af"));
    }

    #[test]
    fn fc_filter_fallback_candidate_excludes_timeout_and_overflow() {
        let layout_err = WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg exited with status Some(234): Invalid channel FC in pan filter"
                .to_string(),
        };
        assert!(is_fc_filter_fallback_candidate(&layout_err));

        let timeout_err = WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg timed out after 900.00s".to_string(),
        };
        assert!(!is_fc_filter_fallback_candidate(&timeout_err));

        let overflow_err = WhixpiError::ExternalProcess {
            program: "ffmpeg".to_string(),
            reason: "ffmpeg stdout exceeded limit of 1024 bytes".to_string(),
        };
        assert!(!is_fc_filter_fallback_candidate(&overflow_err));
    }

    #[test]
    fn run_command_with_timeout_kills_hanging_subprocess() {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("powershell");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 10",
            ]);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("sleep");
            c.arg("10");
            c
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut cmd);

        let started = Instant::now();
        let res = run_command_with_timeout(
            &mut cmd,
            "test_sleep",
            Duration::from_millis(200),
            64 * 1024,
            16 * 1024,
        );
        let elapsed = started.elapsed();

        assert!(elapsed < Duration::from_secs(5), "hung for {elapsed:?}");
        let err = match res {
            Ok(_) => panic_free_unreachable("expected timeout error"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("timed out"),
            "unexpected error: {err}"
        );
    }

    fn panic_free_unreachable(msg: &str) -> WhixpiError {
        WhixpiError::ExternalProcess {
            program: "test".to_string(),
            reason: msg.to_string(),
        }
    }

    #[test]
    fn run_command_with_timeout_drains_large_stdout_and_enforces_cap()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let make_writer_cmd = |bytes: usize| {
            #[cfg(windows)]
            let mut c = {
                let mut cmd = Command::new("powershell");
                cmd.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &format!("[Console]::Out.Write(('A' * {bytes}))"),
                ]);
                cmd
            };
            #[cfg(not(windows))]
            let mut c = {
                let mut cmd = Command::new("head");
                cmd.args(["-c", &bytes.to_string(), "/dev/zero"]);
                cmd
            };
            c.stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            hide_console_window(&mut c);
            c
        };

        // 1. Larger than typical 64 KiB OS pipe buffer: must drain cleanly without deadlock.
        let mut ok_cmd = make_writer_cmd(131_072);
        let out = run_command_with_timeout(
            &mut ok_cmd,
            "test_stdout",
            Duration::from_secs(10),
            256 * 1024,
            16 * 1024,
        )?;
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 131_072);

        // 2. Exceeds explicit stdout cap: must abort and return error.
        let mut cap_cmd = make_writer_cmd(131_072);
        let err = run_command_with_timeout(
            &mut cap_cmd,
            "test_stdout_cap",
            Duration::from_secs(10),
            1024,
            16 * 1024,
        );
        match err {
            Ok(_) => return Err("expected stdout cap error".into()),
            Err(e) => assert!(e.to_string().contains("exceeded"), "unexpected error: {e}"),
        }
        Ok(())
    }
}
