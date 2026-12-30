# WHIXPI AI Integrations (`stdio` MCP + Agent Skill + Quick Setup Prompts)

This directory contains ready-to-use templates and prompts for connecting **WHIXPI** (`whixpi.exe mcp`, strictly `stdio` JSON-RPC 2.0, **zero listening ports**, **zero telemetry**) to AI coding assistants and second-brain workflows.

## Contents

| Path | Purpose |
| :--- | :--- |
| `skill/SKILL.md` | Canonical single-source-of-truth (SSOT) `agentskills.io`-compatible skill embedded directly into `crates/whixpi-cli/src/setup_ai.rs` via `include_str!` (17 MCP tools, 6 switches, CLI reference, DMM `schema 1.0` invariants, second-brain query pattern). |
| `templates/claude-desktop-mcp.json` | Ready-to-edit MCP config snippet for Claude Desktop (also compatible with Claude Code, Gemini CLI, and generic `mcpServers` clients). |
| `templates/antigravity-mcp.json` | Ready-to-edit MCP config snippet for Google Antigravity. |
| `templates/cursor-mcp.json` | Ready-to-edit MCP config snippet for Cursor. |
| `prompts/QUICK_SETUP_PROMPT_TR.md` | One-shot Turkish copy-paste prompt for safe MCP + Skill + second-brain onboarding. |
| `prompts/QUICK_SETUP_PROMPT_EN.md` | One-shot English copy-paste prompt for safe MCP + Skill + second-brain onboarding. |

## Fastest Way: Generate Exact Paths Automatically

Instead of editing placeholder paths manually, ask `whixpi.exe` to print your client config with the real executable path:

```powershell
# Print MCP config (supported: antigravity | claude-desktop | claude-code | cursor | codex | vscode | gemini-cli | generic)
.\whixpi.exe setup-ai --print-mcp antigravity
.\whixpi.exe setup-ai --print-mcp claude-desktop
.\whixpi.exe setup-ai --print-mcp claude-code
.\whixpi.exe setup-ai --print-mcp cursor
.\whixpi.exe setup-ai --print-mcp codex
.\whixpi.exe setup-ai --print-mcp vscode
.\whixpi.exe setup-ai --print-mcp gemini-cli
.\whixpi.exe setup-ai --print-mcp generic

# Export embedded SKILL.md (UTF-8 without BOM)
.\whixpi.exe setup-ai --export-skill .agents\skills\whixpi

# Print built-in one-shot setup prompt (tr or en)
.\whixpi.exe setup-ai --print-prompt tr
.\whixpi.exe setup-ai --print-prompt en
```

### Inline Snippets for Claude Code, Codex, VS Code & Gemini CLI

**Claude Code (CLI or `.mcp.json`):**

```powershell
claude mcp add whixpi -- "C:\Path\To\WHIXPI\whixpi.exe" mcp
```

Or use the `.mcp.json` (`mcpServers`) JSON emitted by `.\whixpi.exe setup-ai --print-mcp claude-code` (same schema as `templates/claude-desktop-mcp.json`).

**Gemini CLI (`%USERPROFILE%\.gemini\settings.json`):**

Use the standard `mcpServers` JSON emitted by `.\whixpi.exe setup-ai --print-mcp gemini-cli`.

**Codex (`~/.codex/config.toml`):**

```toml
[mcp_servers.whixpi]
command = "C:\\Path\\To\\WHIXPI\\whixpi.exe"
args = ["mcp"]
```

**VS Code (`.vscode/mcp.json`):**

```json
{
  "servers": {
    "whixpi": {
      "type": "stdio",
      "command": "C:\\Path\\To\\WHIXPI\\whixpi.exe",
      "args": ["mcp"]
    }
  }
}
```

## Security Model Reminder (`security.toml`)

1. WHIXPI ships with **`mcp_enabled = false`** (all 17 tools fail closed with exit code `3`).
2. Only **you** (manually editing `security.toml` or via the Desktop GUI `MCP Bridge` view) can enable `mcp_enabled`, configure `allowed_roots`, and flip the 6 granular switches.
3. WHIXPI reloads `security.toml` from disk on **every** `tools/call` request.
4. AI tools can **never** mutate `security.toml`, `mcp_*`, `allowed_roots`, `log_redaction`, `allow_unverified_local_models`, `models_dir`, `output_dir_override`, `hf_endpoint_override`, or `check_updates_on_start`.

For the complete protocol and tool schema contract, see [`../docs/MCP_REFERENCE.md`](../docs/MCP_REFERENCE.md).
