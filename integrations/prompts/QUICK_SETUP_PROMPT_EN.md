# WHIXPI — One-Shot Quick Setup Prompt (EN)

Copy and paste the block below into your AI assistant (**Claude Code**, **Antigravity**, **Cursor**, **Codex**, **VS Code**, **Gemini CLI**, etc.). Optionally replace `<WHIXPI_EXE_PATH>` before sending.

---

```text
I want to safely connect the local, zero-telemetry WHIXPI transcription and subtitle engine to this environment and my second-brain / note-taking workflow.

WHIXPI executable (if known): <WHIXPI_EXE_PATH — e.g. C:\Tools\WHIXPI\whixpi.exe; if unknown, ask me or check PATH first>

Please follow these steps in order:

1. HEALTH & ENVIRONMENT CHECK
   - Run `whixpi.exe --version` and `whixpi.exe doctor --json`.
   - Summarize version, portable mode (`portable_mode`), hardware/VRAM, FFmpeg source (`bundled` / `system_path` / `symphonia_native`), installed models & SHA-256 verification status, and security switch summary (`mcp_enabled` and the 6 switches) in a concise table.

2. ASK BEFORE WRITING ANY CONFIG FILE
   - Detect which client we are configuring (`antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli`, or `generic`).
   - Print the exact output of `whixpi.exe setup-ai --print-mcp <client>` and tell me which config file it would update (for `claude-code`, either the `.mcp.json` JSON output or the equivalent `claude mcp add whixpi -- "<WHIXPI_EXE_PATH>" mcp` CLI command may be used).
   - Wait for my explicit confirmation before modifying any config file.
   - After approval, configure strictly as `stdio` (zero listening ports, no HTTP/WebSocket server).

3. SKILL EXPORT & SECOND-BRAIN WORKFLOW
   - Export the `agentskills.io`-compatible `SKILL.md` (UTF-8 without BOM) using `whixpi.exe setup-ai --export-skill <skills-dir>`.
   - If I use a second-brain / Obsidian / Markdown vault, confirm these context-protection rules:
     * Do NOT dump full multi-hour transcripts into context; use `--summary-only` (CLI) or `whixpi_transcribe` summary (MCP).
     * Query transcripts incrementally with `whixpi_query_transcript` (or `whixpi query`) using `--search`, `--low-confidence`, `--range`, and `--limit`.
     * Write concise Markdown notes anchored to `[HH:MM:SS]` timestamps and cite the source `*_veri_timing.json`; never fabricate missing timestamps.
     * Review low-confidence words (`low_confidence: 0.7`) and apply user-approved corrections via `whixpi_reexport`.

4. HARD SECURITY BOUNDARY
   - Do NOT attempt to modify `security.toml`, `mcp_enabled`, `allowed_roots`, or any of the 6 permission switches (`mcp_allow_read`, `mcp_allow_transcribe`, `mcp_allow_config_glossary`, `mcp_allow_model_manage`, `mcp_allow_batch_queue`, `mcp_allow_update_check` / `mcp_allow_update_apply`).
   - Only I will enable those manually or via the WHIXPI Desktop GUI (`MCP Bridge` view).
   - Before downloading any model, report its license badge (Green/Yellow). Never pass `--accept-license` for a Yellow-badge model without my explicit approval.

5. POST-SETUP VERIFICATION
   - Once reloaded, verify MCP `initialize` and `tools/list` expose **17 tools**.
   - If `mcp_enabled = true`, call `whixpi_status` and verify `listening_ports: 0` and `telemetry: "disabled"`.
   - Finish with a short bullet summary of what changed, which switches remain for me to toggle, and one ready-to-run test command.
```

---

## Typical Client Config Locations (Reference)

| Client | Typical Location (Windows) | `setup-ai --print-mcp` Client Name |
| :--- | :--- | :--- |
| Antigravity | `%USERPROFILE%\.gemini\antigravity\mcp_config.json` (or IDE MCP settings) | `antigravity` |
| Claude Desktop | `%APPDATA%\Claude\claude_desktop_config.json` | `claude-desktop` |
| Claude Code | Repo `.mcp.json` or `~/.claude.json` | `claude-code` |
| Cursor | `%USERPROFILE%\.cursor\mcp.json` or project `.cursor\mcp.json` | `cursor` |
| Codex | `%USERPROFILE%\.codex\config.toml` | `codex` |
| VS Code | Project `.vscode\mcp.json` | `vscode` |
| Gemini CLI | `%USERPROFILE%\.gemini\settings.json` | `gemini-cli` |

> **Ready-to-edit JSON templates:** `integrations/templates/{claude-desktop,antigravity,cursor}-mcp.json`
> **Full tool & switch contract:** `docs/MCP_REFERENCE.md`
