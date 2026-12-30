import type { McpClientId, UiLanguage } from './types';

export function buildClientSnippet(client: McpClientId, exePath: string): string {
  if (client === 'vscode') {
    return JSON.stringify(
      {
        servers: {
          whixpi: {
            type: 'stdio',
            command: exePath,
            args: ['mcp']
          }
        }
      },
      null,
      2
    );
  }
  if (client === 'codex') {
    const escaped = exePath.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
    return `[mcp_servers.whixpi]\ncommand = "${escaped}"\nargs = ["mcp"]\n`;
  }
  const mcpJson = JSON.stringify(
    {
      mcpServers: {
        whixpi: {
          command: exePath,
          args: ['mcp']
        }
      }
    },
    null,
    2
  );
  if (client === 'claude-code') {
    return `# CLI\nclaude mcp add whixpi -- "${exePath}" mcp\n\n# .mcp.json\n${mcpJson}`;
  }
  // Standard mcpServers JSON: antigravity, claude-desktop, cursor, gemini-cli, generic
  return mcpJson;
}

export function buildSetupPrompt(lang: UiLanguage, client: McpClientId, snippet: string): string {
  if (lang === 'tr') {
    return [
      `WHIXPI yerel, sıfır-telemetrili transkripsiyon ve altyazı motorunu bu ortama (${client}) ve 2. beyin / not iş akışıma güvenli biçimde bağlamak istiyorum.`,
      '',
      'Lütfen şu adımları sırayla uygula:',
      '',
      '1. DURUM VE DONANIM KONTROLÜ',
      '   - `whixpi --version` ve `whixpi doctor --json` komutlarını çalıştır.',
      '   - Sürüm, taşınabilir mod (`portable_mode`), donanım/VRAM, FFmpeg kaynağı (`bundled` / `system_path` / `symphonia_native`), model kurulum/SHA-256 doğrulama durumu ve güvenlik şalterlerini (`mcp_enabled` + 6 anahtar) kısa bir tabloyla özetle.',
      '',
      '2. ONAY ALMADAN HİÇBİR AYAR DOSYASINA YAZMA',
      `   - Hedef istemci: \`${client}\` (desteklenenler: \`antigravity\`, \`claude-desktop\`, \`claude-code\`, \`cursor\`, \`codex\`, \`vscode\`, \`gemini-cli\`, \`generic\`).`,
      '   - Açık onayımı almadan hiçbir yapılandırma dosyasına yazma. Onayımdan sonra aşağıdaki `stdio` yapılandırmasını (sıfır ağ portu) ekle:',
      '```',
      snippet,
      '```',
      '',
      '3. BECERİ (SKILL) VE 2. BEYİN BAĞLAM KORUMA',
      '   - `whixpi setup-ai --export-skill <skills-klasoru>` ile `agentskills.io` uyumlu `SKILL.md` dosyasını dışa aktar (UTF-8, BOM\'suz).',
      '   - Uzun kayıtları bağlama tümüyle YÜKLEME; CLI\'da `--summary-only`, MCP\'de `whixpi_transcribe` özetini kullan.',
      '   - İçerik ararken `whixpi_query_transcript` (veya `whixpi query`) ile `search`, `low_confidence`, `range` ve `limit` filtrelerini kullan.',
      '   - Notları `[HH:MM:SS]` zaman damgalı ve `*_veri_timing.json` kaynak atfıyla kaydet; eksik zaman damgasını asla uydurma.',
      '   - Düşük güvenli kelimeleri (`low_confidence: 0.7`) onaylandıktan sonra `whixpi_reexport` ile toplu güncelle.',
      '',
      '4. KESİN GÜVENLİK SINIRI VE SARI LİSANS ONAYI',
      '   - `security.toml`, `mcp_enabled`, `allowed_roots` veya 6 yetki anahtarını ASLA değiştirmeye çalışma; bunları yalnız ben elle veya masaüstü arayüzünden açacağım.',
      '   - Eksik model varsa indirmeden önce lisans rozetini (Yeşil/Sarı) bildir; Sarı lisanslı modelde açık onayım olmadan `--accept-license` kullanma.',
      '',
      '5. KURULUM SONRASI DOĞRULAMA',
      '   - Bağlantı yeniden yüklendikten sonra MCP `initialize` ve `tools/list` çıktısında **17 aracın** göründüğünü doğrula.',
      '   - `mcp_enabled = true` ise `whixpi_status` çağrısıyla `listening_ports: 0` ve `telemetry: "disabled"` değerlerini teyit et.'
    ].join('\n');
  }
  return [
    `I want to safely connect the local, zero-telemetry WHIXPI transcription and subtitle engine to this environment (${client}) and my second-brain / note-taking workflow.`,
    '',
    'Please follow these steps in order:',
    '',
    '1. HEALTH & ENVIRONMENT CHECK',
    '   - Run `whixpi --version` and `whixpi doctor --json`.',
    '   - Summarize version, portable mode (`portable_mode`), hardware/VRAM, FFmpeg source (`bundled` / `system_path` / `symphonia_native`), installed models & SHA-256 verification status, and security switch summary (`mcp_enabled` + 6 switches) in a concise table.',
    '',
    '2. ASK BEFORE WRITING ANY CONFIG FILE',
    `   - Target client: \`${client}\` (supported: \`antigravity\`, \`claude-desktop\`, \`claude-code\`, \`cursor\`, \`codex\`, \`vscode\`, \`gemini-cli\`, \`generic\`).`,
    '   - Wait for my explicit approval before modifying any config file. After approval, configure the following strictly `stdio` entry (zero listening ports):',
    '```',
    snippet,
    '```',
    '',
    '3. SKILL EXPORT & SECOND-BRAIN CONTEXT PROTECTION',
    '   - Export the `agentskills.io`-compatible `SKILL.md` (UTF-8 without BOM) with `whixpi setup-ai --export-skill <skills-dir>`.',
    '   - Do NOT dump full multi-hour transcripts into context; use `--summary-only` (CLI) or `whixpi_transcribe` summary (MCP).',
    '   - Query incrementally via `whixpi_query_transcript` (or `whixpi query`) using `search`, `low_confidence`, `range`, and `limit`.',
    '   - Anchor Markdown notes to `[HH:MM:SS]` timestamps citing the source `*_veri_timing.json`; never fabricate missing timestamps.',
    '   - Review low-confidence words (`low_confidence: 0.7`) and apply user-approved corrections atomically with `whixpi_reexport`.',
    '',
    '4. HARD SECURITY BOUNDARY & YELLOW-LICENSE APPROVAL',
    '   - Do NOT attempt to modify `security.toml`, `mcp_enabled`, `allowed_roots`, or any of the 6 permission switches; only I enable those manually or via the Desktop GUI.',
    '   - Report a model license badge (Green/Yellow) before downloading; never pass `--accept-license` for a Yellow-badge model without my explicit approval.',
    '',
    '5. POST-SETUP VERIFICATION',
    '   - Once reloaded, verify MCP `initialize` and `tools/list` expose **17 tools**.',
    '   - If `mcp_enabled = true`, call `whixpi_status` and confirm `listening_ports: 0` and `telemetry: "disabled"`.'
  ].join('\n');
}

export function buildSkillMarkdown(): string {
  return `---
name: whixpi
description: Local, zero-telemetry Turkish/English media transcription, word-level forced alignment, subtitle export, and DMM schema 1.0 querying via the whixpi CLI or stdio MCP server. Use when transcribing videos/films/music/podcasts, searching *_veri_timing.json files, applying word edits and re-exporting subtitles, or extracting timestamped Markdown notes for a second brain.
license: MIT
---

# WHIXPI Agent Skill

WHIXPI is a single local pure-Rust engine (\`whixpi.exe\`) exposed through three zero-port surfaces:
- **Desktop GUI** (Tauri v2 + Svelte 5) via \`stdio\` JSON Lines (\`whixpi serve-ipc\`)
- **CLI** (\`whixpi\`) with deterministic exit codes and \`--json\` / \`--jsonl\` / \`--summary-only\`
- **MCP Server** (\`whixpi mcp\`) over \`stdio\` JSON-RPC 2.0 (protocol \`2025-03-26\`, **0 listening ports**, \`1 MiB\` bounded line framing)

## 4 Content Modes
- \`video\`: YouTube/tutorials (balanced VAD, default outputs: DMM package, sentence SRT, word SRT, plain TXT; Netflix TR 42 CPL, 2 lines, 17 CPS, 833-7000 ms, 84 ms gap).
- \`film\`: Cinema/TV (5.1 center-channel protection, whisper-friendly VAD, Netflix TR TTSG).
- \`music\`: Songs (lower VAD threshold, vocal separation ready, faster CPS, SRT/LRC/ASS karaoke).
- \`podcast\`: Long talks/lectures (stricter VAD, context-friendly Markdown & TXT).

## CLI Quick Reference
- \`whixpi doctor --json\` — check hardware, VRAM, FFmpeg source, model integrity, portable mode, and security switch summary.
- \`whixpi probe <media> --json\` — inspect container, codec, sample rate, duration, and channels.
- \`whixpi transcribe <media> [--mode <video|film|music|podcast>] [--lang <tr|en|auto>] [--model <id>] [--bridge-ms <ms>] [--word-bridge-ms <ms>] [--base-limit <n>] [--max-lines <n>] [--max-words <n>] [--formats <...>] [--out-dir <dir>] [--glossary <file>] [--json | --jsonl] [--summary-only]\`
- \`whixpi query <timing_json> [--search <term>] [--low-confidence <0..1>] [--range <start:end>] [--limit <n>] [--json]\`
- \`whixpi reexport <timing_json> --edits <edits_json> --formats <...> [--out-dir <dir>] [--json]\`
- \`whixpi models list [--json] | verify <id> [--json] | download <id> [--accept-license <id>] [--json] | remove <id> [--json]\`
- \`whixpi config get [key] [--json] | set <key> <value> [--json]\` (never modifies \`security.toml\`)
- \`whixpi schema --json\` — print DMM \`schema 1.0\`, mode presets, output formats, and exit codes.
- \`whixpi setup-ai --print-mcp <antigravity|claude-desktop|claude-code|cursor|codex|vscode|gemini-cli|generic>\`
- \`whixpi setup-ai --export-skill <path>\` / \`whixpi setup-ai --print-prompt <tr|en>\`

Exit codes: \`0\` OK, \`2\` input/config/format, \`3\` security/permission/root/signature, \`4\` model/license/resource/busy, \`5\` runtime/io/decode/export, \`130\` cancelled.

## MCP 6-Switch Permission Model (\`security.toml\`)
MCP runs strictly over \`stdio\` (zero network ports) and reloads \`security.toml\` on every \`tools/call\`.
Master switch **\`mcp_enabled\`** (Switch 0) defaults to **\`false\`** (blocks all 17 tools with exit code \`3\`).
\`mcp_allow_read\` and \`mcp_allow_transcribe\` default to \`true\` once \`mcp_enabled = true\`; switches 3–6b default to \`false\`.

| Switch | \`security.toml\` Key | \`McpPermission\` | Tools (17 total) |
| :---: | :--- | :--- | :--- |
| 1 | \`mcp_allow_read\` | \`Read\` | \`whixpi_status\`, \`whixpi_doctor\`, \`whixpi_probe_media\`, \`whixpi_models_list\`, \`whixpi_schema\`, \`whixpi_query_transcript\`, \`whixpi_diagnostic_summary\` (7) |
| 2 | \`mcp_allow_transcribe\` | \`Transcribe\` | \`whixpi_transcribe\`, \`whixpi_reexport\` (2) |
| 3 | \`mcp_allow_config_glossary\` | \`ConfigGlossary\` | \`whixpi_config_get\`, \`whixpi_config_set\` (2) |
| 4 | \`mcp_allow_model_manage\` | \`ModelManage\` | \`whixpi_models_download\`, \`whixpi_models_verify\`, \`whixpi_models_remove\` (3) |
| 5 | \`mcp_allow_batch_queue\` | \`BatchQueue\` | \`whixpi_batch_transcribe\` — 1–25 files inside \`allowed_roots\`, partial failure isolation & redacted paths (1) |
| 6a | \`mcp_allow_update_check\` | \`UpdateCheck\` | \`whixpi_update_check\` (1) |
| 6b | \`mcp_allow_update_apply\` | \`UpdateApply\` | \`whixpi_update_apply\` — rejects unsigned or unpinned updates, \`<= 256 MiB\` (1) |

### Full 17-Tool Parameter Reference
- **Read (\`AllowedRootsGuard\` on file inputs):**
  - \`whixpi_status()\` — version, VRAM summary, portable mode, \`listening_ports: 0\`, \`telemetry: "disabled"\`.
  - \`whixpi_doctor()\` — hardware, masked \`ffmpeg_source\`, models, privacy-safe security switch summary.
  - \`whixpi_probe_media(path)\` — container, codec, sample rate, channels.
  - \`whixpi_models_list()\` — catalog models, license badges, install and SHA-256 verification status.
  - \`whixpi_schema()\` — DMM \`1.0\`, modes, formats, exit codes.
  - \`whixpi_query_transcript(timing_path, search?, low_confidence?, range?, limit?)\` — Turkish-aware search, confidence filter, \`start:end\` slice (default \`limit: 200\`).
  - \`whixpi_diagnostic_summary()\` — double-redacted troubleshooting bundle.
- **Transcribe (\`AllowedRootsGuard\` on input + output; \`allow_env_override = false\`):**
  - \`whixpi_transcribe(input_path, output_dir?, mode?, language?, model_id?, formats?, timing_overrides?)\`
  - \`whixpi_reexport(timing_path, edits, output_dir?, formats?)\` — 1-based \`WordEdit[]\`, example:
    \`\`\`json
    {
      "timing_path": "D:\\\\Videos\\\\clip_veri_timing.json",
      "edits": [{ "word_id": 1, "new_word": "Örnek", "new_start": 0.42, "new_end": 0.85 }],
      "formats": ["dmm_package", "sentence_srt", "vtt"]
    }
    \`\`\`
- **ConfigGlossary (paths masked as \`<configured_path>\` on read):**
  - \`whixpi_config_get(key?)\`
  - \`whixpi_config_set(key, value)\` — non-security preferences and glossary only.
- **ModelManage:**
  - \`whixpi_models_download(model_id, accept_license_id?)\` — commit-SHA + SHA-256 pinned download; yellow-badge licenses require \`accept_license_id\`.
  - \`whixpi_models_verify(model_id)\`
  - \`whixpi_models_remove(model_id)\`
- **BatchQueue (\`AllowedRootsGuard\` on every input + output):**
  - \`whixpi_batch_transcribe(input_paths[1..=25], output_dir?, mode?, language?, model_id?, formats?, timing_overrides?)\`
- **UpdateCheck / UpdateApply:**
  - \`whixpi_update_check()\` — manual signed-only policy and official GitHub Releases URL.
  - \`whixpi_update_apply(payload_path, signature_text)\` — \`AllowedRootsGuard\`, Minisign/Ed25519 against pinned release key.

### Privilege-Escalation Lock
MCP can **never** mutate \`security.toml\`, \`security_version\`, \`mcp_*\`, \`allowed_roots\`, \`log_redaction\`, \`allow_unverified_local_models\`, \`models_dir\`, \`output_dir_override\`, \`hf_endpoint_override\`, or \`check_updates_on_start\`.

## DMM Schema 1.0 Invariants
- \`*_veri_timing.json\` and \`*_veri_words.csv\` are UTF-8 without BOM, strict JSON (no \`NaN\`/\`Infinity\`).
- \`sentences[].id\` and \`words[].id\` are 1-based sequential integers.
- Never fabricate missing \`start\`/\`end\` timestamps; inspect \`timing_status\` and \`validation.untimed_words\`.
- \`processing.ffmpeg_executable\` only contains \`"bundled"\`, \`"system_path"\`, or \`"symphonia_native"\`.
- Turkish ordinal guard protects forms like \`"3. videosu"\` and \`"1. bölümde"\` from splitting sentences.
- Multi-word glossary/ITN normalization preserves monotonic word timestamps and no embedded spaces inside \`WordRecord.word\`.

## Second-Brain Pattern (Context Protection)
1. Transcribe with \`--summary-only\` (CLI) or \`whixpi_transcribe\` (MCP) so raw transcript text does not flood context.
2. Query multi-hour recordings incrementally using \`whixpi_query_transcript\` (\`search\`, \`low_confidence\`, \`range\`, \`limit\`) instead of reading full \`*_veri_timing.json\` files.
3. Produce concise Markdown notes anchored to \`[HH:MM:SS]\` timestamps and cite the source \`*_veri_timing.json\` path (never fabricate timestamps or quotes).
4. Review low-confidence words first (\`low_confidence: 0.7\`), collect user-approved fixes, and apply them atomically with \`whixpi_reexport\`.
`;
}
