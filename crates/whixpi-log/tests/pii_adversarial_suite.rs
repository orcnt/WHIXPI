use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;
use tracing_subscriber::fmt::MakeWriter;
use whixpi_log::{
    MAX_LOG_FILE_BYTES, MAX_LOG_FILES, MAX_LOG_LINE_CHARS, SanitizingRollingWriter,
    build_diagnostic_bundle, purge_all_logs, sanitize_line,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn read_all_log_text(dir: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut combined = String::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("log"))
        {
            combined.push_str(&fs::read_to_string(path)?);
            combined.push('\n');
        }
    }
    Ok(combined)
}

fn collect_log_files(dir: &Path) -> Result<Vec<(String, u64)>, Box<dyn std::error::Error>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("log"))
        {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let len = entry.metadata()?.len();
            files.push((name, len));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

#[test]
fn redacts_turkish_spaced_windows_user_path_quoted_and_unquoted() {
    let unquoted = r"event=OPEN path=C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 code=3";
    let out_unquoted = sanitize_line(unquoted);
    assert!(
        !out_unquoted.contains("Alparslan"),
        "leaked in: {out_unquoted}"
    );
    assert!(!out_unquoted.contains("Orçun"), "leaked in: {out_unquoted}");
    assert!(
        !out_unquoted.contains("Masaüstü"),
        "leaked in: {out_unquoted}"
    );
    assert!(!out_unquoted.contains("Gizli"), "leaked in: {out_unquoted}");
    assert!(
        !out_unquoted.contains("Video.mp4"),
        "leaked in: {out_unquoted}"
    );
    assert!(out_unquoted.contains(r"<USER>\<PATH:ext=.mp4,non_ascii=true>"));
    assert!(out_unquoted.contains("code=3"));

    let double_quoted = r#"open "C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4" failed"#;
    let out_dq = sanitize_line(double_quoted);
    assert!(!out_dq.contains("Alparslan"), "leaked in: {out_dq}");
    assert!(!out_dq.contains("Masaüstü"), "leaked in: {out_dq}");
    assert!(!out_dq.contains("Gizli Video"), "leaked in: {out_dq}");
    assert!(out_dq.contains(r#""<USER>\<PATH:ext=.mp4,non_ascii=true>""#));
    assert!(out_dq.contains("failed"));

    let single_quoted = r"open 'C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4' failed";
    let out_sq = sanitize_line(single_quoted);
    assert!(!out_sq.contains("Orçun"), "leaked in: {out_sq}");
    assert!(!out_sq.contains("Gizli"), "leaked in: {out_sq}");
    assert!(out_sq.contains(r"'<USER>\<PATH:ext=.mp4,non_ascii=true>'"));
}

#[test]
fn redacts_extended_prefix_and_forward_slash_windows_paths() {
    let cases = [
        r#"stat "\\?\C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4" denied"#,
        r"stat \\?\C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 failed",
        r"stat c:/Users/Alparslan Orçun/Masaüstü/Gizli Video.mp4 failed",
    ];
    for input in cases {
        let out = sanitize_line(input);
        assert!(
            !out.contains("Alparslan"),
            "leaked in: {out} (from {input})"
        );
        assert!(!out.contains("Orçun"), "leaked in: {out} (from {input})");
        assert!(!out.contains("Masaüstü"), "leaked in: {out} (from {input})");
        assert!(!out.contains("Gizli"), "leaked in: {out} (from {input})");
        assert!(out.contains("<USER>"), "missing <USER> in: {out}");
        assert!(
            out.contains("ext=.mp4,non_ascii=true"),
            "bad token in: {out}"
        );
    }
}

#[test]
fn redacts_unc_paths_with_ip_turkish_shares_and_spaces() {
    let inputs = [
        r"read \\192.168.1.5\Gizli Paylaşım\kayit.wav done",
        r#"read "\\192.168.1.5\Gizli Paylaşım\ozel kayit.wav" done"#,
        r"read '\\192.168.1.5\Gizli Paylaşım\kayit.wav' done",
        r"read \\?\UNC\192.168.1.5\Gizli Paylaşım\kayit.wav done",
    ];
    for input in inputs {
        let out = sanitize_line(input);
        assert!(!out.contains("192.168.1.5"), "leaked IP in: {out}");
        assert!(!out.contains("Gizli"), "leaked share in: {out}");
        assert!(!out.contains("Paylaşım"), "leaked share in: {out}");
        assert!(!out.contains("kayit.wav"), "leaked file in: {out}");
        assert!(
            out.contains("<PATH:ext=.wav,non_ascii=true>"),
            "bad token: {out}"
        );
        assert!(out.contains("done"), "lost trailing status: {out}");
    }
}

#[test]
fn redacts_macos_and_linux_home_paths_quoted_and_unquoted() {
    let inputs = [
        (
            "open /Users/orcun/Secret Folder/a.mkv failed",
            "<USER>/<PATH:ext=.mkv,non_ascii=false>",
            &["orcun", "Secret", "Folder", "a.mkv"][..],
        ),
        (
            r#"open "/Users/orcun/Secret Folder/a.mkv" failed"#,
            r#""<USER>/<PATH:ext=.mkv,non_ascii=false>""#,
            &["orcun", "Secret", "Folder", "a.mkv"][..],
        ),
        (
            "open '/Users/orcun/Secret Folder/özel klip.mkv' failed",
            "'<USER>/<PATH:ext=.mkv,non_ascii=true>'",
            &["orcun", "Secret", "özel", "klip.mkv"][..],
        ),
        (
            "open /home/ali/a.mp4 failed",
            "<USER>/<PATH:ext=.mp4,non_ascii=false>",
            &["/home/", "a.mp4"][..],
        ),
        (
            r#"open "/home/ali/My Clips/kayit.mp4" failed"#,
            r#""<USER>/<PATH:ext=.mp4,non_ascii=false>""#,
            &["/home/", "My Clips", "kayit.mp4"][..],
        ),
        (
            "stat /var/log/private dir/ses.wav code=1",
            "<PATH:ext=.wav,non_ascii=false>",
            &["/var/", "private", "ses.wav"][..],
        ),
    ];

    for (input, expected_tok, forbidden) in inputs {
        let out = sanitize_line(input);
        for needle in forbidden {
            assert!(!out.contains(needle), "leaked `{needle}` in `{out}`");
        }
        assert!(
            out.contains(expected_tok),
            "expected `{expected_tok}` in `{out}`"
        );
    }
}

#[test]
fn redacts_bearer_jwt_hf_ghp_sk_password_and_url_credentials() {
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    let line = format!(
        concat!(
            "auth=Bearer {jwt} ",
            "hf=hf_TopSecretToken998877 ",
            "gh=ghp_1234567890abcdefGH ",
            "pat=github_pat_11AAABBBCCC_xyz ",
            "ghs=ghs_serverTok42 ",
            "sk=sk-proj-AbCdEf1234567890 ",
            "password=S3cr3t!P@ssword api_key=myApiKey123 ",
            "api-key=dashKey456 client_secret=cs_999 access_token=at_888 token=tk_777 ",
            "url=https://alice:hunter2@mirror.example.org/model.onnx"
        ),
        jwt = jwt
    );
    let out = sanitize_line(&line);

    for secret in [
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
        "dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        "hf_TopSecretToken998877",
        "ghp_1234567890abcdefGH",
        "github_pat_11AAABBBCCC_xyz",
        "ghs_serverTok42",
        "sk-proj-AbCdEf1234567890",
        "S3cr3t!P@ssword",
        "myApiKey123",
        "dashKey456",
        "cs_999",
        "at_888",
        "tk_777",
        "alice:hunter2",
    ] {
        assert!(!out.contains(secret), "leaked secret `{secret}` in: {out}");
    }
    assert!(out.contains("[REDACTED_SECRET]"));
    assert!(out.contains("https://[REDACTED_SECRET]@mirror.example.org/model.onnx"));
    assert!(out.contains("password=[REDACTED_SECRET]"));
    assert!(out.contains("api_key=[REDACTED_SECRET]"));
    assert!(out.contains("api-key=[REDACTED_SECRET]"));
    assert!(out.contains("client_secret=[REDACTED_SECRET]"));
    assert!(out.contains("access_token=[REDACTED_SECRET]"));
    assert!(out.contains("token=[REDACTED_SECRET]"));
}

#[test]
fn preserves_allowlisted_hf_identifiers_while_redacting_similar_tokens() {
    let input = "hf_endpoint=https://example.org hf_endpoint_override=none hf_cache_dir=ok hf_mirror=on hf_endpoint_REALSECRET99 hf_realToken";
    let out = sanitize_line(input);
    assert!(out.contains("hf_endpoint="));
    assert!(out.contains("hf_endpoint_override=none"));
    assert!(out.contains("hf_cache_dir=ok"));
    assert!(out.contains("hf_mirror=on"));
    assert!(!out.contains("hf_endpoint_REALSECRET99"));
    assert!(!out.contains("hf_realToken"));
}

#[test]
fn handles_case_insensitive_bearer_and_kv_secrets_with_delimiters() {
    let inputs = [
        (
            "Authorization: bearer MyTok_123; next=ok",
            "MyTok_123",
            "next=ok",
        ),
        ("BODY={\"PASSWORD=SuperDuper!\"}", "SuperDuper!", "BODY="),
        (
            "query=https://h.co/?hf_token=hf_abc123&safe=1",
            "hf_abc123",
            "&safe=1",
        ),
        (
            "list=[token=listSecret99,done=true]",
            "listSecret99",
            "done=true",
        ),
    ];
    for (raw, secret, keep) in inputs {
        let out = sanitize_line(raw);
        assert!(!out.contains(secret), "leaked `{secret}` in `{out}`");
        assert!(
            out.contains("[REDACTED_SECRET]"),
            "missing marker in `{out}`"
        );
        assert!(out.contains(keep), "lost `{keep}` in `{out}`");
    }
}

#[test]
fn redacts_active_os_user_profile_if_present_without_corrupting_markers() {
    let raw_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_default();
    let trimmed = raw_user.trim();
    if trimmed.chars().count() < 4 {
        return;
    }
    let line = format!(
        r"note user={trimmed} path=C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 secret=sk-test12345"
    );
    let out = sanitize_line(&line);
    assert!(out.contains("<USER>"));
    assert!(out.contains("[REDACTED_SECRET]"));
    assert!(!out.contains("<<USER>>"));
    assert!(!out.contains("Alparslan"));
    assert!(!out.contains("sk-test12345"));
    let lower_trimmed = trimmed.to_lowercase();
    if ![
        "user", "path", "none", "true", "false", "redacted", "secret",
    ]
    .iter()
    .any(|k| k.contains(&lower_trimmed) || lower_trimmed.contains(k))
    {
        assert!(
            !out.to_lowercase().contains(&lower_trimmed),
            "leaked active username in: {out}"
        );
    }
}

#[test]
fn sanitizes_multiple_mixed_paths_and_secrets_in_single_line() {
    let line = concat!(
        r#"src="C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4" "#,
        r"dst=\\192.168.1.5\Gizli Paylaşım\kayit.wav ",
        "unix=/Users/orcun/Secret Folder/a.mkv ",
        "tok=ghp_multiLineSecret1234 ",
        "Bearer eyJ.fake.jwt ",
        "password=pw_multi"
    );
    let out = sanitize_line(line);
    for forbidden in [
        "Alparslan",
        "Orçun",
        "Masaüstü",
        "Gizli",
        "192.168.1.5",
        "Paylaşım",
        "kayit.wav",
        "orcun",
        "Secret Folder",
        "a.mkv",
        "ghp_multiLineSecret1234",
        "eyJ.fake.jwt",
        "pw_multi",
    ] {
        assert!(!out.contains(forbidden), "leaked `{forbidden}` in: {out}");
    }
    assert!(out.contains("ext=.mp4,non_ascii=true"));
    assert!(out.contains("ext=.wav,non_ascii=true"));
    assert!(out.contains("ext=.mkv,non_ascii=false"));
}

#[test]
fn neutralizes_crlf_injection_and_truncates_utf8_safely() {
    let injected = format!("ok\r\nFAKE_LEVEL=ERROR {} ğüşöçıİÖÇŞÜĞ", "é".repeat(1500));
    let out = sanitize_line(&injected);
    assert!(!out.contains('\r'));
    assert!(!out.contains('\n'));
    assert!(out.chars().count() <= MAX_LOG_LINE_CHARS);
    assert!(out.ends_with("…[TRUNCATED]"));
}

#[test]
fn sanitization_is_idempotent_across_adversarial_inputs() {
    let samples = [
        r"open C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 failed",
        r"copy \\192.168.1.5\Gizli Paylaşım\kayit.wav done",
        "stat /Users/orcun/Secret Folder/a.mkv code=7",
        "auth Bearer eyJ.payload.sig hf_Secret12345 ghp_abcdef12345 sk-abcd9999",
    ];
    for s in samples {
        let once = sanitize_line(s);
        let twice = sanitize_line(&once);
        assert_eq!(twice, once, "non-idempotent output for: {s}");
    }

    for kv_input in [
        "auth password=xyz",
        "token=abc api_key=123 api-key=456 client_secret=cs access_token=at hf_token=hf",
        "list=[password=xyz]",
        "auth Bearer foo password=abc",
        r#"password="MySecret123" api_key='gizli_anahtar' Bearer "token123" Bearer 'tok_abc'"#,
        r#"password="[REDACTED_SECRET]" api_key='[REDACTED_SECRET]' token=[REDACTED_SECRET]"#,
    ] {
        let kv_once = sanitize_line(kv_input);
        let kv_twice = sanitize_line(&kv_once);
        let kv_thrice = sanitize_line(&kv_twice);
        assert_eq!(
            kv_twice, kv_once,
            "non-idempotent kv output for: {kv_input}"
        );
        assert_eq!(
            kv_thrice, kv_once,
            "non-idempotent 3rd pass kv output for: {kv_input}"
        );
        assert!(
            !kv_once.contains("[REDACTED_SECRET]]") || kv_input.ends_with(']'),
            "unexpected double bracket in: {kv_once}"
        );
        for secret in ["xyz", "MySecret123", "gizli_anahtar", "token123", "tok_abc"] {
            assert!(!kv_once.contains(secret), "leaked `{secret}` in: {kv_once}");
            assert!(
                !kv_twice.contains(secret),
                "leaked `{secret}` on 2nd pass in: {kv_twice}"
            );
        }
        assert!(kv_once.contains("[REDACTED_SECRET]"));
    }
}

#[test]
fn redacts_quoted_secrets_alongside_quoted_turkish_paths_idempotently() {
    let line = concat!(
        r#"password="MySecret123" api_key='gizli_anahtar' "#,
        r#"Bearer "token123" Bearer 'tok_abc' "#,
        r#"client_secret="iki kelime gizli" access_token='uc kelime gizli' "#,
        r#"path="C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4" ok"#
    );
    let once = sanitize_line(line);
    let twice = sanitize_line(&once);
    let thrice = sanitize_line(&twice);

    for secret in [
        "MySecret123",
        "gizli_anahtar",
        "token123",
        "tok_abc",
        "iki kelime gizli",
        "uc kelime gizli",
        "Alparslan",
        "Orçun",
        "Masaüstü",
        "Gizli Video",
    ] {
        assert!(!once.contains(secret), "leaked `{secret}` in: {once}");
    }
    assert!(
        once.contains(r#"password="[REDACTED_SECRET]""#),
        "got: {once}"
    );
    assert!(once.contains("api_key='[REDACTED_SECRET]'"), "got: {once}");
    assert!(
        once.contains(r#"client_secret="[REDACTED_SECRET]""#),
        "got: {once}"
    );
    assert!(
        once.contains("access_token='[REDACTED_SECRET]'"),
        "got: {once}"
    );
    assert!(
        once.contains(r#""<USER>\<PATH:ext=.mp4,non_ascii=true>""#),
        "got: {once}"
    );
    assert!(!once.contains("]]"), "unexpected double bracket: {once}");
    assert_eq!(twice, once);
    assert_eq!(thrice, once);
}

#[test]
fn writer_sanitizes_split_tokens_and_mid_utf8_codepoint_boundaries() -> TestResult {
    let dir = TempDir::new()?;
    let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;

    // Split secrets across write boundaries including `Bearer `, `hf_`, `ghp_`, `sk-`, `password=`.
    writer.write_all(b"auth=Bea")?;
    writer.write_all(b"rer eyJhbGci.payload.")?;
    writer.write_all(b"sig123 hf_")?;
    writer.write_all(b"SplitHf9988 ghp_")?;
    writer.write_all(b"SplitGh7766 sk-")?;
    writer.write_all(b"SplitSk5544 pass")?;
    writer.write_all(b"word=SplitPw3322\r")?;
    writer.write_all(b"\n")?;

    // Split a Turkish Windows path right in the middle of a multi-byte UTF-8 character (`ç`).
    let path_line = r"path=C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 done";
    let bytes = path_line.as_bytes();
    let c_cedilla_pos = path_line
        .find('ç')
        .ok_or("expected Turkish char in test string")?;
    writer.write_all(&bytes[..c_cedilla_pos + 1])?;
    writer.write_all(&bytes[c_cedilla_pos + 1..])?;
    writer.write_all(b"\n")?;

    // Extreme 1-byte-at-a-time streaming split across a UNC path.
    for b in br"unc=\\192.168.1.5\Gizli Share\kayit.wav ok"
        .iter()
        .copied()
    {
        writer.write_all(&[b])?;
    }
    writer.flush()?;

    let text = read_all_log_text(dir.path())?;
    for forbidden in [
        "eyJhbGci",
        "sig123",
        "SplitHf9988",
        "SplitGh7766",
        "SplitSk5544",
        "SplitPw3322",
        "Alparslan",
        "Orçun",
        "Masaüstü",
        "Gizli",
        "192.168.1.5",
        "kayit.wav",
    ] {
        assert!(!text.contains(forbidden), "leaked `{forbidden}` in: {text}");
    }
    assert!(text.contains("[REDACTED_SECRET]"));
    assert!(text.contains("ext=.mp4,non_ascii=true"));
    assert!(text.contains("ext=.wav,non_ascii=false"));
    Ok(())
}

#[test]
fn writer_rotates_at_5mib_and_wraps_fixed_five_slots_non_cascading() -> TestResult {
    // Part A: Live write exceeding 5 MiB triggers rollover from whixpi-0.log to whixpi-1.log.
    let dir_live = TempDir::new()?;
    let mut writer_live = SanitizingRollingWriter::new(dir_live.path().to_path_buf())?;
    let line = format!("{}\n", "a".repeat(1000));
    for _ in 0..5_300 {
        writer_live.write_all(line.as_bytes())?;
    }
    writer_live.flush()?;

    let files_live = collect_log_files(dir_live.path())?;
    assert_eq!(
        files_live.len(),
        2,
        "expected rollover to 2 files: {files_live:?}"
    );
    for (name, len) in &files_live {
        assert!(*len <= MAX_LOG_FILE_BYTES, "{name} exceeded 5 MiB: {len}");
    }

    // Part B: Pre-seed all 5 slots at exact 5 MiB capacity with staggered mtimes so
    // `select_initial_slot` wraps to oldest slot (slot 2) without leaving > 5 files.
    let dir_wrap = TempDir::new()?;
    let base_time = SystemTime::now() - Duration::from_secs(600);
    for slot in 0..MAX_LOG_FILES {
        let p = dir_wrap.path().join(format!("whixpi-{slot}.log"));
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&p)?;
        f.set_len(MAX_LOG_FILE_BYTES)?;
        let offset = if slot == 2 { 0 } else { (slot as u64 + 1) * 10 };
        f.set_modified(base_time + Duration::from_secs(offset))?;
    }

    let mut writer_wrap = SanitizingRollingWriter::new(dir_wrap.path().to_path_buf())?;
    writer_wrap.write_all(b"wrap_marker=ok hf_WrapSecret123\n")?;
    writer_wrap.flush()?;

    let files_wrap = collect_log_files(dir_wrap.path())?;
    assert_eq!(files_wrap.len(), MAX_LOG_FILES);
    let total_bytes: u64 = files_wrap.iter().map(|(_, len)| *len).sum();
    assert!(total_bytes <= MAX_LOG_FILE_BYTES * (MAX_LOG_FILES as u64));

    let slot2 = fs::read_to_string(dir_wrap.path().join("whixpi-2.log"))?;
    assert!(slot2.contains("wrap_marker=ok"));
    assert!(slot2.contains("[REDACTED_SECRET]"));
    assert!(!slot2.contains("hf_WrapSecret123"));
    assert!(slot2.len() < 1024, "oldest slot should have been truncated");
    Ok(())
}

#[test]
fn writer_concurrent_make_writer_and_purge_recover_cleanly() -> TestResult {
    let dir = TempDir::new()?;
    let writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
    let non_log = dir.path().join("keep.txt");
    fs::write(&non_log, b"keep-me")?;

    // Each clone maintains its own `pending_line` buffer, so even concurrent multi-part
    // writes remain completely isolated and sanitized per line.
    let mut handles = Vec::new();
    for tid in 0..6usize {
        let mut w = writer.make_writer();
        handles.push(thread::spawn(move || -> std::io::Result<()> {
            for i in 0..25usize {
                let line = format!(
                    "tid={tid} i={i} C:\\Users\\Alparslan Orçun\\Masaüstü\\Gizli_{tid}_{i}.mp4 hf_ThreadSecret{tid}_{i}\n"
                );
                w.write_all(line.as_bytes())?;
            }
            w.flush()
        }));
    }
    for h in handles {
        let join_res = h.join().map_err(|_| "writer thread panicked")?;
        join_res?;
    }

    let text = read_all_log_text(dir.path())?;
    assert!(!text.contains("Alparslan"));
    assert!(!text.contains("Orçun"));
    assert!(!text.contains("Masaüstü"));
    assert!(!text.contains("ThreadSecret"));
    assert_eq!(text.lines().filter(|l| !l.is_empty()).count(), 150);

    let removed = purge_all_logs(dir.path())?;
    assert!(removed >= 1);
    assert!(
        non_log.is_file(),
        "purge_all_logs must not delete non-.log files"
    );

    let mut w_after = writer.clone();
    w_after.write_all(b"after_purge=ok password=HiddenAfterPurge\n")?;
    w_after.flush()?;
    let after_text = read_all_log_text(dir.path())?;
    assert!(after_text.contains("after_purge=ok"));
    assert!(!after_text.contains("HiddenAfterPurge"));
    Ok(())
}

#[test]
fn diagnostic_bundle_double_sanitizes_raw_logs_metadata_and_caps_lines() -> TestResult {
    let dir = TempDir::new()?;
    let older = dir.path().join("whixpi-0.log");
    let newer = dir.path().join("whixpi-1.log");
    let ignored = dir.path().join("notes.txt");

    let mut older_body = String::new();
    for i in 0..120 {
        older_body.push_str(&format!(
            "old_line_{i} C:\\Users\\Alparslan Orçun\\Masaüstü\\Gizli_{i}.mp4 hf_OldSecret{i}\n"
        ));
    }
    fs::write(&older, older_body)?;
    thread::sleep(Duration::from_millis(40));

    let mut newer_body = String::new();
    for i in 0..130 {
        newer_body.push_str(&format!(
            "new_line_{i} \\\\192.168.1.5\\Gizli Paylaşım\\kayit_{i}.wav ghp_NewSecret{i}\n"
        ));
    }
    fs::write(&newer, newer_body)?;
    fs::write(&ignored, "SHOULD_NOT_APPEAR_IN_BUNDLE\n")?;

    let bundle = build_diagnostic_bundle(
        dir.path(),
        "0.1.0 sk-verSecret1234",
        r#"GPU: RTX 4060 Ti path="C:\Users\Alparslan Orçun\Masaüstü\driver.dll" password=hwPw99"#,
        "model=bitig Bearer eyJ.model.jwt src=/Users/orcun/Secret Folder/a.mkv",
    )?;

    for forbidden in [
        "sk-verSecret1234",
        "Alparslan",
        "Orçun",
        "Masaüstü",
        "driver.dll",
        "hwPw99",
        "eyJ.model.jwt",
        "orcun",
        "Secret Folder",
        "192.168.1.5",
        "Paylaşım",
        "OldSecret",
        "NewSecret",
        "SHOULD_NOT_APPEAR_IN_BUNDLE",
        "old_line_0 ",
        "old_line_49 ",
    ] {
        assert!(
            !bundle.contains(forbidden),
            "leaked `{forbidden}` in bundle:\n{bundle}"
        );
    }

    assert!(bundle.contains("[REDACTED_SECRET]"));
    assert!(bundle.contains("<USER>"));
    assert!(bundle.contains("old_line_50 "));
    assert!(bundle.contains("new_line_129 "));
    let section = bundle
        .split("## Recent Sanitized Logs\n")
        .nth(1)
        .ok_or("missing log section header")?;
    assert_eq!(section.lines().count(), 200);
    Ok(())
}

#[test]
fn writer_handles_64k_unterminated_line_without_panic_or_leak() -> TestResult {
    let dir = TempDir::new()?;
    let mut writer = SanitizingRollingWriter::new(dir.path().to_path_buf())?;
    let payload = format!(
        "prefix hf_LongSecret12345 {}",
        "ç".repeat(36_000) // ~72 KB > 64 KiB PENDING_LINE_LIMIT_BYTES
    );
    writer.write_all(payload.as_bytes())?;
    writer.flush()?;

    let text = read_all_log_text(dir.path())?;
    assert!(!text.contains("LongSecret12345"));
    assert!(text.contains("[REDACTED_SECRET]"));
    for line in text.lines() {
        assert!(line.chars().count() <= MAX_LOG_LINE_CHARS);
    }
    Ok(())
}
