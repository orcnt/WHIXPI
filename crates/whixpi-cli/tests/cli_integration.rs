use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::tempdir;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const WHIXPI_BIN: &str = env!("CARGO_BIN_EXE_whixpi");

fn run_whixpi(
    args: &[&str],
) -> std::result::Result<(Output, String, String), Box<dyn std::error::Error>> {
    let output = Command::new(WHIXPI_BIN).args(args).output()?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    Ok((output, stdout, stderr))
}

fn prepare_portable_binary(
    root: &Path,
    security_toml: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let bin_name = Path::new(WHIXPI_BIN)
        .file_name()
        .ok_or("missing binary file name")?;
    let copied_bin = root.join(bin_name);
    if fs::hard_link(WHIXPI_BIN, &copied_bin).is_err() {
        fs::copy(WHIXPI_BIN, &copied_bin)?;
    }
    let cfg_dir = root.join("data").join("config");
    fs::create_dir_all(&cfg_dir)?;
    fs::write(cfg_dir.join("security.toml"), security_toml)?;
    Ok(copied_bin)
}

fn spawn_with_etxtbsy_retry(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    let mut last_err = None;
    for attempt in 0..16 {
        match cmd.spawn() {
            Ok(child) => return Ok(child),
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 15 => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::ExecutableFileBusy, "busy")))
}

fn output_with_etxtbsy_retry(cmd: &mut Command) -> std::io::Result<Output> {
    let mut last_err = None;
    for attempt in 0..16 {
        match cmd.output() {
            Ok(out) => return Ok(out),
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 15 => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::ExecutableFileBusy, "busy")))
}

fn run_mcp_session(
    bin_path: &Path,
    requests: &[Value],
) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let mut cmd = Command::new(bin_path);
    cmd.arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_with_etxtbsy_retry(&mut cmd)?;

    {
        let stdin = child.stdin.as_mut().ok_or("failed to open child stdin")?;
        for req in requests {
            let line = serde_json::to_string(req)?;
            writeln!(stdin, "{line}")?;
        }
        stdin.flush()?;
    }

    let output = child.wait_with_output()?;
    assert!(
        output.status.success(),
        "mcp exited unexpectedly with {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout)?;
    let mut replies = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(trimmed)?;
        replies.push(parsed);
    }
    Ok(replies)
}

fn fake_timing_json() -> Value {
    json!({
        "schema_version": "1.0",
        "source": {
            "file_name": "ornek_kayit.mp4",
            "language": "tr",
            "duration_seconds": 5.0
        },
        "status": "success",
        "warnings": [],
        "stages": {
            "asr_align": {
                "status": "ok",
                "duration_ms": 120
            }
        },
        "processing": {
            "language": "tr",
            "model_name": "qitv-asr-tr-parakeet",
            "content_mode": "video",
            "vram_profile": "auto",
            "bridge_ms": 100,
            "word_bridge_ms": 50,
            "max_lines": "2",
            "max_words": "0",
            "base_limit": 75,
            "alignment_engine": "OmniASR-300m",
            "device": "cpu",
            "cuda_available": false,
            "ffmpeg_source": "symphonia_native",
            "ffmpeg_executable": "symphonia_native"
        },
        "sentences": [
            {
                "id": 1,
                "text": "İstanbul'da Cloud harika çalışıyor.",
                "start": 0.2,
                "end": 2.4
            },
            {
                "id": 2,
                "text": "Işık hızında çıktı aldık.",
                "start": 3.0,
                "end": 4.6
            }
        ],
        "words": [
            {
                "id": 1,
                "word": "İstanbul'da",
                "start": 0.2,
                "end": 0.8,
                "alignment_score": 0.96,
                "timing_status": "timed"
            },
            {
                "id": 2,
                "word": "Cloud",
                "start": 0.85,
                "end": 1.3,
                "alignment_score": 0.52,
                "timing_status": "timed"
            },
            {
                "id": 3,
                "word": "harika",
                "start": 1.35,
                "end": 1.8,
                "alignment_score": 0.88,
                "timing_status": "timed"
            },
            {
                "id": 4,
                "word": "çalışıyor.",
                "start": 1.85,
                "end": 2.4,
                "alignment_score": 0.91,
                "timing_status": "timed"
            },
            {
                "id": 5,
                "word": "Işık",
                "start": 3.0,
                "end": 3.4,
                "alignment_score": 0.45,
                "timing_status": "timed"
            },
            {
                "id": 6,
                "word": "hızında",
                "start": 3.45,
                "end": 3.9,
                "alignment_score": 0.93,
                "timing_status": "timed"
            },
            {
                "id": 7,
                "word": "çıktı",
                "start": 3.95,
                "end": 4.25,
                "alignment_score": 0.94,
                "timing_status": "timed"
            },
            {
                "id": 8,
                "word": "aldık.",
                "start": 4.3,
                "end": 4.6,
                "alignment_score": 0.95,
                "timing_status": "timed"
            }
        ],
        "validation": {
            "total_words": 8,
            "timed_words": 8,
            "untimed_words": 0,
            "invalid_timing_words": 0,
            "warning_count": 0
        }
    })
}

#[test]
fn doctor_json_exits_zero_and_never_leaks_local_ffmpeg_path() -> TestResult {
    let (output, stdout, stderr) = run_whixpi(&["doctor", "--json"])?;
    assert!(
        output.status.success(),
        "doctor --json failed ({:?}): {stderr}",
        output.status.code()
    );
    let report: Value = serde_json::from_str(&stdout)?;
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));

    let ff_src = report["ffmpeg_source"]
        .as_str()
        .ok_or("missing ffmpeg_source")?;
    assert!(
        matches!(ff_src, "bundled" | "system_path" | "symphonia_native"),
        "unexpected ffmpeg_source label: {ff_src}"
    );
    assert!(!ff_src.contains('/') && !ff_src.contains('\\') && !ff_src.contains(':'));
    assert!(report["models"].is_array());
    assert!(report["security"].is_object());
    assert!(
        report["hardware"]["cpu_cores"]
            .as_u64()
            .is_some_and(|n| n >= 1)
    );
    Ok(())
}

#[test]
fn schema_reports_dmm_1_0_four_modes_and_eleven_formats() -> TestResult {
    let (output, stdout, stderr) = run_whixpi(&["schema"])?;
    assert!(
        output.status.success(),
        "schema failed ({:?}): {stderr}",
        output.status.code()
    );
    let schema: Value = serde_json::from_str(&stdout)?;
    assert_eq!(schema["dmm_schema_version"], "1.0");

    let modes = schema["content_modes"]
        .as_array()
        .ok_or("content_modes must be array")?;
    assert_eq!(modes.len(), 4);
    let mode_names: Vec<&str> = modes.iter().filter_map(|m| m["mode"].as_str()).collect();
    assert_eq!(mode_names, vec!["video", "film", "music", "podcast"]);

    let formats = schema["output_formats"]
        .as_array()
        .ok_or("output_formats must be array")?;
    assert_eq!(formats.len(), 11);
    for expected in [
        "dmm_package",
        "sentence_srt",
        "word_srt",
        "plain_txt",
        "timed_txt",
        "vtt",
        "ass_karaoke",
        "lrc",
        "markdown",
        "docx",
        "odt",
    ] {
        assert!(formats.iter().any(|f| f.as_str() == Some(expected)));
    }
    Ok(())
}

#[test]
fn setup_ai_prints_valid_mcp_configs_and_exports_bomless_skill_md() -> TestResult {
    let (cc_out, cc_stdout, cc_stderr) = run_whixpi(&["setup-ai", "--print-mcp", "claude-code"])?;
    assert!(
        cc_out.status.success(),
        "setup-ai claude-code failed: {cc_stderr}"
    );
    let cc_json: Value = serde_json::from_str(&cc_stdout)?;
    assert_eq!(cc_json["mcpServers"]["whixpi"]["args"][0], "mcp");
    assert!(cc_json["mcpServers"]["whixpi"]["command"].is_string());

    let (codex_out, codex_stdout, codex_stderr) =
        run_whixpi(&["setup-ai", "--print-mcp", "codex"])?;
    assert!(
        codex_out.status.success(),
        "setup-ai codex failed: {codex_stderr}"
    );
    assert!(codex_stdout.contains("[mcp_servers.whixpi]"));
    assert!(codex_stdout.contains("args = [\"mcp\"]"));

    let dir = tempdir()?;
    let dir_str = dir.path().to_string_lossy().into_owned();
    let (sk_out, _sk_stdout, sk_stderr) = run_whixpi(&["setup-ai", "--export-skill", &dir_str])?;
    assert!(
        sk_out.status.success(),
        "setup-ai --export-skill failed: {sk_stderr}"
    );

    let skill_path = dir.path().join("SKILL.md");
    assert!(skill_path.exists());
    let bytes = fs::read(&skill_path)?;
    assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let text = String::from_utf8(bytes)?;
    assert!(text.starts_with("---\n"));
    assert!(text.contains("\nname: whixpi\n"));
    assert!(text.contains("\nlicense: MIT\n"));
    assert!(text.contains("whixpi_query_transcript"));
    Ok(())
}

#[test]
fn mcp_stdio_initialize_tools_list_and_master_switch_off_rejection() -> TestResult {
    let dir = tempdir()?;
    let sec_toml = "security_version = 1\nmcp_enabled = false\nmcp_allow_read = true\nmcp_allow_config_glossary = false\nallowed_roots = []\n";
    let bin = prepare_portable_binary(dir.path(), sec_toml)?;

    let replies = run_mcp_session(
        &bin,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "whixpi_status", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "unknown/method",
                "params": {}
            }),
        ],
    )?;

    // Notification produces no reply, so exactly 4 responses are expected.
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "whixpi");

    assert_eq!(replies[1]["id"], 2);
    let tools = replies[1]["result"]["tools"]
        .as_array()
        .ok_or("tools must be an array")?;
    assert_eq!(tools.len(), 17);

    assert_eq!(replies[2]["id"], 3);
    assert_eq!(replies[2]["result"]["isError"], true);
    let err_text = replies[2]["result"]["content"][0]["text"]
        .as_str()
        .ok_or("missing tool error text")?;
    let err_payload: Value = serde_json::from_str(err_text)?;
    assert_eq!(err_payload["exit_code"], 3);

    assert_eq!(replies[3]["id"], 4);
    assert_eq!(replies[3]["error"]["code"], -32601);
    Ok(())
}

#[test]
fn mcp_stdio_blocks_privilege_escalation_even_with_config_switch_enabled() -> TestResult {
    let dir = tempdir()?;
    let escaped_root = dir.path().to_string_lossy().replace('\\', "\\\\");
    let sec_toml = format!(
        "security_version = 1\n\
         mcp_enabled = true\n\
         mcp_allow_read = true\n\
         mcp_allow_config_glossary = true\n\
         mcp_allow_update_apply = false\n\
         allowed_roots = [\"{escaped_root}\"]\n"
    );
    let bin = prepare_portable_binary(dir.path(), &sec_toml)?;

    let replies = run_mcp_session(
        &bin,
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "whixpi_status", "arguments": {} }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "whixpi_config_set",
                    "arguments": { "key": "mcp_allow_update_apply", "value": true }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "whixpi_config_set",
                    "arguments": { "key": "allowed_roots", "value": ["C:\\"] }
                }
            }),
        ],
    )?;

    assert_eq!(replies.len(), 3);

    assert_eq!(replies[0]["result"]["isError"], false);
    let status_text = replies[0]["result"]["content"][0]["text"]
        .as_str()
        .ok_or("missing status text")?;
    let status_json: Value = serde_json::from_str(status_text)?;
    assert_eq!(status_json["listening_ports"], 0);
    assert_eq!(status_json["telemetry"], "disabled");

    for reply in &replies[1..] {
        assert_eq!(reply["result"]["isError"], true);
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing escalation error text")?;
        let payload: Value = serde_json::from_str(text)?;
        assert_eq!(payload["exit_code"], 3);
        let msg = payload["error"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            msg.contains("privilege escalation"),
            "unexpected error: {msg}"
        );
    }

    // Confirm security.toml on disk stayed untouched.
    let sec_after =
        fs::read_to_string(dir.path().join("data").join("config").join("security.toml"))?;
    assert!(sec_after.contains("mcp_allow_update_apply = false"));
    Ok(())
}

#[test]
fn query_subcommand_filters_turkish_search_confidence_range_and_limit() -> TestResult {
    let dir = tempdir()?;
    let timing_path = dir.path().join("ornek_kayit_veri_timing.json");
    fs::write(
        &timing_path,
        serde_json::to_string_pretty(&fake_timing_json())?,
    )?;
    let timing_str = timing_path.to_string_lossy().into_owned();

    // Turkish case-insensitive search ("istanbul" matches "İstanbul'da").
    let (s_out, s_stdout, s_stderr) =
        run_whixpi(&["query", &timing_str, "--search", "istanbul", "--json"])?;
    assert!(s_out.status.success(), "query search failed: {s_stderr}");
    let s_json: Value = serde_json::from_str(&s_stdout)?;
    assert_eq!(s_json["total_matching_words"], 1);
    assert_eq!(s_json["words"][0]["word"], "İstanbul'da");

    // Low confidence (< 0.7): "Cloud" (0.52) and "Işık" (0.45).
    let (c_out, c_stdout, c_stderr) =
        run_whixpi(&["query", &timing_str, "--low-confidence", "0.7", "--json"])?;
    assert!(
        c_out.status.success(),
        "query low-confidence failed: {c_stderr}"
    );
    let c_json: Value = serde_json::from_str(&c_stdout)?;
    assert_eq!(c_json["total_matching_words"], 2);

    // Time range + limit truncation.
    let (r_out, r_stdout, r_stderr) = run_whixpi(&[
        "query",
        &timing_str,
        "--range",
        "2.9:4.7",
        "--limit",
        "1",
        "--json",
    ])?;
    assert!(r_out.status.success(), "query range failed: {r_stderr}");
    let r_json: Value = serde_json::from_str(&r_stdout)?;
    assert_eq!(r_json["total_matching_words"], 4);
    assert_eq!(r_json["truncated"], true);
    assert_eq!(r_json["words"].as_array().map_or(0, Vec::len), 1);
    Ok(())
}

#[test]
fn reexport_applies_word_edits_into_both_csv_and_sentence_srt() -> TestResult {
    let dir = tempdir()?;
    let timing_path = dir.path().join("ornek_kayit_veri_timing.json");
    let edits_path = dir.path().join("edits.json");
    let out_dir = dir.path().join("out");

    fs::write(
        &timing_path,
        serde_json::to_string_pretty(&fake_timing_json())?,
    )?;
    fs::write(
        &edits_path,
        serde_json::to_string_pretty(&json!([
            { "word_id": 2, "new_word": "Claude" }
        ]))?,
    )?;

    let timing_str = timing_path.to_string_lossy().into_owned();
    let edits_str = edits_path.to_string_lossy().into_owned();
    let out_dir_str = out_dir.to_string_lossy().into_owned();

    let (output, stdout, stderr) = run_whixpi(&[
        "reexport",
        &timing_str,
        "--edits",
        &edits_str,
        "--formats",
        "dmm_package,sentence_srt",
        "--out-dir",
        &out_dir_str,
        "--json",
    ])?;
    assert!(
        output.status.success(),
        "reexport failed ({:?}): {stderr}",
        output.status.code()
    );

    let res: Value = serde_json::from_str(&stdout)?;
    assert_eq!(res["applied_edits"], 1);
    assert_eq!(res["word_count"], 8);

    let csv_path = out_dir.join("ornek_kayit_veri_words.csv");
    let srt_path = out_dir.join("ornek_kayit_cumle.srt");
    let timing_out_path = out_dir.join("ornek_kayit_veri_timing.json");
    for p in [&csv_path, &srt_path, &timing_out_path] {
        let bytes = fs::read(p)?;
        assert!(
            !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "BOM in {}",
            p.display()
        );
    }

    let csv_text = fs::read_to_string(&csv_path)?;
    let srt_text = fs::read_to_string(&srt_path)?;
    assert!(csv_text.contains(",Claude,"));
    assert!(!csv_text.contains(",Cloud,"));
    assert!(srt_text.contains("Claude"));
    assert!(!srt_text.contains("Cloud"));
    Ok(())
}

#[test]
fn invalid_format_and_missing_files_return_documented_exit_codes() -> TestResult {
    let dir = tempdir()?;
    let timing_path = dir.path().join("sample_veri_timing.json");
    let edits_path = dir.path().join("edits.json");
    fs::write(
        &timing_path,
        serde_json::to_string_pretty(&fake_timing_json())?,
    )?;
    fs::write(&edits_path, "[]")?;

    // Unsupported format -> exit code 2 (InvalidInput/UnsupportedFormat).
    let (fmt_out, fmt_stdout, _fmt_stderr) = run_whixpi(&[
        "reexport",
        &timing_path.to_string_lossy(),
        "--edits",
        &edits_path.to_string_lossy(),
        "--formats",
        "not_a_real_format",
        "--json",
    ])?;
    assert_eq!(fmt_out.status.code(), Some(2));
    let fmt_err: Value = serde_json::from_str(&fmt_stdout)?;
    assert_eq!(fmt_err["exit_code"], 2);

    // Missing file -> exit code 2 or 5 (never 0, never panic).
    let missing = dir.path().join("does_not_exist.json");
    let (miss_out, miss_stdout, _miss_stderr) =
        run_whixpi(&["query", &missing.to_string_lossy(), "--json"])?;
    assert!(
        matches!(miss_out.status.code(), Some(2) | Some(5)),
        "expected exit code 2 or 5 for missing file, got {:?}",
        miss_out.status.code()
    );
    let miss_err: Value = serde_json::from_str(&miss_stdout)?;
    assert!(matches!(miss_err["exit_code"].as_i64(), Some(2) | Some(5)));

    // Missing media file on probe -> exit code 2 or 5.
    let missing_mp4 = dir.path().join("missing.mp4");
    let (probe_out, probe_stdout, _probe_stderr) =
        run_whixpi(&["probe", &missing_mp4.to_string_lossy(), "--json"])?;
    assert!(
        matches!(probe_out.status.code(), Some(2) | Some(5)),
        "expected exit code 2 or 5 for missing media, got {:?}",
        probe_out.status.code()
    );
    let probe_err: Value = serde_json::from_str(&probe_stdout)?;
    assert!(matches!(probe_err["exit_code"].as_i64(), Some(2) | Some(5)));
    Ok(())
}

#[test]
fn cli_config_set_blocks_security_keys_with_exit_code_three() -> TestResult {
    let dir = tempdir()?;
    let bin = prepare_portable_binary(
        dir.path(),
        "security_version = 1\nmcp_enabled = false\nallowed_roots = []\n",
    )?;
    let mut cmd = Command::new(bin);
    cmd.args(["config", "set", "mcp_allow_update_apply", "true", "--json"]);
    let output = output_with_etxtbsy_retry(&mut cmd)?;
    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let err: Value = serde_json::from_str(&stdout)?;
    assert_eq!(err["exit_code"], 3);
    Ok(())
}
