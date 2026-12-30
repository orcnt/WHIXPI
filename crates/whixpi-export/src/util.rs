use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use whixpi_core::{DmmDocument, ProcessingMetadata, Result, TimingStatus, WhixpiError, WordRecord};

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const MAX_RENAME_RETRIES: u32 = 8;
const BASE_RETRY_DELAY_MS: u64 = 15;
const MAX_TIMESTAMP_SECONDS: f64 = 359_999.999; // 99h 59m 59.999s
const MAX_TIMESTAMP_MILLIS: u64 = 359_999_999; // 99h 59m 59.999s
const MAX_TIMESTAMP_CENTIS: u64 = 35_999_999; // 99h 59m 59.99s

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Validates that `output_stem` is non-empty and does not end with a directory separator.
pub(crate) fn validate_output_stem(output_stem: &Path) -> Result<()> {
    if output_stem.as_os_str().is_empty() {
        return Err(WhixpiError::InvalidInput(
            "output_stem cannot be empty".to_string(),
        ));
    }
    let raw = output_stem.to_string_lossy();
    if raw.ends_with('/') || raw.ends_with('\\') {
        return Err(WhixpiError::InvalidInput(
            "output_stem must include a file stem, not end with a path separator".to_string(),
        ));
    }
    Ok(())
}

/// Appends `suffix` directly to `output_stem` without stripping dots via `with_extension`.
pub(crate) fn stem_with_suffix(output_stem: &Path, suffix: &str) -> PathBuf {
    let mut path = output_stem.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

/// Returns a validated, normalized clone of `doc` guaranteed to satisfy DMM schema 1.0.
pub(crate) fn prepare_document(doc: &DmmDocument) -> Result<DmmDocument> {
    // Preserve explicit `InvalidTiming` statuses whose raw non-finite/non-numeric
    // start/end values were already converted to `None` before reaching `whixpi-export`;
    // `whixpi_core::DmmDocument::validate_and_finalize` re-runs `WordRecord::from_raw`
    // and would otherwise reclassify them as `missing_start`/`missing_end`/`missing_both`.
    let prior_invalid: Vec<bool> = doc
        .words
        .iter()
        .map(|w| w.timing_status == TimingStatus::InvalidTiming)
        .collect();

    let mut prepared = doc.clone();
    prepared.validate_and_finalize()?;

    let mut restored_any_invalid = false;
    for (word, was_invalid) in prepared.words.iter_mut().zip(prior_invalid) {
        if was_invalid && word.timing_status != TimingStatus::InvalidTiming {
            word.timing_status = TimingStatus::InvalidTiming;
            restored_any_invalid = true;
        }
    }

    if restored_any_invalid {
        let mut timed_words = 0usize;
        let mut untimed_words = 0usize;
        let mut invalid_timing_words = 0usize;
        for word in &prepared.words {
            match word.timing_status {
                TimingStatus::Timed => timed_words += 1,
                TimingStatus::MissingStart
                | TimingStatus::MissingEnd
                | TimingStatus::MissingBoth => untimed_words += 1,
                TimingStatus::InvalidTiming => {
                    untimed_words += 1;
                    invalid_timing_words += 1;
                }
            }
        }
        prepared.validation.total_words = prepared.words.len();
        prepared.validation.timed_words = timed_words;
        prepared.validation.untimed_words = untimed_words;
        prepared.validation.invalid_timing_words = invalid_timing_words;
        prepared.validation.warning_count = prepared.warnings.len();
        if prepared.status != "failed" {
            prepared.status = if prepared.warnings.is_empty() && invalid_timing_words == 0 {
                "success".to_string()
            } else {
                "success_with_warnings".to_string()
            };
        }
    }

    // Enforce basename-only `source.file_name` (never leak local directory paths into exports).
    prepared.source.file_name = safe_file_name(&prepared.source.file_name);

    // Enforce strict allowlist even if `ffmpeg_executable` lacks path separators.
    let exe = prepared.processing.ffmpeg_executable.as_str();
    if !matches!(exe, "bundled" | "system_path" | "symphonia_native") {
        prepared.processing.ffmpeg_executable =
            ProcessingMetadata::safe_ffmpeg_label(&prepared.processing.ffmpeg_source);
    }

    // Normalize negative zero (-0.0 -> 0.0) across numeric fields for clean JSON/CSV.
    if let Some(dur) = prepared.source.duration_seconds.as_mut() {
        *dur = normalize_zero(*dur);
    }
    for s in &mut prepared.sentences {
        if let Some(v) = s.start.as_mut() {
            *v = normalize_zero(*v);
        }
        if let Some(v) = s.end.as_mut() {
            *v = normalize_zero(*v);
        }
    }
    for w in &mut prepared.words {
        if let Some(v) = w.start.as_mut() {
            *v = normalize_zero(*v);
        }
        if let Some(v) = w.end.as_mut() {
            *v = normalize_zero(*v);
        }
        if let Some(v) = w.alignment_score.as_mut() {
            *v = normalize_zero(*v);
        }
    }

    Ok(prepared)
}

#[must_use]
pub(crate) fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

/// Formats an optional finite float for CSV (`None` becomes empty string).
#[must_use]
pub(crate) fn format_opt_f64(value: Option<f64>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{}", normalize_zero(v)),
        _ => String::new(),
    }
}

/// Returns only the safe basename of a source filename (never leaks local directory paths).
#[must_use]
pub(crate) fn safe_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    sanitize_single_line(base)
}

/// Derives a display title from `source.file_name` without leaking directory paths.
#[must_use]
pub(crate) fn document_title(doc: &DmmDocument) -> String {
    let base = safe_file_name(&doc.source.file_name);
    let stem = Path::new(&base)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&base);
    sanitize_single_line(stem)
}

/// Strips CR/LF/control characters so metadata headers remain single-line.
#[must_use]
pub(crate) fn sanitize_single_line(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        let mapped = if ch == '\r' || ch == '\n' || ch == '\t' {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Normalizes CRLF/CR to LF in text content while preserving Unicode characters.
#[must_use]
pub(crate) fn normalize_newlines(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "\n")
}

/// Returns true if `start` and `end` form a valid, finite, non-negative ordered interval.
#[must_use]
pub(crate) fn valid_span(start: Option<f64>, end: Option<f64>) -> Option<(f64, f64)> {
    let (s, e) = (start?, end?);
    if !s.is_finite() || !e.is_finite() || s < 0.0 || e < s {
        return None;
    }
    Some((normalize_zero(s), normalize_zero(e)))
}

/// Returns true if a [`WordRecord`] is explicitly `Timed` with finite non-negative bounds.
#[must_use]
pub(crate) fn timed_word_span(word: &WordRecord) -> Option<(f64, f64)> {
    if word.timing_status != TimingStatus::Timed {
        return None;
    }
    valid_span(word.start, word.end)
}

#[must_use]
pub(crate) fn secs_to_millis(secs: f64) -> Option<u64> {
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let clamped = secs.min(MAX_TIMESTAMP_SECONDS);
    let rounded = (clamped * 1000.0).round();
    if !rounded.is_finite() || rounded < 0.0 {
        return None;
    }
    Some((rounded as u64).min(MAX_TIMESTAMP_MILLIS))
}

#[must_use]
pub(crate) fn secs_to_centis(secs: f64) -> Option<u64> {
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let clamped = secs.min(MAX_TIMESTAMP_SECONDS);
    let rounded = (clamped * 100.0).round();
    if !rounded.is_finite() || rounded < 0.0 {
        return None;
    }
    Some((rounded as u64).min(MAX_TIMESTAMP_CENTIS))
}

/// Converts a validated `(start, end)` pair in seconds to strictly positive-duration
/// millisecond endpoints (`start_ms < end_ms`), preventing 0 ms cues in SRT/VTT.
#[must_use]
pub(crate) fn nonzero_ms_span(start: f64, end: f64) -> Option<(u64, u64)> {
    let mut start_ms = secs_to_millis(start)?;
    let mut end_ms = secs_to_millis(end)?;
    if end_ms <= start_ms {
        if start_ms < MAX_TIMESTAMP_MILLIS {
            end_ms = start_ms + 1;
        } else {
            start_ms = MAX_TIMESTAMP_MILLIS - 1;
            end_ms = MAX_TIMESTAMP_MILLIS;
        }
    }
    Some((start_ms, end_ms))
}

#[must_use]
pub(crate) fn format_srt_ts_ms(total_ms: u64) -> String {
    let capped = total_ms.min(MAX_TIMESTAMP_MILLIS);
    let hours = capped / 3_600_000;
    let mins = (capped % 3_600_000) / 60_000;
    let rem_secs = (capped % 60_000) / 1_000;
    let ms = capped % 1_000;
    format!("{hours:02}:{mins:02}:{rem_secs:02},{ms:03}")
}

/// `HH:MM:SS,mmm` (SRT timestamp format).
#[must_use]
pub(crate) fn format_srt_ts(secs: f64) -> Option<String> {
    let total_ms = secs_to_millis(secs)?;
    Some(format_srt_ts_ms(total_ms))
}

/// `HH:MM:SS.mmm` (WebVTT timestamp format).
#[must_use]
pub(crate) fn format_vtt_ts_ms(total_ms: u64) -> String {
    let capped = total_ms.min(MAX_TIMESTAMP_MILLIS);
    let hours = capped / 3_600_000;
    let mins = (capped % 3_600_000) / 60_000;
    let rem_secs = (capped % 60_000) / 1_000;
    let ms = capped % 1_000;
    format!("{hours:02}:{mins:02}:{rem_secs:02}.{ms:03}")
}

/// `MM:SS` (Markdown paragraph timestamp; minutes grow past 59 without dropping hours).
#[must_use]
pub(crate) fn format_mm_ss(secs: f64) -> Option<String> {
    let total_ms = secs_to_millis(secs)?;
    let total_secs = total_ms / 1_000;
    let mins = total_secs / 60;
    let rem_secs = total_secs % 60;
    Some(format!("{mins:02}:{rem_secs:02}"))
}

/// `MM:SS.xx` (LRC centisecond timestamp; minutes grow past 59 without dropping hours).
#[must_use]
pub(crate) fn format_lrc_ts(secs: f64) -> Option<String> {
    let total_cs = secs_to_centis(secs)?;
    let mins = total_cs / 6000;
    let rem_secs = (total_cs % 6000) / 100;
    let cs = total_cs % 100;
    Some(format!("{mins:02}:{rem_secs:02}.{cs:02}"))
}

/// `H:MM:SS.cc` (ASS v4+ timestamp format).
#[must_use]
pub(crate) fn format_ass_ts(secs: f64) -> Option<String> {
    let total_cs = secs_to_centis(secs)?;
    let hours = total_cs / 360_000;
    let mins = (total_cs % 360_000) / 6_000;
    let rem_secs = (total_cs % 6_000) / 100;
    let cs = total_cs % 100;
    Some(format!("{hours}:{mins:02}:{rem_secs:02}.{cs:02}"))
}

/// Writes UTF-8 text atomically, guaranteeing no leading UTF-8 BOM (`0xEF 0xBB 0xBF`).
pub(crate) fn write_utf8_no_bom(path: &Path, content: &str) -> Result<()> {
    let stripped = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let bytes = stripped.as_bytes();
    if bytes.starts_with(&UTF8_BOM) {
        return Err(WhixpiError::Export(
            "refusing to write UTF-8 BOM prefix".to_string(),
        ));
    }
    write_bytes_atomic(path, bytes)
}

/// Writes `bytes` to `path` via a sibling temp file + `sync_all` + Windows AV-retry rename.
pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let parent_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_name = format!(".whixpi_export_{pid}_{seq}.tmp");
    let tmp_path = parent_dir.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(WhixpiError::Io(err));
    }

    let mut attempt = 0u32;
    loop {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let os_code = err.raw_os_error();
                let is_transient_win_lock = cfg!(windows) && matches!(os_code, Some(5) | Some(32));
                if is_transient_win_lock && attempt < MAX_RENAME_RETRIES {
                    attempt += 1;
                    thread::sleep(Duration::from_millis(
                        BASE_RETRY_DELAY_MS * u64::from(attempt),
                    ));
                    continue;
                }
                let _ = fs::remove_file(&tmp_path);
                return Err(WhixpiError::Io(err));
            }
        }
    }
}
