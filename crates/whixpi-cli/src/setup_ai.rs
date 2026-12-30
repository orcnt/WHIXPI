use std::path::{Path, PathBuf};

use serde_json::json;
use whixpi_core::{Result, WhixpiError};

use crate::cli::{AiClient, PromptLang};
use crate::pipeline::write_text_atomic;

/// Canonical single-source-of-truth `agentskills.io` skill embedded from `integrations/skill/SKILL.md`.
pub const CANONICAL_SKILL_MD: &str = include_str!("../../../integrations/skill/SKILL.md");

/// Parses canonical hyphenated AI client IDs and backward-compatible underscore aliases.
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_ai_client(raw: &str) -> Result<AiClient> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "antigravity" => Ok(AiClient::Antigravity),
        "claude-desktop" | "claude_desktop" => Ok(AiClient::ClaudeDesktop),
        "claude-code" | "claude_code" => Ok(AiClient::ClaudeCode),
        "cursor" => Ok(AiClient::Cursor),
        "codex" => Ok(AiClient::Codex),
        "vscode" => Ok(AiClient::Vscode),
        "gemini-cli" | "gemini_cli" => Ok(AiClient::GeminiCli),
        "generic" => Ok(AiClient::Generic),
        other => Err(WhixpiError::InvalidInput(format!(
            "unknown AI client '{other}' (expected antigravity, claude-desktop, claude-code, cursor, codex, vscode, gemini-cli, or generic)"
        ))),
    }
}

/// Renders the equivalent `claude mcp add` CLI command for Claude Code.
#[must_use]
pub fn render_claude_code_cli_command(exe_path: &Path) -> String {
    let exe_str = exe_path.to_string_lossy();
    format!("claude mcp add whixpi -- \"{exe_str}\" mcp")
}

/// Renders both the `claude mcp add` CLI command and `.mcp.json` JSON template consistently.
#[cfg_attr(not(test), allow(dead_code))]
#[must_use]
pub fn render_claude_code_bundle(exe_path: &Path) -> String {
    let cli = render_claude_code_cli_command(exe_path);
    let json = render_mcp_config(AiClient::ClaudeCode, exe_path);
    format!("# CLI\n{cli}\n\n# .mcp.json\n{json}\n")
}

fn escape_toml_basic_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// Renders ready-to-paste MCP configuration for the target AI client.
#[must_use]
pub fn render_mcp_config(client: AiClient, exe_path: &Path) -> String {
    let exe_str = exe_path.to_string_lossy().into_owned();
    match client {
        AiClient::Codex => {
            let escaped = escape_toml_basic_string(&exe_str);
            format!("[mcp_servers.whixpi]\ncommand = \"{escaped}\"\nargs = [\"mcp\"]\n")
        }
        AiClient::Vscode => {
            let doc = json!({
                "servers": {
                    "whixpi": {
                        "type": "stdio",
                        "command": exe_str,
                        "args": ["mcp"]
                    }
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
        }
        AiClient::Antigravity
        | AiClient::ClaudeDesktop
        | AiClient::ClaudeCode
        | AiClient::Cursor
        | AiClient::GeminiCli
        | AiClient::Generic => {
            let doc = json!({
                "mcpServers": {
                    "whixpi": {
                        "command": exe_str,
                        "args": ["mcp"]
                    }
                }
            });
            serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
        }
    }
}

/// Renders a one-shot TR/EN setup prompt instructing an AI assistant to connect WHIXPI safely.
#[must_use]
pub fn render_setup_prompt(lang: PromptLang, exe_path: &Path) -> String {
    let exe_str = exe_path.to_string_lossy();
    let claude_cmd = render_claude_code_cli_command(exe_path);
    match lang {
        PromptLang::Tr => format!(
            "WHIXPI yerel transkripsiyon motorunu bu ortama güvenli biçimde bağlamak istiyorum.\n\
             Yürütülebilir dosya: `{exe_str}`\n\
             \n\
             Lütfen şu adımları uygula:\n\
             1. `{exe_str} --version` ve `{exe_str} doctor --json` komutlarını çalıştırıp sürüm, donanım, FFmpeg kaynağı, model ve güvenlik özetini bana göster.\n\
             2. Onayımı almadan hiçbir yapılandırmaya yazma. Mevcut istemciyi seç (`antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`). Onayımdan sonra `{exe_str} setup-ai --print-mcp <istemci>` çıktısını MCP ayarına ekle (yalnız stdio, ağ portu yok; `claude-code` için eşdeğer CLI: `{claude_cmd}`).\n\
             3. `{exe_str} setup-ai --export-skill <skill-klasoru>` ile `SKILL.md` dosyasını kendi beceri / 2. beyin klasörüne bağla; uzun kayıtlarda `--summary-only` ve `whixpi_query_transcript` kullan.\n\
             4. Güvenlik notu: `security.toml` içindeki MCP ana şalterini, izinli klasörleri (`allowed_roots`) ve 6 yetki anahtarını yalnızca ben elle veya masaüstü arayüzünden açacağım; bunları değiştirmeye çalışma. Sarı rozetli modellerde açık onayım olmadan `--accept-license` kullanma.\n\
             5. Yeniden yüklemeden sonra `tools/list` çıktısında 17 aracın göründüğünü doğrula."
        ),
        PromptLang::En => format!(
            "I want to safely connect the local WHIXPI transcription engine to this environment.\n\
             Executable: `{exe_str}`\n\
             \n\
             Please follow these steps:\n\
             1. Run `{exe_str} --version` and `{exe_str} doctor --json` and summarize version, hardware, FFmpeg source, models, and security switch status.\n\
             2. Ask for my confirmation before writing any config file. Pick the client (`antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`). After approval, add the output of `{exe_str} setup-ai --print-mcp <client>` to your MCP config (stdio only, zero listening ports; equivalent CLI for `claude-code`: `{claude_cmd}`).\n\
             3. Export `SKILL.md` using `{exe_str} setup-ai --export-skill <skills-dir>` and link it into your skills / second-brain directory; use `--summary-only` and `whixpi_query_transcript` on long recordings.\n\
             4. Security rule: only I will enable the MCP master switch, `allowed_roots`, and the 6 permission switches in `security.toml` manually or via the GUI; do not try to modify them. Never pass `--accept-license` for Yellow-badge models without my explicit approval.\n\
             5. After reloading, confirm `tools/list` exposes all 17 tools."
        ),
    }
}

#[must_use]
#[cfg(test)]
pub const fn embedded_skill_md() -> &'static str {
    CANONICAL_SKILL_MD
}

/// Exports the embedded `agentskills.io` `SKILL.md` (UTF-8 without BOM) atomically.
pub fn export_skill(target: &Path) -> Result<PathBuf> {
    let dest = if target.is_dir()
        || target
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("md"))
    {
        std::fs::create_dir_all(target)?;
        target.join("SKILL.md")
    } else {
        if let Some(parent) = target.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        target.to_path_buf()
    };
    let normalized = CANONICAL_SKILL_MD.replace("\r\n", "\n");
    write_text_atomic(&dest, &normalized)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_mcp_configs_for_all_clients() -> std::result::Result<(), Box<dyn std::error::Error>>
    {
        let exe = Path::new(r"C:\Tools\WHIXPI\whixpi.exe");

        for client in [
            AiClient::Antigravity,
            AiClient::ClaudeDesktop,
            AiClient::ClaudeCode,
            AiClient::Cursor,
            AiClient::GeminiCli,
            AiClient::Generic,
        ] {
            let out = render_mcp_config(client, exe);
            let parsed: serde_json::Value = serde_json::from_str(&out)?;
            assert_eq!(
                parsed["mcpServers"]["whixpi"]["args"][0],
                serde_json::json!("mcp")
            );
            assert_eq!(
                parsed["mcpServers"]["whixpi"]["command"],
                serde_json::json!(r"C:\Tools\WHIXPI\whixpi.exe")
            );
        }

        let vscode = render_mcp_config(AiClient::Vscode, exe);
        let vscode_json: serde_json::Value = serde_json::from_str(&vscode)?;
        assert_eq!(vscode_json["servers"]["whixpi"]["type"], "stdio");

        let codex = render_mcp_config(AiClient::Codex, exe);
        assert!(codex.contains("[mcp_servers.whixpi]"));
        assert!(codex.contains(r#"command = "C:\\Tools\\WHIXPI\\whixpi.exe""#));
        assert!(codex.contains(r#"args = ["mcp"]"#));
        Ok(())
    }

    #[test]
    fn embedded_skill_has_valid_frontmatter_and_exports_without_bom()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let md = embedded_skill_md().replace("\r\n", "\n");
        assert!(md.starts_with("---\n"));
        assert!(md.contains("\nname: whixpi\n"));
        assert!(md.contains("\ndescription: "));
        assert!(md.contains("\nlicense: MIT\n"));
        assert!(md.contains("\n---\n"));

        let dir = tempfile::tempdir()?;
        let written = export_skill(dir.path())?;
        let bytes = std::fs::read(&written)?;
        assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let exported = String::from_utf8(bytes)?;
        assert!(!exported.contains("\r\n"));
        assert!(exported.contains("whixpi_query_transcript"));
        Ok(())
    }

    #[test]
    fn setup_prompts_include_doctor_and_security_note() {
        let exe = Path::new(r"C:\Tools\whixpi.exe");
        let tr = render_setup_prompt(PromptLang::Tr, exe);
        let en = render_setup_prompt(PromptLang::En, exe);
        assert!(tr.contains("doctor --json") && tr.contains("security.toml"));
        assert!(tr.contains("gemini-cli") && tr.contains("claude mcp add whixpi --"));
        assert!(en.contains("doctor --json") && en.contains("security.toml"));
        assert!(en.contains("gemini-cli") && en.contains("claude mcp add whixpi --"));
    }

    #[test]
    fn parse_ai_client_accepts_canonical_and_legacy_underscore_aliases()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        assert_eq!(parse_ai_client("antigravity")?, AiClient::Antigravity);
        assert_eq!(parse_ai_client("claude-desktop")?, AiClient::ClaudeDesktop);
        assert_eq!(parse_ai_client("claude_desktop")?, AiClient::ClaudeDesktop);
        assert_eq!(parse_ai_client(" CLAUDE_CODE ")?, AiClient::ClaudeCode);
        assert_eq!(parse_ai_client("claude-code")?, AiClient::ClaudeCode);
        assert_eq!(parse_ai_client("cursor")?, AiClient::Cursor);
        assert_eq!(parse_ai_client("codex")?, AiClient::Codex);
        assert_eq!(parse_ai_client("vscode")?, AiClient::Vscode);
        assert_eq!(parse_ai_client("gemini-cli")?, AiClient::GeminiCli);
        assert_eq!(parse_ai_client("gemini_cli")?, AiClient::GeminiCli);
        assert_eq!(parse_ai_client("generic")?, AiClient::Generic);
        assert!(matches!(
            parse_ai_client("unknown-client"),
            Err(WhixpiError::InvalidInput(_))
        ));
        Ok(())
    }

    #[test]
    fn claude_code_bundle_contains_cli_command_and_valid_mcp_json()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let exe = Path::new(r"C:\Tools\WHIXPI\whixpi.exe");
        let cli_cmd = render_claude_code_cli_command(exe);
        assert_eq!(
            cli_cmd,
            r#"claude mcp add whixpi -- "C:\Tools\WHIXPI\whixpi.exe" mcp"#
        );

        let bundle = render_claude_code_bundle(exe);
        assert!(bundle.contains(&cli_cmd));
        let json_part = bundle
            .split_once("# .mcp.json\n")
            .map(|(_, rest)| rest.trim())
            .ok_or("missing .mcp.json section")?;
        let parsed: serde_json::Value = serde_json::from_str(json_part)?;
        assert_eq!(parsed["mcpServers"]["whixpi"]["args"][0], "mcp");
        Ok(())
    }

    #[test]
    fn canonical_skill_md_covers_all_17_mcp_tools_and_reexport_example()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            CANONICAL_SKILL_MD,
            include_str!("../../../integrations/skill/SKILL.md")
        );
        let tools_val = crate::mcp::tool_definitions();
        let tools = tools_val.as_array().ok_or("tool_definitions not array")?;
        assert_eq!(tools.len(), 17);
        for tool in tools {
            let name = tool["name"].as_str().ok_or("tool missing name")?;
            assert!(
                CANONICAL_SKILL_MD.contains(name),
                "CANONICAL_SKILL_MD missing tool {name}"
            );
        }
        for required in [
            "license: MIT",
            "mcp_allow_read",
            "mcp_allow_transcribe",
            "mcp_allow_config_glossary",
            "mcp_allow_model_manage",
            "mcp_allow_batch_queue",
            "mcp_allow_update_check",
            "mcp_allow_update_apply",
            "--lang",
            "whixpi models",
            "whixpi config",
            "whixpi setup-ai",
            r#"{"word_id": 1, "new_word": "Örnek", "new_start": 0.42, "new_end": 0.85}"#,
        ] {
            assert!(
                CANONICAL_SKILL_MD.contains(required),
                "CANONICAL_SKILL_MD missing '{required}'"
            );
        }
        Ok(())
    }
}
