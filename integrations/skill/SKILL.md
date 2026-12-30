---
name: whixpi
description: Local, zero-telemetry Turkish/English media transcription, word-level forced alignment, subtitle export, and DMM schema 1.0 querying via the whixpi CLI or stdio MCP server. Use when transcribing videos/films/music/podcasts, searching *_veri_timing.json files, applying word edits and re-exporting subtitles, or extracting timestamped Markdown notes for a second brain.
license: MIT
---

# WHIXPI Agent Skill

WHIXPI is a single local pure-Rust engine (`whixpi.exe`) exposed through three zero-port surfaces:
- **Desktop GUI** (Tauri v2 + Svelte 5) via `stdio` JSON Lines (`whixpi serve-ipc`)
- **CLI** (`whixpi`) with deterministic exit codes and `--json` / `--jsonl` / `--summary-only`
- **MCP Server** (`whixpi mcp`) over `stdio` JSON-RPC 2.0 (protocol `2025-03-26`, **0 listening ports**, `1 MiB` bounded line framing)

## 4 Content Modes
All four built-in modes default to `subtitle_max_cpl: 42` and `subtitle_max_lines: 2` (overrideable per run via `timing_overrides`).
- `video`: YouTube/tutorials (`vad_threshold: 0.45`, `base_char_limit: 75`, `sentence_bridge_ms: 100`, `word_bridge_ms: 50`, Netflix-compatible 42 CPL / 2 lines / 17 CPS / 833-7000 ms / 84 ms gap; default outputs: DMM package, sentence SRT, word SRT, plain TXT).
- `film`: Cinema/TV (5.1 center-channel priority `prefer_center_channel_5_1: true`, colloquial preserve, whisper-friendly `vad_threshold: 0.40`, `base_char_limit: 84`, `sentence_bridge_ms: 80`, `word_bridge_ms: 40`, Netflix TR TTSG: 42 CPL, 2 lines, 17 CPS, 833-7000 ms, 84 ms gap).
- `music`: Songs (`vad_threshold: 0.25`, vocal separation preset enabled, colloquial preserve, `keep_singing_fragments: true`, `base_char_limit: 84`, 42 CPL, 2 lines, 20 CPS, 500-8000 ms, 40 ms gap; SRT/LRC/ASS karaoke).
- `podcast`: Long talks/lectures (`vad_threshold: 0.50`, `min_silence_ms: 450`, `min_speech_ms: 180`, `base_char_limit: 75`, `sentence_bridge_ms: 120`, 42 CPL / 2 lines / 17 CPS / 833-7000 ms / 84 ms gap; context-friendly Markdown & TXT).

## CLI Quick Reference
- `whixpi doctor --json` — check hardware, VRAM, FFmpeg source, model integrity, portable mode, and security switch summary.
- `whixpi probe <media> --json` — inspect container, codec, sample rate, duration, and channels.
- `whixpi transcribe <media> [--mode <video|film|music|podcast>] [--lang <tr|en|auto>] [--model <id>] [--bridge-ms <ms>] [--word-bridge-ms <ms>] [--base-limit <n>] [--max-lines <n>] [--max-words <n>] [--formats <...>] [--out-dir <dir>] [--glossary <file>] [--json | --jsonl] [--summary-only]`
- `whixpi query <timing_json> [--search <term>] [--low-confidence <0..1>] [--range <start:end>] [--limit <n>] [--json]`
- `whixpi reexport <timing_json> --edits <edits_json> --formats <...> [--out-dir <dir>] [--json]`
- `whixpi models list [--json] | verify <id> [--json] | download <id> [--accept-license <id>] [--json] | remove <id> [--json]`
- `whixpi config get [key] [--json] | set <key> <value> [--json]` (never modifies `security.toml`)
- `whixpi schema --json` — print DMM `schema 1.0`, mode presets, output formats, and exit codes.
- `whixpi setup-ai --print-mcp <antigravity|claude-desktop|claude-code|cursor|codex|vscode|gemini-cli|generic>`
  - For `claude-code`, `--print-mcp claude-code` emits pure `.mcp.json` (`mcpServers`) JSON; CLI alternative: `claude mcp add whixpi -- "<exe_path>" mcp`.
- `whixpi setup-ai --export-skill <path>` / `whixpi setup-ai --print-prompt <tr|en>`

Exit codes: `0` OK, `2` input/config/format, `3` security/permission/root/signature, `4` model/license/resource/busy, `5` runtime/io/decode/export, `130` cancelled.

## MCP 6-Switch Permission Model (`security.toml`)
MCP runs strictly over `stdio` (zero network ports) and reloads `security.toml` on every `tools/call`.
Master switch **`mcp_enabled`** (Switch 0) defaults to **`false`** (blocks all 17 tools with exit code `3`).
`mcp_allow_read` and `mcp_allow_transcribe` default to `true` once `mcp_enabled = true`; switches 3–6b default to `false`.

| Switch | `security.toml` Key | `McpPermission` | Tools (17 total) |
| :---: | :--- | :--- | :--- |
| 1 | `mcp_allow_read` | `Read` | `whixpi_status`, `whixpi_doctor`, `whixpi_probe_media`, `whixpi_models_list`, `whixpi_schema`, `whixpi_query_transcript`, `whixpi_diagnostic_summary` (7) |
| 2 | `mcp_allow_transcribe` | `Transcribe` | `whixpi_transcribe`, `whixpi_reexport` (2) |
| 3 | `mcp_allow_config_glossary` | `ConfigGlossary` | `whixpi_config_get`, `whixpi_config_set` (2) |
| 4 | `mcp_allow_model_manage` | `ModelManage` | `whixpi_models_download`, `whixpi_models_verify`, `whixpi_models_remove` (3) |
| 5 | `mcp_allow_batch_queue` | `BatchQueue` | `whixpi_batch_transcribe` — 1–25 files sequentially inside `allowed_roots`, per-item failure isolation & redacted paths (no pause/resume) (1) |
| 6a | `mcp_allow_update_check` | `UpdateCheck` | `whixpi_update_check` — manual signed-only policy & official release URL, no background check (1) |
| 6b | `mcp_allow_update_apply` | `UpdateApply` | `whixpi_update_apply` — rejects unsigned or unpinned updates, `<= 256 MiB` (1) |

### Full 17-Tool Parameter Reference
- **Read (`AllowedRootsGuard` on file inputs):**
  - `whixpi_status()` — version, VRAM summary, portable mode, `listening_ports: 0`, `telemetry: "disabled"`.
  - `whixpi_doctor()` — hardware, masked `ffmpeg_source`, models, privacy-safe security switch summary.
  - `whixpi_probe_media(path)` — container, codec, sample rate, channels.
  - `whixpi_models_list()` — catalog models, license badges, install and SHA-256 verification status.
  - `whixpi_schema()` — DMM `1.0`, modes, formats, exit codes.
  - `whixpi_query_transcript(timing_path, search?, low_confidence?, range?, limit?)` — Turkish-aware search, confidence filter, `start:end` slice (default `limit: 200`).
  - `whixpi_diagnostic_summary()` — double-redacted troubleshooting bundle.
- **Transcribe (`AllowedRootsGuard` on input + output; `allow_env_override = false`):**
  - `whixpi_transcribe(input_path, output_dir?, mode?, language?, model_id?, formats?, timing_overrides?)`
  - `whixpi_reexport(timing_path, edits, output_dir?, formats?)` — 1-based `WordEdit[]` (`word_id` integer >= 1, `new_word` string, optional `new_start`/`new_end` numbers in seconds).
    - Example `edits`: `[{"word_id": 1, "new_word": "Örnek", "new_start": 0.42, "new_end": 0.85}]`
- **ConfigGlossary (paths masked as `<configured_path>` on read):**
  - `whixpi_config_get(key?)`
  - `whixpi_config_set(key, value)` — non-security preferences and glossary only.
- **ModelManage:**
  - `whixpi_models_download(model_id, accept_license_id?)` — commit-SHA + SHA-256 pinned download; yellow-badge licenses require `accept_license_id`.
  - `whixpi_models_verify(model_id)`
  - `whixpi_models_remove(model_id)`
- **BatchQueue (`AllowedRootsGuard` on every input + output):**
  - `whixpi_batch_transcribe(input_paths[1..=25], output_dir?, mode?, language?, model_id?, formats?, timing_overrides?)`
- **UpdateCheck / UpdateApply:**
  - `whixpi_update_check()` — manual signed-only policy, `pubkey_pinned`, `allow_downgrades: false`, and official GitHub Releases URL (`https://github.com/orcnt/WHIXPI/releases/`).
  - `whixpi_update_apply(payload_path, signature_text)` — `AllowedRootsGuard`, Minisign/Ed25519 against pinned release key.

### Privilege-Escalation Lock
MCP can **never** mutate `security.toml`, `security_version`, `mcp_*`, `allowed_roots`, `log_redaction`, `allow_unverified_local_models`, `models_dir`, `output_dir_override`, `hf_endpoint_override`, or `check_updates_on_start`.

## DMM Schema 1.0 Invariants
- `*_veri_timing.json` and `*_veri_words.csv` are UTF-8 without BOM, strict JSON (no `NaN`/`Infinity`).
- `sentences[].id` and `words[].id` are 1-based sequential integers.
- Never fabricate missing `start`/`end` timestamps; inspect `timing_status` and `validation.untimed_words`.
- `processing.ffmpeg_executable` only contains `"bundled"`, `"system_path"`, or `"symphonia_native"`.
- Turkish ordinal guard protects forms like `"3. videosu"` and `"1. bölümde"` from splitting sentences.
- Multi-word glossary/ITN normalization preserves monotonic word timestamps and no embedded spaces inside `WordRecord.word`.

## Second-Brain Pattern (Context Protection)
1. Transcribe with `--summary-only` (CLI) or `whixpi_transcribe` (MCP) so raw transcript text does not flood context.
2. Query multi-hour recordings incrementally using `whixpi_query_transcript` (`search`, `low_confidence`, `range`, `limit`) instead of reading full `*_veri_timing.json` files.
3. Produce concise Markdown notes anchored to `[HH:MM:SS]` timestamps and cite the source `*_veri_timing.json` path (never fabricate timestamps or quotes).
4. Review low-confidence words first (`low_confidence: 0.7`), collect user-approved fixes, and apply them atomically with `whixpi_reexport`.
