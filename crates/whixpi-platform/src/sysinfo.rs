use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config_store::app_data_dirs;

const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_millis(2_000);
const NVIDIA_SMI_POLL_INTERVAL: Duration = Duration::from_millis(25);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemHardwareInfo {
    pub os_version: String,
    pub cpu_cores: usize,
    pub total_ram_mb: u64,
    pub gpu_name: Option<String>,
    pub free_vram_mb: Option<u64>,
    pub total_vram_mb: Option<u64>,
    pub is_portable_mode: bool,
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn query_total_ram_mb() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let Ok(struct_len) = u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()) else {
        return 0;
    };
    let mut status = MEMORYSTATUSEX {
        dwLength: struct_len,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };

    // SAFETY: `status` is fully initialized with `dwLength` set to its exact byte size
    // and remains exclusively borrowed for the synchronous call.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return 0;
    }
    status.ullTotalPhys / (1024 * 1024)
}

#[cfg(not(windows))]
fn query_total_ram_mb() -> u64 {
    0
}

fn parse_nvidia_smi_csv(stdout: &str) -> (Option<String>, Option<u64>, Option<u64>) {
    let Some(first_line) = stdout.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return (None, None, None);
    };
    // Parse from the right so a GPU name containing a comma cannot break numeric fields.
    let parts: Vec<&str> = first_line.rsplitn(3, ',').map(str::trim).collect();
    if parts.len() != 3 {
        return (None, None, None);
    }
    let free_vram_mb = parts[0].parse::<u64>().ok();
    let total_vram_mb = parts[1].parse::<u64>().ok();
    let gpu_name = if parts[2].is_empty() {
        None
    } else {
        Some(parts[2].to_string())
    };
    (gpu_name, total_vram_mb, free_vram_mb)
}

fn query_nvidia_gpu() -> (Option<String>, Option<u64>, Option<u64>) {
    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,memory.total,memory.free",
        "--format=csv,noheader,nounits",
    ])
    .env("LC_NUMERIC", "C")
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Ok(mut child) = cmd.spawn() else {
        return (None, None, None);
    };

    let deadline = Instant::now() + NVIDIA_SMI_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(exit_status)) => break Some(exit_status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (None, None, None);
                }
                thread::sleep(NVIDIA_SMI_POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return (None, None, None);
            }
        }
    };

    if !status.is_some_and(|s| s.success()) {
        return (None, None, None);
    }

    let Some(mut stdout_handle) = child.stdout.take() else {
        return (None, None, None);
    };

    let mut output = String::new();
    if stdout_handle.read_to_string(&mut output).is_err() {
        return (None, None, None);
    }
    parse_nvidia_smi_csv(&output)
}

/// Discovers OS, CPU, RAM, optional NVIDIA GPU/VRAM (via silent, timeout-bounded
/// `nvidia-smi` with `LC_NUMERIC=C`), and portable mode status.
pub fn query_system_info() -> SystemHardwareInfo {
    let os_version = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let cpu_cores = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let total_ram_mb = query_total_ram_mb();
    let (gpu_name, total_vram_mb, free_vram_mb) = query_nvidia_gpu();
    let is_portable_mode = app_data_dirs().map(|p| p.portable).unwrap_or(false);

    SystemHardwareInfo {
        os_version,
        cpu_cores,
        total_ram_mb,
        gpu_name,
        free_vram_mb,
        total_vram_mb,
        is_portable_mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvidia_smi_csv_line() {
        let (name, total, free) =
            parse_nvidia_smi_csv("NVIDIA GeForce RTX 4060 Ti, 16380, 14120\n");
        assert_eq!(name.as_deref(), Some("NVIDIA GeForce RTX 4060 Ti"));
        assert_eq!(total, Some(16380));
        assert_eq!(free, Some(14120));
    }

    #[test]
    fn handles_empty_or_malformed_nvidia_smi_output() {
        assert_eq!(parse_nvidia_smi_csv(""), (None, None, None));
        assert_eq!(parse_nvidia_smi_csv("not-csv"), (None, None, None));
    }

    #[test]
    fn query_system_info_returns_sane_cpu_count() {
        let info = query_system_info();
        assert!(info.cpu_cores >= 1);
        assert!(!info.os_version.is_empty());
    }
}
