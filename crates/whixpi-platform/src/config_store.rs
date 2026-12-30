use std::fs;
use std::path::PathBuf;

use directories::ProjectDirs;
use whixpi_core::{AppConfig, Result, SecurityConfig, WhixpiError};

use crate::fs_ops::atomic_write_with_retry;

const APP_CONFIG_FILE: &str = "config.toml";
const SECURITY_CONFIG_FILE: &str = "security.toml";
const SECURITY_HEADER: &str =
    "# WHIXPI Security Policy (HUMAN-ONLY).\n# MCP tools MUST NEVER modify this file.\n\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub models_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub portable: bool,
}

/// Resolves application directories without creating them.
/// If a `data\` directory OR a `portable.flag` marker file sits beside the running executable,
/// portable mode is activated and no files are stored under `%APPDATA%` / OS user profile directories.
pub fn app_data_dirs() -> Result<AppPaths> {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
        && let Some(portable) = resolve_portable_dirs(exe_dir)
    {
        return Ok(portable);
    }

    let proj = ProjectDirs::from("org", "whixpi", "WHIXPI").ok_or_else(|| {
        WhixpiError::Platform("unable to determine standard OS application directories".to_string())
    })?;

    Ok(AppPaths {
        config_dir: proj.config_dir().to_path_buf(),
        models_dir: proj.data_local_dir().join("models"),
        logs_dir: proj.data_local_dir().join("logs"),
        cache_dir: proj.cache_dir().to_path_buf(),
        portable: false,
    })
}

fn resolve_portable_dirs(exe_dir: &std::path::Path) -> Option<AppPaths> {
    let portable_root = exe_dir.join("data");
    let portable_flag = exe_dir.join("portable.flag");
    if portable_root.is_dir() || portable_flag.is_file() {
        return Some(AppPaths {
            config_dir: portable_root.join("config"),
            models_dir: portable_root.join("models"),
            logs_dir: portable_root.join("logs"),
            cache_dir: portable_root.join("cache"),
            portable: true,
        });
    }
    None
}

pub fn load_app_config(paths: &AppPaths) -> Result<AppConfig> {
    let config_path = paths.config_dir.join(APP_CONFIG_FILE);
    match fs::read_to_string(&config_path) {
        Ok(raw) => toml::from_str::<AppConfig>(&raw)
            .map_err(|err| WhixpiError::Config(format!("failed to parse config.toml: {err}"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(AppConfig::default()),
        Err(err) => Err(WhixpiError::Io(err)),
    }
}

pub fn save_app_config(paths: &AppPaths, cfg: &AppConfig) -> Result<()> {
    let rendered = toml::to_string_pretty(cfg).map_err(|err| {
        WhixpiError::Serialization(format!("failed to serialize config.toml: {err}"))
    })?;
    let config_path = paths.config_dir.join(APP_CONFIG_FILE);
    atomic_write_with_retry(&config_path, rendered.as_bytes())
}

pub fn load_security_config(paths: &AppPaths) -> Result<SecurityConfig> {
    let security_path = paths.config_dir.join(SECURITY_CONFIG_FILE);
    match fs::read_to_string(&security_path) {
        Ok(raw) => toml::from_str::<SecurityConfig>(&raw)
            .map_err(|err| WhixpiError::Config(format!("failed to parse security.toml: {err}"))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(SecurityConfig::default()),
        Err(err) => Err(WhixpiError::Io(err)),
    }
}

/// Writes `security.toml` atomically.
///
/// # Privilege-Escalation Lock
/// This function MUST only be invoked from explicit human UI actions or local manual tooling,
/// never from MCP tool handlers.
pub fn save_security_config_human_only(paths: &AppPaths, cfg: &SecurityConfig) -> Result<()> {
    let body = toml::to_string_pretty(cfg).map_err(|err| {
        WhixpiError::Serialization(format!("failed to serialize security.toml: {err}"))
    })?;
    let rendered = format!("{SECURITY_HEADER}{body}");
    let security_path = paths.config_dir.join(SECURITY_CONFIG_FILE);
    atomic_write_with_retry(&security_path, rendered.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::{GlossaryEntry, LogLevel, McpPermission};

    fn temp_paths(root: &std::path::Path) -> AppPaths {
        AppPaths {
            config_dir: root.join("config"),
            models_dir: root.join("models"),
            logs_dir: root.join("logs"),
            cache_dir: root.join("cache"),
            portable: true,
        }
    }

    #[test]
    fn app_and_security_config_roundtrip() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = temp_paths(dir.path());

        // Missing files fall back to safe defaults.
        let default_app = load_app_config(&paths)?;
        assert!(!default_app.check_updates_on_start);
        let default_sec = load_security_config(&paths)?;
        assert!(!default_sec.mcp_enabled);

        let mut app_cfg = default_app;
        app_cfg.log_level = LogLevel::Verbose;
        app_cfg.glossary.push(GlossaryEntry {
            wrong: "vikispi".to_string(),
            correct: "WHIXPI".to_string(),
            case_sensitive: false,
            whole_word: true,
        });
        save_app_config(&paths, &app_cfg)?;
        let reloaded_app = load_app_config(&paths)?;
        assert_eq!(reloaded_app, app_cfg);

        let mut sec_cfg = default_sec;
        sec_cfg.mcp_enabled = true;
        sec_cfg.mcp_allow_config_glossary = true;
        sec_cfg.allowed_roots = vec![dir.path().to_string_lossy().into_owned()];
        save_security_config_human_only(&paths, &sec_cfg)?;
        let reloaded_sec = load_security_config(&paths)?;
        assert_eq!(reloaded_sec, sec_cfg);
        assert!(reloaded_sec.check_permission(McpPermission::Read).is_ok());
        assert!(
            reloaded_sec
                .check_permission(McpPermission::UpdateApply)
                .is_err()
        );

        // Ensure config.toml and security.toml stay strictly separated.
        assert!(paths.config_dir.join("config.toml").exists());
        assert!(paths.config_dir.join("security.toml").exists());
        let app_raw = fs::read_to_string(paths.config_dir.join("config.toml"))?;
        assert!(!app_raw.contains("mcp_enabled"));
        assert!(!app_raw.contains("allowed_roots"));
        Ok(())
    }

    #[test]
    fn app_data_dirs_resolves() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let paths = app_data_dirs()?;
        assert!(!paths.config_dir.as_os_str().is_empty());
        assert!(!paths.logs_dir.as_os_str().is_empty());
        Ok(())
    }

    #[test]
    fn resolve_portable_dirs_supports_data_dir_and_portable_flag()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        assert!(resolve_portable_dirs(dir.path()).is_none());

        fs::write(dir.path().join("portable.flag"), b"")?;
        let via_flag =
            resolve_portable_dirs(dir.path()).ok_or("portable.flag must enable portable mode")?;
        assert!(via_flag.portable);
        assert_eq!(via_flag.config_dir, dir.path().join("data").join("config"));

        fs::remove_file(dir.path().join("portable.flag"))?;
        fs::create_dir(dir.path().join("data"))?;
        let via_dir =
            resolve_portable_dirs(dir.path()).ok_or("data dir must enable portable mode")?;
        assert!(via_dir.portable);
        assert_eq!(via_dir.models_dir, dir.path().join("data").join("models"));
        Ok(())
    }
}
