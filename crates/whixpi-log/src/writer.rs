use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use parking_lot::Mutex;
use tracing_subscriber::fmt::MakeWriter;
use whixpi_core::Result;

use crate::sanitize::sanitize_line;

pub const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_LOG_FILES: usize = 5;
pub const MAX_LOG_AGE_DAYS: u64 = 14;
const PENDING_LINE_LIMIT_BYTES: usize = 64 * 1024;

/// Returns a cut index `<= limit` that avoids splitting a valid multi-byte UTF-8 sequence.
/// Falls back to `limit` if more than 3 consecutive continuation bytes appear (invalid UTF-8)
/// so chunk draining always makes forward progress.
fn utf8_safe_split_index(bytes: &[u8], limit: usize) -> usize {
    let mut cut = limit.min(bytes.len());
    let min_cut = cut.saturating_sub(3);
    while cut > min_cut && bytes.get(cut).is_some_and(|b| (b & 0xC0) == 0x80) {
        cut -= 1;
    }
    if cut == 0 || bytes.get(cut).is_some_and(|b| (b & 0xC0) == 0x80) {
        limit.min(bytes.len())
    } else {
        cut
    }
}

#[derive(Debug)]
struct WriterState {
    logs_dir: PathBuf,
    active_slot: usize,
    active_size: u64,
}

/// Thread-safe, non-cascading rolling log writer (`5 MiB x 5` fixed slots `whixpi-0.log`..`whixpi-4.log`).
/// Every handle buffers its own incomplete line locally so concurrent partial writes never
/// interleave across threads; each complete line passes through `sanitize_line` before hitting
/// disk, and handles are released between writes so `purge_all_logs` works cleanly on Windows.
#[derive(Debug)]
pub struct SanitizingRollingWriter {
    state: Arc<Mutex<WriterState>>,
    pending_line: Vec<u8>,
}

impl Clone for SanitizingRollingWriter {
    fn clone(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
            pending_line: Vec::new(),
        }
    }
}

impl Drop for SanitizingRollingWriter {
    fn drop(&mut self) {
        if !self.pending_line.is_empty() {
            let chunk = std::mem::take(&mut self.pending_line);
            let trimmed = chunk.strip_suffix(b"\r").unwrap_or(&chunk);
            let mut state = self.state.lock();
            let _ = Self::emit_sanitized_line(&mut state, trimmed);
        }
    }
}

fn slot_path(logs_dir: &Path, slot: usize) -> PathBuf {
    logs_dir.join(format!("whixpi-{slot}.log"))
}

fn is_log_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
}

fn prune_stale_logs(logs_dir: &Path) {
    let max_age = Duration::from_secs(MAX_LOG_AGE_DAYS * 24 * 60 * 60);
    let now = SystemTime::now();
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_log_file(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if let Ok(age) = now.duration_since(modified)
            && age > max_age
        {
            let _ = fs::remove_file(&path);
        }
    }
}

fn select_initial_slot(logs_dir: &Path) -> (usize, u64) {
    let mut newest_open: Option<(SystemTime, usize, u64)> = None;
    let mut oldest_any: Option<(SystemTime, usize)> = None;

    for slot in 0..MAX_LOG_FILES {
        let path = slot_path(logs_dir, slot);
        let Ok(meta) = fs::metadata(&path) else {
            return (slot, 0);
        };
        let len = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);

        if len < MAX_LOG_FILE_BYTES {
            let replace = newest_open.is_none_or(|(best_time, _, _)| mtime >= best_time);
            if replace {
                newest_open = Some((mtime, slot, len));
            }
        }
        let replace_oldest = oldest_any.is_none_or(|(old_time, _)| mtime < old_time);
        if replace_oldest {
            oldest_any = Some((mtime, slot));
        }
    }

    if let Some((_, slot, len)) = newest_open {
        return (slot, len);
    }

    let slot = oldest_any.map_or(0, |(_, s)| s);
    let _ = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(slot_path(logs_dir, slot));
    (slot, 0)
}

impl SanitizingRollingWriter {
    pub fn new(logs_dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&logs_dir)?;
        prune_stale_logs(&logs_dir);
        let (active_slot, active_size) = select_initial_slot(&logs_dir);

        Ok(Self {
            state: Arc::new(Mutex::new(WriterState {
                logs_dir,
                active_slot,
                active_size,
            })),
            pending_line: Vec::new(),
        })
    }

    fn emit_sanitized_line(state: &mut WriterState, raw_line: &[u8]) -> io::Result<()> {
        let decoded = String::from_utf8_lossy(raw_line);
        let clean = sanitize_line(&decoded);
        let mut line_bytes = clean.into_bytes();
        line_bytes.push(b'\n');

        let add_len = u64::try_from(line_bytes.len()).unwrap_or(u64::MAX);
        if !state.logs_dir.exists() {
            fs::create_dir_all(&state.logs_dir)?;
        }

        // Sync active_size if the current slot file was deleted externally (e.g., purge_all_logs).
        let mut current_path = slot_path(&state.logs_dir, state.active_slot);
        match fs::metadata(&current_path) {
            Ok(meta) => state.active_size = meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => state.active_size = 0,
            Err(_) => {}
        }

        if state.active_size.saturating_add(add_len) > MAX_LOG_FILE_BYTES && state.active_size > 0 {
            state.active_slot = (state.active_slot + 1) % MAX_LOG_FILES;
            state.active_size = 0;
            current_path = slot_path(&state.logs_dir, state.active_slot);
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&current_path)?;
            file.write_all(&line_bytes)?;
            state.active_size = add_len;
            return Ok(());
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current_path)?;
        file.write_all(&line_bytes)?;
        state.active_size = state.active_size.saturating_add(add_len);
        Ok(())
    }
}

impl Write for SanitizingRollingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending_line.extend_from_slice(buf);

        let mut ready_lines: Vec<Vec<u8>> = Vec::new();
        while let Some(nl_pos) = self.pending_line.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.pending_line.drain(..=nl_pos).collect();
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            ready_lines.push(line);
        }

        while self.pending_line.len() > PENDING_LINE_LIMIT_BYTES {
            let cut = utf8_safe_split_index(&self.pending_line, PENDING_LINE_LIMIT_BYTES);
            let chunk: Vec<u8> = self.pending_line.drain(..cut).collect();
            ready_lines.push(chunk);
        }

        if !ready_lines.is_empty() {
            let mut state = self.state.lock();
            for line in &ready_lines {
                Self::emit_sanitized_line(&mut state, line)?;
            }
        }

        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending_line.is_empty() {
            let chunk = std::mem::take(&mut self.pending_line);
            let trimmed = chunk.strip_suffix(b"\r").unwrap_or(&chunk);
            let mut state = self.state.lock();
            Self::emit_sanitized_line(&mut state, trimmed)?;
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for SanitizingRollingWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Removes all `.log` files inside `logs_dir`, returning the number of deleted files.
pub fn purge_all_logs(logs_dir: &Path) -> Result<usize> {
    if !logs_dir.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for entry in fs::read_dir(logs_dir)? {
        let entry = entry?;
        let path = entry.path();
        if is_log_file(&path) {
            fs::remove_file(&path)?;
            removed = removed.saturating_add(1);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::test_runner::TestRunner;

    #[test]
    fn writer_sanitizes_split_tokens_across_writes()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        writer.write_all(b"token=hf_")?;
        writer.write_all(b"SplitSecret98765 path=D:\\Gizli\\video_adi.mp4\n")?;
        writer.flush()?;

        let content = fs::read_to_string(dir.path().join("whixpi-0.log"))?;
        assert!(!content.contains("SplitSecret98765"));
        assert!(!content.contains("video_adi"));
        assert!(content.contains("[REDACTED_SECRET]"));
        assert!(content.contains("<PATH:ext=.mp4,non_ascii=false>"));
        Ok(())
    }

    #[test]
    fn writer_rotates_non_cascading_within_five_slots()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        let payload = format!("{}\n", "x".repeat(1000));
        // ~5.6 MiB forces rollover from slot 0 -> slot 1 while staying <= 5 slots.
        for _ in 0..5_600 {
            writer.write_all(payload.as_bytes())?;
        }
        writer.flush()?;

        let mut count = 0usize;
        let mut total_bytes = 0u64;
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            let path = entry.path();
            if is_log_file(&path) {
                count += 1;
                let len = entry.metadata()?.len();
                assert!(len <= MAX_LOG_FILE_BYTES);
                total_bytes += len;
            }
        }
        assert!((2..=MAX_LOG_FILES).contains(&count));
        assert!(total_bytes <= MAX_LOG_FILE_BYTES * (MAX_LOG_FILES as u64));

        let removed = purge_all_logs(dir.path())?;
        assert_eq!(removed, count);
        Ok(())
    }

    #[test]
    fn proptest_writer_output_never_leaks_pii()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let writer =
            std::cell::RefCell::new(SanitizingRollingWriter::new(dir.path().to_path_buf())?);
        let mut runner = TestRunner::default();
        let strategy = ("[a-zğüşöç]{5,12}", "[A-Za-z0-9]{10,20}");

        runner
            .run(&strategy, |(user, secret)| {
                if ["user", "path", "none", "true", "false"]
                    .iter()
                    .any(|k| user.contains(k))
                {
                    return Ok(());
                }
                let line = format!(r"job C:\Users\{user}\Clips\secret.mp4 hf_{secret}");
                let bytes = line.as_bytes();
                let mid = bytes.len() / 2;
                let mut w = writer.borrow_mut();
                let res = w
                    .write_all(&bytes[..mid])
                    .and_then(|()| w.write_all(&bytes[mid..]))
                    .and_then(|()| w.write_all(b"\n"));
                proptest::prop_assert!(res.is_ok());
                Ok(())
            })
            .map_err(|err| format!("proptest failure: {err}"))?;
        writer.borrow_mut().flush()?;

        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            if is_log_file(&entry.path()) {
                let text = fs::read_to_string(entry.path())?;
                assert!(!text.contains(r"C:\Users\"));
                assert!(!text.contains("secret.mp4"));
                assert!(!text.contains("hf_"));
            }
        }
        Ok(())
    }

    #[test]
    fn writer_multithreaded_partial_writes_do_not_interleave_or_leak()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let root_writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;

        let results: Vec<io::Result<()>> = std::thread::scope(|s| {
            let mut handles = Vec::new();
            for tid in 0..8usize {
                let mut w = root_writer.make_writer();
                handles.push(s.spawn(move || -> io::Result<()> {
                    for seq in 0..50usize {
                        let p1 = format!("tid={tid} seq={seq} path=C:\\Users\\Alparslan Orç");
                        let p2 = format!("un\\Masaüstü\\Gizli_{tid}_{seq}.mp4 hf_");
                        let p3 = format!("Tok{tid}_{seq} password=Pw{tid}_{seq} ");
                        let p4 = format!("end_tid={tid} end_seq={seq}\n");

                        w.write_all(p1.as_bytes())?;
                        std::thread::yield_now();
                        w.write_all(p2.as_bytes())?;
                        std::thread::yield_now();
                        w.write_all(p3.as_bytes())?;
                        std::thread::yield_now();
                        w.write_all(p4.as_bytes())?;
                    }
                    w.flush()
                }));
            }
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|_| Err(io::Error::other("worker thread panicked")))
                })
                .collect()
        });

        for res in results {
            res?;
        }

        let content = fs::read_to_string(dir.path().join("whixpi-0.log"))?;
        let lines: Vec<&str> = content.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 8 * 50, "expected 400 complete lines");

        let mut seen = std::collections::BTreeSet::new();
        for line in lines {
            for forbidden in ["Alparslan", "Orçun", "Masaüstü", "Gizli", "hf_Tok", "Pw"] {
                assert!(!line.contains(forbidden), "leaked `{forbidden}` in: {line}");
            }
            assert!(
                line.contains("<USER>\\<PATH:ext=.mp4,non_ascii=true>"),
                "bad path token: {line}"
            );
            assert!(
                line.contains("[REDACTED_SECRET]"),
                "missing secret marker: {line}"
            );
            assert!(
                line.contains("password=[REDACTED_SECRET]"),
                "bad password marker: {line}"
            );

            let tid = line
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix("tid="))
                .ok_or("missing tid")?;
            let seq = line
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix("seq="))
                .ok_or("missing seq")?;
            let end_tid = line
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix("end_tid="))
                .ok_or("missing end_tid")?;
            let end_seq = line
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix("end_seq="))
                .ok_or("missing end_seq")?;
            assert_eq!(tid, end_tid, "cross-thread line interleave: {line}");
            assert_eq!(seq, end_seq, "line sequence interleave: {line}");
            assert!(
                seen.insert((tid.to_string(), seq.to_string())),
                "duplicate line: {line}"
            );
        }
        assert_eq!(seen.len(), 8 * 50);
        Ok(())
    }

    #[test]
    fn writer_clone_starts_empty_and_drop_flushes_partial_line()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut parent = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        parent.write_all(b"parent_part=1 password=Par")?;

        {
            let mut child = parent.clone();
            child.write_all(b"child_only=ok hf_ChildSecret99")?;
            // Dropped without trailing newline or explicit flush.
        }

        parent.write_all(b"entSecret88\n")?;
        parent.flush()?;

        let content = fs::read_to_string(dir.path().join("whixpi-0.log"))?;
        let lines: Vec<&str> = content.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines.len(), 2, "expected 2 isolated lines, got: {lines:?}");
        assert!(!content.contains("ChildSecret99"));
        assert!(!content.contains("ParentSecret88"));
        assert!(lines[0].contains("child_only=ok") && lines[0].contains("[REDACTED_SECRET]"));
        assert!(!lines[0].contains("parent_part=1"));
        assert!(
            lines[1].contains("parent_part=1") && lines[1].contains("password=[REDACTED_SECRET]")
        );
        Ok(())
    }

    #[test]
    fn writer_64k_overflow_splits_on_utf8_char_boundary_without_replacement_char()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;

        // Place a 2-byte Turkish character (`ç`: [0xC3, 0xA7]) straddling byte 65_536.
        let mut payload = vec![b'a'; PENDING_LINE_LIMIT_BYTES - 1];
        payload.extend_from_slice("çğüşöı".as_bytes());
        writer.write_all(&payload)?;
        writer.flush()?;

        let content = fs::read_to_string(dir.path().join("whixpi-0.log"))?;
        assert!(
            !content.contains('\u{FFFD}'),
            "UTF-8 char was split into U+FFFD"
        );
        assert!(
            content.contains("çğüşöı"),
            "Turkish tail was corrupted: {content}"
        );

        // Also test a lead byte arriving right past the 64 KiB cap with its continuation in the next write.
        let dir2 = tempfile::tempdir()?;
        let mut writer2 = SanitizingRollingWriter::new(dir2.path().to_path_buf())?;
        let mut chunk1 = vec![b'b'; PENDING_LINE_LIMIT_BYTES];
        chunk1.extend_from_slice(&"ç".as_bytes()[..1]);
        writer2.write_all(&chunk1)?;
        writer2.write_all(&"ç".as_bytes()[1..])?;
        writer2.write_all(b"son\n")?;
        writer2.flush()?;

        let content2 = fs::read_to_string(dir2.path().join("whixpi-0.log"))?;
        assert!(
            !content2.contains('\u{FFFD}'),
            "split lead/cont bytes produced U+FFFD"
        );
        assert!(
            content2.contains("çson"),
            "expected intact Turkish char across cap: {content2}"
        );

        // Pure invalid continuation bytes must still make forward progress without panic.
        let invalid = vec![0x80_u8; PENDING_LINE_LIMIT_BYTES + 10];
        assert_eq!(
            utf8_safe_split_index(&invalid, PENDING_LINE_LIMIT_BYTES),
            PENDING_LINE_LIMIT_BYTES
        );
        Ok(())
    }
}
