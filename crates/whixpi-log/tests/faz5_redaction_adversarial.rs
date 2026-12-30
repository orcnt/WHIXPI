//! Faz 5 adversarial log redaction, UTF-8 boundary, and rolling-writer security tests for `whixpi-log`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;
use tracing_subscriber::fmt::MakeWriter;
use whixpi_core::LogLevel;
use whixpi_log::{
    MAX_LOG_FILE_BYTES, MAX_LOG_FILES, MAX_LOG_LINE_CHARS, SanitizingRollingWriter,
    build_diagnostic_bundle, init_logging, purge_all_logs, sanitize_line,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const WRITER_PENDING_LIMIT_BYTES: usize = 64 * 1024;

fn read_all_logs(dir: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut out = String::new();
    if !dir.exists() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("log"))
        {
            out.push_str(&fs::read_to_string(path)?);
            out.push('\n');
        }
    }
    Ok(out)
}

#[test]
fn redacts_quoted_multiline_and_mixed_secrets_cleanly() {
    let payload = concat!(
        "line1 auth=Bearer \"QuotedBearerSecret_01\"\r\n",
        "line2 auth=bearer 'SingleQuotedBearer_02'\n",
        "line3 hf=hf_AdversarialToken998877 sk=sk-live-AbCdEf0123456789\r",
        "line4 gh=ghp_GitHubPersonal987654321 pat=github_pat_11XYZ_secret\n",
        "line5 password=\"P@ss w0rd!\" api_key='Key_Secret_42' access_token=at_Plain99\n",
        "line6 proxy=https://orcun_admin:TopSecretPass99@proxy.internal.local:8443/v1"
    );

    let out = sanitize_line(payload);
    assert!(!out.contains('\r'), "CR survived sanitization: {out}");
    assert!(!out.contains('\n'), "LF survived sanitization: {out}");
    for secret in [
        "QuotedBearerSecret_01",
        "SingleQuotedBearer_02",
        "hf_AdversarialToken998877",
        "sk-live-AbCdEf0123456789",
        "ghp_GitHubPersonal987654321",
        "github_pat_11XYZ_secret",
        "P@ss w0rd!",
        "Key_Secret_42",
        "at_Plain99",
        "orcun_admin",
        "TopSecretPass99",
    ] {
        assert!(!out.contains(secret), "secret `{secret}` leaked in: {out}");
    }
    assert!(out.contains("[REDACTED_SECRET]"));
    assert!(out.contains("https://[REDACTED_SECRET]@proxy.internal.local:8443/v1"));
}

#[test]
fn redacts_orcun_ascii_and_turkish_user_paths_in_all_syntaxes() {
    let cases = [
        (
            r"open C:\Users\Orcun\Desktop\gizli.mp4 failed",
            &["Orcun", "Desktop", "gizli.mp4"][..],
            "ext=.mp4,non_ascii=false",
        ),
        (
            r#"open "C:\Users\Orcun\Desktop\gizli.mp4" failed"#,
            &["Orcun", "Desktop", "gizli.mp4"][..],
            "ext=.mp4,non_ascii=false",
        ),
        (
            r"open C:\Users\Orçun\Belgeler\şifre.txt denied",
            &["Orçun", "Belgeler", "şifre.txt"][..],
            "ext=.txt,non_ascii=true",
        ),
        (
            r#"open "C:\Users\Orçun\Belgeler\şifre.txt" denied"#,
            &["Orçun", "Belgeler", "şifre.txt"][..],
            "ext=.txt,non_ascii=true",
        ),
        (
            r"open 'C:\Users\Orçun\Belgeler\şifre.txt' denied",
            &["Orçun", "Belgeler", "şifre.txt"][..],
            "ext=.txt,non_ascii=true",
        ),
        (
            r"open \\?\C:\Users\Orçun\Belgeler\şifre.txt failed",
            &["Orçun", "Belgeler", "şifre.txt"][..],
            "ext=.txt,non_ascii=true",
        ),
        (
            "open C:/Users/Orçun/Belgeler/şifre.txt failed",
            &["Orçun", "Belgeler", "şifre.txt"][..],
            "ext=.txt,non_ascii=true",
        ),
    ];

    for (raw, forbidden, expected_token) in cases {
        let out = sanitize_line(raw);
        for needle in forbidden {
            assert!(
                !out.contains(needle),
                "leaked `{needle}` in `{out}` (input: {raw})"
            );
        }
        assert!(out.contains("<USER>"), "missing <USER> in `{out}`");
        assert!(
            out.contains(expected_token),
            "missing `{expected_token}` in `{out}`"
        );
    }
}

#[test]
fn redacts_json_serialized_paths_and_standard_prefixed_tokens() {
    let json_line = concat!(
        r#"{"event":"transcribe_err","#,
        r#""input":"C:\\Users\\Orcun\\Desktop\\gizli.mp4","#,
        r#""notes":"C:\\Users\\Orçun\\Belgeler\\şifre.txt","#,
        r#""auth":"Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig99","#,
        r#""hf":"hf_JsonModelToken4455","#,
        r#""openai":"sk-proj-JsonOpenAiSecret88","#,
        r#""github":"ghp_JsonGitHubSecret77","#,
        r#""aiza_kv":"api_key=AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe"}"#
    );

    let out = sanitize_line(json_line);
    for forbidden in [
        "Orcun",
        "Orçun",
        "Desktop",
        "Belgeler",
        "gizli.mp4",
        "şifre.txt",
        "eyJhbGciOiJIUzI1NiJ9",
        "sig99",
        "hf_JsonModelToken4455",
        "sk-proj-JsonOpenAiSecret88",
        "ghp_JsonGitHubSecret77",
        "AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe",
    ] {
        assert!(
            !out.contains(forbidden),
            "leaked `{forbidden}` in JSON log: {out}"
        );
    }
    assert!(out.contains("[REDACTED_SECRET]"));
    assert!(out.contains("ext=.mp4"));
    assert!(out.contains("ext=.txt,non_ascii=true"));
}

#[test]
fn truncates_multibyte_turkish_and_emoji_lines_at_exact_char_cap_without_panic() {
    for ch in ['ş', 'ğ', 'İ', 'ç', 'ö', 'ü', '₺', '🔥', '🎯'] {
        // Exact limit: must NOT truncate.
        let exact: String = std::iter::repeat_n(ch, MAX_LOG_LINE_CHARS).collect();
        let out_exact = sanitize_line(&exact);
        assert_eq!(out_exact.chars().count(), MAX_LOG_LINE_CHARS);
        assert!(!out_exact.ends_with("…[TRUNCATED]"));

        // One char past limit: must truncate cleanly on UTF-8 boundary.
        let over: String = std::iter::repeat_n(ch, MAX_LOG_LINE_CHARS + 1).collect();
        let out_over = sanitize_line(&over);
        assert_eq!(out_over.chars().count(), MAX_LOG_LINE_CHARS);
        assert!(out_over.ends_with("…[TRUNCATED]"));
        assert!(!out_over.contains('\u{FFFD}'));
    }

    // Mixed ASCII + Turkish + 4-byte emoji straddling 1024-char truncation boundary.
    let mixed = format!("{}şğİ🔥{}", "a".repeat(1010), "ğİ🔥".repeat(200));
    let out_mixed = sanitize_line(&mixed);
    assert!(out_mixed.chars().count() <= MAX_LOG_LINE_CHARS);
    assert!(out_mixed.ends_with("…[TRUNCATED]"));
    assert!(!out_mixed.contains('\u{FFFD}'));
}

#[test]
fn writer_64k_boundary_splits_turkish_chars_without_utf8_panic_or_corruption() -> TestResult {
    // Test every 2-byte Turkish character straddling byte 65_536 (1 byte before, 1 byte after).
    // Omit trailing `\n` in the write buffer so the 64 KiB PENDING_LINE_LIMIT_BYTES overflow splitter runs.
    for (label, ch) in [("s_cedilla", "ş"), ("g_breve", "ğ"), ("dotted_I", "İ")] {
        let dir = TempDir::new()?;
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        let mut buf = vec![b'x'; WRITER_PENDING_LIMIT_BYTES - 1];
        buf.extend_from_slice(ch.as_bytes());
        buf.extend_from_slice(format!("_tail_{label}").as_bytes());

        writer.write_all(&buf)?;
        writer.flush()?;

        let content = read_all_logs(dir.path())?;
        assert!(
            !content.contains('\u{FFFD}'),
            "U+FFFD found when `{label}` straddled 64 KiB boundary"
        );
        assert!(
            content.contains(&format!("{ch}_tail_{label}")),
            "corrupted tail for `{label}`: {content}"
        );
    }
    Ok(())
}

#[test]
fn writer_64k_boundary_splits_4byte_emoji_at_every_possible_offset_and_chunked() -> TestResult {
    let emoji = "🔥"; // 4 UTF-8 bytes: [0xF0, 0x9F, 0x94, 0xA5]
    assert_eq!(emoji.len(), 4);

    // Offsets 65_533, 65_534, 65_535, 65_536 cover 3+1, 2+2, 1+3, and 0+4 splits across 64 KiB.
    // Omit `\n` from the > 64 KiB prefix so the 64 KiB overflow path cuts before the emoji, then flush tail.
    for lead_offset in [
        WRITER_PENDING_LIMIT_BYTES - 3,
        WRITER_PENDING_LIMIT_BYTES - 2,
        WRITER_PENDING_LIMIT_BYTES - 1,
        WRITER_PENDING_LIMIT_BYTES,
    ] {
        let dir = TempDir::new()?;
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        let mut buf = vec![b'z'; lead_offset];
        buf.extend_from_slice(emoji.as_bytes());
        buf.extend_from_slice("_ok_İğş".as_bytes());

        // Split the write call itself right inside the 4-byte emoji across two `write_all` calls.
        let split_mid = lead_offset + 2;
        writer.write_all(&buf[..split_mid])?;
        writer.write_all(&buf[split_mid..])?;
        writer.flush()?;

        let content = read_all_logs(dir.path())?;
        assert!(
            !content.contains('\u{FFFD}'),
            "4-byte emoji split into U+FFFD at offset {lead_offset}"
        );
        assert!(
            content.contains("🔥_ok_İğş"),
            "missing intact emoji tail at offset {lead_offset}: {content}"
        );
    }
    Ok(())
}

#[test]
fn log_level_off_writes_zero_bytes_and_never_creates_log_files() -> TestResult {
    let root = TempDir::new()?;
    let missing_logs_dir = root.path().join("off_mode_logs");
    assert!(!missing_logs_dir.exists());

    init_logging(&missing_logs_dir, LogLevel::Off)?;
    tracing::error!("sensitive C:\\Users\\Orçun\\Belgeler\\şifre.txt hf_ShouldNeverWrite");
    tracing::warn!("warning token=sk-ShouldNeverWrite");
    tracing::info!("info event");

    assert!(
        !missing_logs_dir.exists(),
        "LogLevel::Off must not even create the logs directory"
    );

    // Even when an existing directory is passed, zero files and zero bytes must be created.
    let existing_logs_dir = root.path().join("existing_off_logs");
    fs::create_dir_all(&existing_logs_dir)?;
    init_logging(&existing_logs_dir, LogLevel::Off)?;
    tracing::error!("another error under LogLevel::Off");

    let count = fs::read_dir(&existing_logs_dir)?.count();
    assert_eq!(
        count, 0,
        "LogLevel::Off must write zero files/bytes to disk"
    );
    Ok(())
}

#[test]
fn writer_handles_invalid_and_readonly_targets_safely_without_panic() -> TestResult {
    let root = TempDir::new()?;

    // Case 1: logs_dir path collides with an existing regular file.
    let file_as_dir = root.path().join("not_a_directory");
    fs::write(&file_as_dir, b"blocking-file")?;
    assert!(
        SanitizingRollingWriter::new(file_as_dir).is_err(),
        "writer init must fail cleanly when logs_dir is a file"
    );

    // Case 2: active log file `whixpi-0.log` becomes read-only after writer acquires slot 0.
    let ro_dir = root.path().join("readonly_logs");
    let mut ro_writer = SanitizingRollingWriter::new(ro_dir.clone())?;
    ro_writer.write_all(b"seed=ok\n")?;
    ro_writer.flush()?;

    let slot0 = ro_dir.join("whixpi-0.log");
    let orig_perms = fs::metadata(&slot0)?.permissions();
    let mut ro_perms = orig_perms.clone();
    ro_perms.set_readonly(true);
    fs::set_permissions(&slot0, ro_perms)?;

    let write_res = ro_writer.write_all(b"attempt hf_ReadOnlySecret\n");
    assert!(
        write_res.is_err(),
        "writing to a read-only active log slot must return Err cleanly without panic"
    );

    // Restore original permissions so TempDir cleans up smoothly on Windows, and verify recovery.
    fs::set_permissions(&slot0, orig_perms)?;
    ro_writer.write_all(b"recovered=ok hf_RecoveredSecret\n")?;
    ro_writer.flush()?;
    let recovered = fs::read_to_string(&slot0)?;
    assert!(recovered.contains("recovered=ok"));
    assert!(!recovered.contains("RecoveredSecret"));

    // Case 3: active slot file path is replaced with a directory named `whixpi-0.log`.
    let dir_slot_root = root.path().join("dir_slot_logs");
    let mut obstructed_writer = SanitizingRollingWriter::new(dir_slot_root.clone())?;
    fs::create_dir_all(dir_slot_root.join("whixpi-0.log"))?;
    let obstructed_res = obstructed_writer.write_all(b"blocked\n");
    assert!(
        obstructed_res.is_err(),
        "obstructed slot directory must return Err cleanly without panic"
    );
    Ok(())
}

#[test]
fn writer_concurrent_multithreaded_writes_preserve_integrity_and_redact_all() -> TestResult {
    let dir = TempDir::new()?;
    let root_writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;

    let threads = 12usize;
    let per_thread = 40usize;
    let mut handles = Vec::with_capacity(threads);
    for tid in 0..threads {
        let mut w = root_writer.make_writer();
        handles.push(thread::spawn(move || -> std::io::Result<()> {
            for seq in 0..per_thread {
                w.write_all(format!("t={tid} s={seq} ").as_bytes())?;
                w.write_all(r"f=C:\Users\Orçun\Belgeler\şifre.txt ".as_bytes())?;
                w.write_all(
                    format!("hf_Thr{tid}_{seq} sk-Key{tid}_{seq} ghp_Gh{tid}_{seq} ").as_bytes(),
                )?;
                w.write_all(format!("Bearer Tok{tid}_{seq} end_t={tid} end_s={seq}\n").as_bytes())?;
            }
            w.flush()
        }));
    }

    for h in handles {
        let res = h.join().map_err(|_| "concurrent writer thread panicked")?;
        res?;
    }

    let text = read_all_logs(dir.path())?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), threads * per_thread);

    for line in &lines {
        for forbidden in [
            "Orçun",
            "Belgeler",
            "şifre.txt",
            "hf_Thr",
            "sk-Key",
            "ghp_Gh",
            "Tok",
        ] {
            assert!(!line.contains(forbidden), "leaked `{forbidden}` in: {line}");
        }
        assert!(line.contains(r"<USER>\<PATH:ext=.txt,non_ascii=true>"));
        let t = line
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("t="))
            .ok_or("missing t=")?;
        let end_t = line
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix("end_t="))
            .ok_or("missing end_t=")?;
        assert_eq!(t, end_t, "cross-thread line interleaving: {line}");
    }
    Ok(())
}

#[test]
fn writer_rotation_enforces_five_slot_cap_and_wraps_multiple_cycles() -> TestResult {
    let dir = TempDir::new()?;
    // Pre-seed slots 0..4 near the 5 MiB limit so we can deterministically exercise full
    // wrap-around across all 5 slots in milliseconds.
    let base_time = SystemTime::now() - Duration::from_secs(3600);
    for slot in 0..MAX_LOG_FILES {
        let p = dir.path().join(format!("whixpi-{slot}.log"));
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&p)?;
        f.set_len(MAX_LOG_FILE_BYTES - 128)?;
        f.set_modified(base_time + Duration::from_secs((slot as u64) * 60))?;
    }

    let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
    // Write 12 lines of 200 bytes each; each forces rotation into the next slot and wraps around 5 slots.
    for i in 0..12usize {
        let line = format!(
            "cycle={i} path=C:\\Users\\Orçun\\Belgeler\\şifre.txt hf_CycleSecret{i} {}\n",
            "k".repeat(120)
        );
        writer.write_all(line.as_bytes())?;
    }
    writer.flush()?;

    let mut log_count = 0usize;
    let mut total_bytes = 0_u64;
    for entry in fs::read_dir(dir.path())? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("log") {
            log_count += 1;
            let len = entry.metadata()?.len();
            assert!(len <= MAX_LOG_FILE_BYTES, "slot exceeded 5 MiB: {len}");
            total_bytes += len;
        }
    }
    assert_eq!(log_count, MAX_LOG_FILES);
    assert!(total_bytes <= MAX_LOG_FILE_BYTES * (MAX_LOG_FILES as u64));

    // Verify none of the wrapped slots leaked secrets or Turkish PII.
    let combined = read_all_logs(dir.path())?;
    assert!(!combined.contains("CycleSecret"));
    assert!(!combined.contains("şifre.txt"));
    assert!(!combined.contains("Orçun"));
    assert!(combined.contains("cycle=11"));
    Ok(())
}

#[test]
fn writer_recovers_after_dir_deletion_and_purge_preserves_non_log_files() -> TestResult {
    let dir = TempDir::new()?;
    let logs_dir = dir.path().join("logs_sub");
    let mut writer = SanitizingRollingWriter::new(logs_dir.clone())?;
    writer.write_all(b"first=1 password=FirstPw\n")?;
    writer.flush()?;

    let marker = logs_dir.join("README.md");
    fs::write(&marker, b"keep")?;

    let purged = purge_all_logs(&logs_dir)?;
    assert_eq!(purged, 1);
    assert!(
        marker.is_file(),
        "purge_all_logs must not delete non-.log files"
    );

    // Simulate external deletion of the entire logs directory while writer is still alive.
    fs::remove_dir_all(&logs_dir)?;
    writer.write_all(b"recreated=1 hf_RecreatedSecret99\n")?;
    writer.flush()?;

    let text = read_all_logs(&logs_dir)?;
    assert!(text.contains("recreated=1"));
    assert!(!text.contains("RecreatedSecret99"));
    assert!(text.contains("[REDACTED_SECRET]"));
    Ok(())
}

#[test]
fn diagnostic_bundle_handles_missing_dir_and_double_sanitizes_turkish_pii() -> TestResult {
    let root = TempDir::new()?;
    let missing_dir = root.path().join("no_logs_yet");

    let empty_bundle = build_diagnostic_bundle(
        &missing_dir,
        "1.0.0 hf_VersionLeak99",
        r"GPU: RTX 4060 Ti path=C:\Users\Orcun\Desktop\gizli.mp4",
        r"model: bitig notes=C:\Users\Orçun\Belgeler\şifre.txt Bearer SecretModelJwt",
    )?;
    assert!(empty_bundle.contains("(no log lines available)"));
    for forbidden in [
        "hf_VersionLeak99",
        "Orcun",
        "Orçun",
        "gizli.mp4",
        "şifre.txt",
        "SecretModelJwt",
    ] {
        assert!(
            !empty_bundle.contains(forbidden),
            "leaked `{forbidden}` in diagnostic bundle:\n{empty_bundle}"
        );
    }
    assert!(empty_bundle.contains("<USER>"));
    assert!(empty_bundle.contains("[REDACTED_SECRET]"));
    Ok(())
}

#[test]
fn sanitize_line_is_idempotent_across_mixed_secrets_and_turkish_paths() {
    let inputs = [
        r#"err path="C:\Users\Orçun\Belgeler\şifre.txt" Bearer "tok_123" hf_abc12345"#,
        r"err path=C:\Users\Orcun\Desktop\gizli.mp4 sk-proj-99999 ghp_abcdef12345",
        r"net https://user_tr:pass_tr@host.local/file?access_token=abc&ok=1",
        "multi\r\nline\ninjection password='my secret' token=\"tok val\"",
    ];

    for raw in inputs {
        let pass1 = sanitize_line(raw);
        let pass2 = sanitize_line(&pass1);
        let pass3 = sanitize_line(&pass2);
        assert_eq!(pass1, pass2, "2nd pass mutated output for: {raw}");
        assert_eq!(pass2, pass3, "3rd pass mutated output for: {raw}");
        assert!(!pass1.contains('\r') && !pass1.contains('\n'));
    }
}

#[test]
fn writer_drop_flushes_unterminated_secret_line_sanitized() -> TestResult {
    let dir = TempDir::new()?;
    {
        let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
        writer.write_all(
            r"unterminated C:\Users\Orçun\Belgeler\şifre.txt Bearer DropJwt9988 hf_DropHf7766"
                .as_bytes(),
        )?;
        // Intentionally drop without newline or flush().
    }

    let text = read_all_logs(dir.path())?;
    assert!(text.contains("unterminated"));
    for forbidden in [
        "Orçun",
        "Belgeler",
        "şifre.txt",
        "DropJwt9988",
        "DropHf7766",
    ] {
        assert!(
            !text.contains(forbidden),
            "leaked `{forbidden}` on drop flush: {text}"
        );
    }
    assert!(text.contains("<USER>"));
    assert!(text.contains("[REDACTED_SECRET]"));
    Ok(())
}

#[test]
fn bug_repro_aiza_google_api_key_must_be_redacted() {
    let inputs = [
        "key=AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe",
        "url=https://generativelanguage.googleapis.com/v1/models?key=AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe",
        r#"{"gemini_key":"AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe"}"#,
    ];
    for input in inputs {
        let out = sanitize_line(input);
        assert!(
            !out.contains("AIzaSyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe"),
            "Google AIza API key leaked in: {out}"
        );
        assert!(
            out.contains("[REDACTED_SECRET]"),
            "missing redaction marker in: {out}"
        );
    }
}

#[test]
fn bug_repro_json_escaped_bearer_and_colon_kv_secrets_must_be_redacted() {
    let input = concat!(
        r#"{"header":"Bearer \"EscapedBearerTok99\"","#,
        r#""api_key":"JsonColonApiSecret42","#,
        r#""password":"JsonColonPassword77","#,
        r#""escaped_kv":"password=\"EscapedKvSecret88\""}"#
    );
    let out = sanitize_line(input);
    for secret in [
        "EscapedBearerTok99",
        "JsonColonApiSecret42",
        "JsonColonPassword77",
        "EscapedKvSecret88",
    ] {
        assert!(
            !out.contains(secret),
            "JSON-escaped or colon-separated secret `{secret}` leaked in: {out}"
        );
    }
}
