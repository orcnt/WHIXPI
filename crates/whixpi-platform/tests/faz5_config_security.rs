//! Faz 5 adversarial configuration, portable isolation, fail-closed security, and atomic write tests for `whixpi-platform`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use tempfile::TempDir;
use whixpi_core::{
    AppConfig, ContentMode, GlossaryEntry, HistoryMode, LogLevel, McpPermission, OutputFormat,
    SecurityConfig, UiLanguage, UiTheme, WhixpiError,
};
use whixpi_platform::{
    AppPaths, app_data_dirs, atomic_write_with_retry, check_free_disk_space, load_app_config,
    load_security_config, save_app_config, save_security_config_human_only,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CHILD_ENV_KEY: &str = "WHIXPI_FAZ5_PORTABLE_PROBE_MODE";

const ALL_MCP_PERMISSIONS: [McpPermission; 7] = [
    McpPermission::Read,
    McpPermission::Transcribe,
    McpPermission::ConfigGlossary,
    McpPermission::ModelManage,
    McpPermission::BatchQueue,
    McpPermission::UpdateCheck,
    McpPermission::UpdateApply,
];

fn temp_app_paths(root: &Path) -> AppPaths {
    AppPaths {
        config_dir: root.join("config"),
        models_dir: root.join("models"),
        logs_dir: root.join("logs"),
        cache_dir: root.join("cache"),
        portable: true,
    }
}

fn assert_all_mcp_permissions_denied(sec: &SecurityConfig) {
    assert!(
        !sec.mcp_enabled,
        "fail-closed policy must keep mcp_enabled == false"
    );
    for perm in ALL_MCP_PERMISSIONS {
        assert!(
            matches!(
                sec.check_permission(perm),
                Err(WhixpiError::McpPermissionDenied(_))
            ),
            "expected McpPermissionDenied for {perm:?}"
        );
    }
}

fn spawn_isolated_portable_probe(
    test_name: &str,
    mode: &str,
    create_flag: bool,
    create_data_dir: bool,
) -> TestResult {
    let stage = TempDir::new()?;
    let current = std::env::current_exe()?;
    let exe_name = current.file_name().ok_or("current_exe missing file name")?;
    let staged_exe = stage.path().join(exe_name);
    if fs::hard_link(&current, &staged_exe).is_err() {
        fs::copy(&current, &staged_exe)?;
    }

    if create_flag {
        fs::write(stage.path().join("portable.flag"), b"")?;
    }
    if create_data_dir {
        fs::create_dir_all(stage.path().join("data"))?;
    }

    let mut cmd = Command::new(&staged_exe);
    cmd.args(["--exact", test_name, "--nocapture"])
        .env(CHILD_ENV_KEY, mode);
    let mut last_err = None;
    let mut output_opt = None;
    for attempt in 0..16 {
        match cmd.output() {
            Ok(out) => {
                output_opt = Some(out);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 15 => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => return Err(err.into()),
        }
    }
    let output = match output_opt {
        Some(out) => out,
        None => {
            return Err(last_err
                .unwrap_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::ExecutableFileBusy, "busy")
                })
                .into());
        }
    };

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "isolated portable child failed (mode={mode}, status={:?}):\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}",
            output.status.code()
        )
        .into());
    }
    Ok(())
}

fn count_tmp_files(dir: &Path) -> Result<usize, Box<dyn std::error::Error>> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut count = 0usize;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().ends_with(".tmp") {
            count += 1;
        }
    }
    Ok(count)
}

#[test]
fn portable_flag_isolates_all_app_dirs_under_exe_folder() -> TestResult {
    if std::env::var(CHILD_ENV_KEY).as_deref() == Ok("flag") {
        let exe_dir = std::env::current_exe()?
            .parent()
            .ok_or("exe missing parent")?
            .to_path_buf();
        let data_root = exe_dir.join("data");
        let paths = app_data_dirs()?;

        assert!(paths.portable, "portable.flag must activate portable mode");
        assert_eq!(paths.config_dir, data_root.join("config"));
        assert_eq!(paths.models_dir, data_root.join("models"));
        assert_eq!(paths.logs_dir, data_root.join("logs"));
        assert_eq!(paths.cache_dir, data_root.join("cache"));

        for dir in [
            &paths.config_dir,
            &paths.models_dir,
            &paths.logs_dir,
            &paths.cache_dir,
        ] {
            assert!(
                dir.starts_with(&data_root),
                "portable dir escaped exe/data root: {}",
                dir.display()
            );
        }

        // Verify saving config & security stays strictly inside the isolated portable root.
        save_app_config(&paths, &AppConfig::default())?;
        save_security_config_human_only(&paths, &SecurityConfig::default())?;
        assert!(paths.config_dir.join("config.toml").is_file());
        assert!(paths.config_dir.join("security.toml").is_file());
        return Ok(());
    }

    spawn_isolated_portable_probe(
        "portable_flag_isolates_all_app_dirs_under_exe_folder",
        "flag",
        true,
        false,
    )
}

#[test]
fn data_dir_without_flag_also_isolates_all_app_dirs_under_exe_folder() -> TestResult {
    if std::env::var(CHILD_ENV_KEY).as_deref() == Ok("data_dir") {
        let exe_dir = std::env::current_exe()?
            .parent()
            .ok_or("exe missing parent")?
            .to_path_buf();
        let data_root = exe_dir.join("data");
        let paths = app_data_dirs()?;

        assert!(
            paths.portable,
            "adjacent data/ folder must activate portable mode"
        );
        assert_eq!(paths.config_dir, data_root.join("config"));
        assert_eq!(paths.models_dir, data_root.join("models"));
        assert_eq!(paths.logs_dir, data_root.join("logs"));
        assert_eq!(paths.cache_dir, data_root.join("cache"));
        return Ok(());
    }

    spawn_isolated_portable_probe(
        "data_dir_without_flag_also_isolates_all_app_dirs_under_exe_folder",
        "data_dir",
        false,
        true,
    )
}

#[test]
fn absent_portable_markers_resolves_standard_non_portable_dirs() -> TestResult {
    if std::env::var(CHILD_ENV_KEY).as_deref() == Ok("standard") {
        let exe_dir = std::env::current_exe()?
            .parent()
            .ok_or("exe missing parent")?
            .to_path_buf();
        let paths = app_data_dirs()?;

        assert!(
            !paths.portable,
            "expected non-portable mode without flag/data dir"
        );
        assert!(!paths.config_dir.starts_with(&exe_dir));
        assert!(!paths.models_dir.starts_with(&exe_dir));
        assert!(!paths.logs_dir.starts_with(&exe_dir));
        assert!(!paths.cache_dir.starts_with(&exe_dir));
        return Ok(());
    }

    spawn_isolated_portable_probe(
        "absent_portable_markers_resolves_standard_non_portable_dirs",
        "standard",
        false,
        false,
    )
}

#[test]
fn missing_security_toml_fails_closed_for_all_permissions() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    assert!(!paths.config_dir.join("security.toml").exists());

    let sec = load_security_config(&paths)?;
    assert_all_mcp_permissions_denied(&sec);
    assert!(!sec.mcp_allow_config_glossary);
    assert!(!sec.mcp_allow_model_manage);
    assert!(!sec.mcp_allow_batch_queue);
    assert!(!sec.mcp_allow_update_check);
    assert!(!sec.mcp_allow_update_apply);
    assert!(!sec.allow_unverified_local_models);
    assert!(sec.allowed_roots.is_empty());
    Ok(())
}

#[test]
fn corrupt_security_toml_payloads_fail_closed_with_config_error() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    fs::create_dir_all(&paths.config_dir)?;
    let sec_path = paths.config_dir.join("security.toml");

    let corrupt_payloads: &[&[u8]] = &[
        b"[[[broken = == toml",
        b"mcp_enabled = \"true\"\n",
        b"mcp_enabled = 1\n",
        b"allowed_roots = \"C:\\\\Users\"\n",
        b"mcp_enabled = false\nmcp_enabled = true\n",
        b"security_version = -5\n",
        b"\x00\xFF\xFE\x01NOT_UTF8_TOML",
    ];

    for (idx, payload) in corrupt_payloads.iter().enumerate() {
        fs::write(&sec_path, payload)?;
        let res = load_security_config(&paths);
        assert!(
            matches!(res, Err(WhixpiError::Config(_) | WhixpiError::Io(_))),
            "corrupt payload #{idx} must fail closed, got: {res:?}"
        );
        // Any caller falling back to default on Err still receives a fail-closed policy.
        let fallback = res.unwrap_or_default();
        assert_all_mcp_permissions_denied(&fallback);
    }
    Ok(())
}

#[test]
fn truncated_security_toml_fails_closed_at_mid_token_boundaries() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    fs::create_dir_all(&paths.config_dir)?;
    let sec_path = paths.config_dir.join("security.toml");

    let truncated_cases = [
        "security_version = 1\nmcp_enabled = tr",
        "security_version = 1\nmcp_enabled = true\nallowed_roots = [\"C:\\\\Media",
        "security_version = 1\nmcp_enabled = true\nallowed_roots = [",
        "security_version =",
        "[unclosed_table\nmcp_enabled = true\n",
    ];

    for raw in truncated_cases {
        fs::write(&sec_path, raw.as_bytes())?;
        let res = load_security_config(&paths);
        assert!(
            matches!(res, Err(WhixpiError::Config(_))),
            "truncated security.toml `{raw}` must return Config error, got: {res:?}"
        );
    }
    Ok(())
}

#[test]
fn empty_or_comment_only_security_toml_stays_fail_closed() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    fs::create_dir_all(&paths.config_dir)?;
    let sec_path = paths.config_dir.join("security.toml");

    for raw in ["", "# human-only security policy\n# all defaults\n"] {
        fs::write(&sec_path, raw.as_bytes())?;
        let sec = load_security_config(&paths)?;
        assert_all_mcp_permissions_denied(&sec);
        assert!(!sec.mcp_allow_config_glossary);
        assert!(!sec.mcp_allow_model_manage);
        assert!(!sec.mcp_allow_batch_queue);
        assert!(!sec.mcp_allow_update_check);
        assert!(!sec.mcp_allow_update_apply);
    }
    Ok(())
}

#[test]
fn master_switch_off_overrides_all_enabled_sub_switches() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    let sec = SecurityConfig {
        security_version: 1,
        mcp_enabled: false,
        mcp_allow_read: true,
        mcp_allow_transcribe: true,
        mcp_allow_config_glossary: true,
        mcp_allow_model_manage: true,
        mcp_allow_batch_queue: true,
        mcp_allow_update_check: true,
        mcp_allow_update_apply: true,
        allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
        allow_unverified_local_models: false,
    };

    save_security_config_human_only(&paths, &sec)?;
    let loaded = load_security_config(&paths)?;
    assert_eq!(loaded, sec);
    assert_all_mcp_permissions_denied(&loaded);
    Ok(())
}

#[test]
fn atomic_write_concurrent_readers_never_see_torn_or_partial_file() -> TestResult {
    let dir = TempDir::new()?;
    let target = dir.path().join("concurrent_state.toml");

    let payload_a = Arc::new(format!("HEADER_A\n{}\nFOOTER_A\n", "A".repeat(16_384)));
    let payload_b = Arc::new(format!("HEADER_B\n{}\nFOOTER_B\n", "B".repeat(16_384)));
    atomic_write_with_retry(&target, payload_a.as_bytes())?;

    let done = Arc::new(AtomicBool::new(false));
    let reads_ok = Arc::new(AtomicUsize::new(0));
    let mut reader_handles = Vec::new();

    for _ in 0..4usize {
        let p = target.clone();
        let a = Arc::clone(&payload_a);
        let b = Arc::clone(&payload_b);
        let d = Arc::clone(&done);
        let counter = Arc::clone(&reads_ok);
        reader_handles.push(thread::spawn(move || -> Result<(), String> {
            while !d.load(Ordering::Acquire) {
                match fs::read_to_string(&p) {
                    Ok(content) => {
                        if content != *a && content != *b {
                            return Err(format!(
                                "reader observed torn/corrupt file of {} bytes (prefix: {:?})",
                                content.len(),
                                content.chars().take(24).collect::<String>()
                            ));
                        }
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => {
                        // Transient Windows sharing/rename lock while reading is acceptable;
                        // a torn partial payload is never acceptable.
                    }
                }
            }
            Ok(())
        }));
    }

    for i in 0..60usize {
        let bytes = if i % 2 == 0 {
            payload_b.as_bytes()
        } else {
            payload_a.as_bytes()
        };
        atomic_write_with_retry(&target, bytes)?;
    }

    done.store(true, Ordering::Release);
    for h in reader_handles {
        let res = h.join().map_err(|_| "reader thread panicked")?;
        res.map_err(std::io::Error::other)?;
    }

    assert!(
        reads_ok.load(Ordering::Relaxed) > 0,
        "expected successful concurrent reads"
    );
    assert_eq!(
        count_tmp_files(dir.path())?,
        0,
        "leftover .tmp files found after atomic writes"
    );
    let final_body = fs::read_to_string(&target)?;
    assert!(final_body == *payload_a || final_body == *payload_b);
    let bak_body = fs::read_to_string(dir.path().join("concurrent_state.toml.bak"))?;
    assert!(bak_body == *payload_a || bak_body == *payload_b);
    Ok(())
}

#[test]
fn atomic_write_sequential_burst_and_failure_cleanup_leave_zero_tmp_files() -> TestResult {
    let dir = TempDir::new()?;

    // 1. Burst of rapid overwrites leaves exact final bytes, accurate .bak, and 0 .tmp files.
    let target = dir.path().join("burst.toml");
    for i in 0..40u32 {
        let body = format!("version = {i}\n");
        atomic_write_with_retry(&target, body.as_bytes())?;
    }
    assert_eq!(fs::read_to_string(&target)?, "version = 39\n");
    assert_eq!(
        fs::read_to_string(dir.path().join("burst.toml.bak"))?,
        "version = 38\n"
    );
    assert_eq!(count_tmp_files(dir.path())?, 0);

    // 2. Writing onto an existing directory target must return Err AND clean up its .tmp sibling.
    let dir_target = dir.path().join("occupied_dir");
    fs::create_dir_all(&dir_target)?;
    assert!(atomic_write_with_retry(&dir_target, b"should_fail").is_err());
    assert_eq!(
        count_tmp_files(dir.path())?,
        0,
        "failed atomic_write_with_retry must clean up its .tmp file"
    );

    // 3. Target path with no filename must fail cleanly with InvalidInput.
    let no_name = PathBuf::from("");
    assert!(matches!(
        atomic_write_with_retry(&no_name, b"x"),
        Err(WhixpiError::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn turkish_unicode_paths_and_full_app_config_roundtrip_integrity() -> TestResult {
    let root = TempDir::new()?;
    let turkish_root = root
        .path()
        .join("Orçun Çalışma Klasörü — ŞİĞÜÖÇ")
        .join("Uygulama Verisi");
    let paths = temp_app_paths(&turkish_root);

    let cfg = AppConfig {
        config_version: 1,
        ui_language: UiLanguage::Tr,
        ui_theme: UiTheme::Light,
        default_mode: ContentMode::Film,
        default_model: None,
        default_formats: vec![
            OutputFormat::DmmPackage,
            OutputFormat::SentenceSrt,
            OutputFormat::WordSrt,
            OutputFormat::AssKaraoke,
            OutputFormat::Markdown,
            OutputFormat::Docx,
        ],
        output_dir_override: Some(r"E:\Videolar\Özel Çıktılar\Şubat 2026".to_string()),
        models_dir: Some(r"E:\Modeller\Türkçe Büyük V3".to_string()),
        log_level: LogLevel::Verbose,
        history_mode: HistoryMode::LocalRecent20,
        check_updates_on_start: false,
        enable_diarization: true,
        glossary: vec![
            GlossaryEntry {
                wrong: "klod".to_string(),
                correct: "Claude".to_string(),
                case_sensitive: false,
                whole_word: true,
            },
            GlossaryEntry {
                wrong: "şifreleme".to_string(),
                correct: "ŞİFRELEME".to_string(),
                case_sensitive: true,
                whole_word: false,
            },
        ],
        hf_endpoint_override: Some("https://huggingface.co".to_string()),
    };

    save_app_config(&paths, &cfg)?;
    let reloaded = load_app_config(&paths)?;
    assert_eq!(reloaded, cfg);

    let sec = SecurityConfig {
        mcp_enabled: true,
        mcp_allow_config_glossary: true,
        allowed_roots: vec![turkish_root.to_string_lossy().into_owned()],
        ..SecurityConfig::default()
    };
    save_security_config_human_only(&paths, &sec)?;
    let reloaded_sec = load_security_config(&paths)?;
    assert_eq!(reloaded_sec, sec);

    // Verify human-only warning header and strict separation between config.toml and security.toml.
    let raw_sec = fs::read_to_string(paths.config_dir.join("security.toml"))?;
    assert!(raw_sec.contains("HUMAN-ONLY"));
    let raw_app = fs::read_to_string(paths.config_dir.join("config.toml"))?;
    assert!(!raw_app.contains("mcp_enabled"));
    assert!(!raw_app.contains("allowed_roots"));
    assert_eq!(count_tmp_files(&paths.config_dir)?, 0);
    Ok(())
}

#[test]
fn corrupt_and_truncated_config_toml_fail_cleanly_while_missing_uses_safe_defaults() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());

    // Missing config.toml -> safe defaults (zero background network).
    let def = load_app_config(&paths)?;
    assert!(!def.check_updates_on_start);
    assert_eq!(def.ui_language, UiLanguage::Tr);
    assert_eq!(def.log_level, LogLevel::Normal);

    fs::create_dir_all(&paths.config_dir)?;
    let cfg_path = paths.config_dir.join("config.toml");

    for bad in [
        "ui_language = \"klingon\"\n",
        "default_mode = 42\n",
        "[[glossary]\nwrong = \"a\"",
        "config_version = \"one\"\n",
    ] {
        fs::write(&cfg_path, bad.as_bytes())?;
        assert!(
            matches!(load_app_config(&paths), Err(WhixpiError::Config(_))),
            "expected Config error for malformed config.toml: {bad}"
        );
    }
    Ok(())
}

#[test]
fn check_free_disk_space_walks_turkish_nonexistent_ancestors_and_rejects_overflow() -> TestResult {
    let dir = TempDir::new()?;
    let deep_turkish = dir
        .path()
        .join("Henüz Yok")
        .join("Şehir İçi")
        .join("Çıktılar");
    assert!(!deep_turkish.exists());

    let avail = check_free_disk_space(&deep_turkish, 1024)?;
    assert!(avail >= 1024);

    assert!(matches!(
        check_free_disk_space(&deep_turkish, u64::MAX),
        Err(WhixpiError::InsufficientDiskSpace { .. })
    ));
    Ok(())
}

#[test]
fn bug_repro_unknown_fields_in_security_toml_must_fail_closed() -> TestResult {
    let dir = TempDir::new()?;
    let paths = temp_app_paths(dir.path());
    fs::create_dir_all(&paths.config_dir)?;
    let sec_path = paths.config_dir.join("security.toml");

    // Typo `mcp_alow_read = false` + injected `evil_bypass = true` must be rejected fail-closed!
    fs::write(
        &sec_path,
        concat!(
            "security_version = 1\n",
            "mcp_enabled = true\n",
            "mcp_alow_read = false\n",
            "evil_bypass = true\n"
        ),
    )?;

    let res = load_security_config(&paths);
    assert!(
        matches!(res, Err(WhixpiError::Config(_))),
        "unknown fields in security.toml must be rejected fail-closed, got: {res:?}"
    );
    Ok(())
}

#[test]
fn atomic_write_concurrent_multi_writers_leave_valid_file_and_zero_tmp_files() -> TestResult {
    let dir = TempDir::new()?;
    let target = dir.path().join("contended.toml");
    atomic_write_with_retry(&target, b"tid = 0\nseq = 0\n")?;

    let mut handles = Vec::new();
    for tid in 0..6usize {
        let p = target.clone();
        handles.push(thread::spawn(move || -> whixpi_core::Result<()> {
            for seq in 0..30usize {
                let body = format!("tid = {tid}\nseq = {seq}\n");
                atomic_write_with_retry(&p, body.as_bytes())?;
            }
            Ok(())
        }));
    }

    for h in handles {
        let res = h.join().map_err(|_| "writer thread panicked")?;
        res?;
    }

    assert_eq!(
        count_tmp_files(dir.path())?,
        0,
        "leftover .tmp files after multi-writer burst"
    );
    let final_raw = fs::read_to_string(&target)?;
    let lines: Vec<&str> = final_raw.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "corrupted final file after concurrent writes: {final_raw:?}"
    );
    assert!(lines[0].starts_with("tid = "));
    assert!(lines[1].starts_with("seq = "));
    Ok(())
}
