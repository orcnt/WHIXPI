use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

use chrono::Utc;
use whixpi_core::Result;

use crate::sanitize::sanitize_line;

const MAX_BUNDLE_LOG_LINES: usize = 200;
const MAX_BUNDLE_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

fn is_whixpi_rotating_log_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "whixpi-0.log" | "whixpi-1.log" | "whixpi-2.log" | "whixpi-3.log" | "whixpi-4.log"
    )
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

fn sanitize_multiline_block(block: &str) -> String {
    block
        .lines()
        .map(sanitize_line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Builds a previewable, double-sanitized diagnostic report suitable for attaching
/// manually to a GitHub Issue after user review.
pub fn build_diagnostic_bundle(
    logs_dir: &Path,
    app_version: &str,
    hardware_summary: &str,
    models_summary: &str,
) -> Result<String> {
    let mut out = String::new();
    out.push_str("# WHIXPI Diagnostic Bundle (Sanitized Preview)\n");
    out.push_str(&format!("Generated: {}\n", Utc::now().to_rfc3339()));
    out.push_str(&format!("Version: {}\n\n", sanitize_line(app_version)));

    out.push_str("## Hardware\n");
    out.push_str(&sanitize_multiline_block(hardware_summary));
    out.push_str("\n\n");

    out.push_str("## Models\n");
    out.push_str(&sanitize_multiline_block(models_summary));
    out.push_str("\n\n");

    out.push_str("## Recent Sanitized Logs\n");
    let mut log_files = Vec::new();
    if let Ok(dir_meta) = fs::symlink_metadata(logs_dir)
        && !is_symlink_or_reparse(&dir_meta)
        && dir_meta.is_dir()
    {
        for entry in fs::read_dir(logs_dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !is_whixpi_rotating_log_name(name) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                continue;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            log_files.push((mtime, path));
        }
    }
    log_files.sort_by_key(|(mtime, _)| *mtime);

    let mut collected: VecDeque<String> = VecDeque::with_capacity(MAX_BUNDLE_LOG_LINES);
    for (_, path) in log_files {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let mut buf = Vec::new();
        if file
            .take(MAX_BUNDLE_LOG_FILE_BYTES)
            .read_to_end(&mut buf)
            .is_ok()
        {
            let content = String::from_utf8_lossy(&buf);
            for line in content.lines() {
                if collected.len() == MAX_BUNDLE_LOG_LINES {
                    collected.pop_front();
                }
                collected.push_back(sanitize_line(line));
            }
        }
    }

    if collected.is_empty() {
        out.push_str("(no log lines available)\n");
    } else {
        for line in &collected {
            out.push_str(line);
            out.push('\n');
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_bundle_double_sanitizes_all_sections()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("whixpi-0.log"),
            r"info opening C:\Users\Someone\Movies\private.mp4 token=hf_Secret999999",
        )?;
        // Unrelated .log files must be ignored (only whixpi-[0-4].log are allowed).
        fs::write(
            dir.path().join("foreign.log"),
            "FOREIGN_LOG_SHOULD_NOT_APPEAR",
        )?;

        let bundle = build_diagnostic_bundle(
            dir.path(),
            "0.1.0",
            r"GPU: RTX 4060 Ti path=D:\Drivers\secret.dll",
            "whisper-large-v3-turbo: verified Bearer tok_xyz123",
        )?;

        assert!(!bundle.contains("Someone"));
        assert!(!bundle.contains("private.mp4"));
        assert!(!bundle.contains("hf_Secret999999"));
        assert!(!bundle.contains("secret.dll"));
        assert!(!bundle.contains("tok_xyz123"));
        assert!(!bundle.contains("FOREIGN_LOG_SHOULD_NOT_APPEAR"));
        assert!(bundle.contains("<USER>"));
        assert!(bundle.contains("[REDACTED_SECRET]"));
        Ok(())
    }
}
