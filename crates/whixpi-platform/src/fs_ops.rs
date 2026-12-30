use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use whixpi_core::{Result, WhixpiError};

const MAX_ATTEMPTS: usize = 5;
const BASE_BACKOFF_MS: u64 = 25;
const WIN32_ERROR_ACCESS_DENIED: i32 = 5;
const WIN32_ERROR_SHARING_VIOLATION: i32 = 32;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn is_retryable_windows_io_error(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(WIN32_ERROR_SHARING_VIOLATION | WIN32_ERROR_ACCESS_DENIED)
    )
}

fn temp_sibling_path(target: &Path) -> Result<PathBuf> {
    let file_name = target
        .file_name()
        .ok_or_else(|| WhixpiError::InvalidInput("target path has no file name".to_string()))?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_name = format!("{}.{pid}.{seq}.tmp", file_name.to_string_lossy());
    let mut path = target.to_path_buf();
    path.set_file_name(tmp_name);
    Ok(path)
}

fn backup_sibling_path(target: &Path) -> Result<PathBuf> {
    let file_name = target
        .file_name()
        .ok_or_else(|| WhixpiError::InvalidInput("target path has no file name".to_string()))?;
    let bak_name = format!("{}.bak", file_name.to_string_lossy());
    let mut path = target.to_path_buf();
    path.set_file_name(bak_name);
    Ok(path)
}

/// Atomically writes `bytes` to `path` via a same-directory `.tmp` file (`sync_all()`),
/// maintaining a `.bak` copy of the prior contents and retrying transient Windows
/// antivirus/indexer locks (`ERROR_SHARING_VIOLATION` / `ERROR_ACCESS_DENIED`).
pub fn atomic_write_with_retry(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp_path = temp_sibling_path(path)?;
    let bak_path = backup_sibling_path(path)?;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(WhixpiError::Io(err));
    }

    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..MAX_ATTEMPTS {
        let backup_step = if path.exists() {
            fs::copy(path, &bak_path).map(|_| ())
        } else {
            Ok(())
        };

        let replace_res = backup_step.and_then(|()| fs::rename(&tmp_path, path));
        match replace_res {
            Ok(()) => return Ok(()),
            Err(err) if is_retryable_windows_io_error(&err) && attempt + 1 < MAX_ATTEMPTS => {
                last_err = Some(err);
                let delay_ms = BASE_BACKOFF_MS.saturating_mul(1u64 << attempt);
                thread::sleep(Duration::from_millis(delay_ms));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(WhixpiError::Io(err));
            }
        }
    }

    let _ = fs::remove_file(&tmp_path);
    match last_err {
        Some(err) => Err(WhixpiError::Io(err)),
        None => Err(WhixpiError::Platform(
            "atomic write failed without captured OS error".to_string(),
        )),
    }
}

/// Checks available non-privileged disk space on the filesystem backing `dir`.
/// Walks upward to the nearest existing ancestor if `dir` does not exist yet.
pub fn check_free_disk_space(dir: &Path, required_bytes: u64) -> Result<u64> {
    let mut probe = dir.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return Err(WhixpiError::InvalidInput(
                "cannot resolve an existing ancestor directory for disk space check".to_string(),
            ));
        }
    }

    let available_bytes = fs4::available_space(&probe)?;
    if available_bytes < required_bytes {
        return Err(WhixpiError::InsufficientDiskSpace {
            required_bytes,
            available_bytes,
        });
    }
    Ok(available_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_replaces_and_backs_up()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("sample.json");

        atomic_write_with_retry(&target, b"first-version")?;
        assert_eq!(fs::read(&target)?, b"first-version");

        atomic_write_with_retry(&target, b"second-version")?;
        assert_eq!(fs::read(&target)?, b"second-version");

        let bak = dir.path().join("sample.json.bak");
        assert!(bak.exists());
        assert_eq!(fs::read(&bak)?, b"first-version");

        // No leftover .tmp files should remain.
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            let name = entry.file_name();
            assert!(!name.to_string_lossy().ends_with(".tmp"));
        }
        Ok(())
    }

    #[test]
    fn atomic_write_creates_nested_parent_dirs()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("a").join("b").join("c.toml");
        atomic_write_with_retry(&target, b"ok = true\n")?;
        assert_eq!(fs::read_to_string(&target)?, "ok = true\n");
        Ok(())
    }

    #[test]
    fn disk_space_check_accepts_tiny_and_rejects_impossible()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let available = check_free_disk_space(dir.path(), 1)?;
        assert!(available >= 1);

        let missing_child = dir.path().join("does-not-exist-yet").join("sub");
        let available_ancestor = check_free_disk_space(&missing_child, 1)?;
        assert!(available_ancestor >= 1);

        let err = check_free_disk_space(dir.path(), u64::MAX);
        assert!(matches!(
            err,
            Err(WhixpiError::InsufficientDiskSpace { .. })
        ));
        Ok(())
    }
}
