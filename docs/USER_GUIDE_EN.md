# WHIXPI User Guide (English)

**WHIXPI** is a 100% local, **zero-telemetry**, **zero-listening-port** Turkish & English transcription, 20 ms word-level forced alignment, and subtitle studio written in pure Rust.

Whether you drag and drop files in the desktop app, automate workflows through the CLI (`whixpi`), or connect an AI assistant via the 6-switch `stdio` MCP bridge (`whixpi mcp`), all three doors run on the exact same Rust engine.

---

## 1. At a Glance (`v1.0.0`)

| Capability | Result (`v1.0.0`) |
| :--- | :--- |
| **Distribution & binary size** | **`13.77 MiB`** Windows Setup (`WHIXPI_1.0.0_x64-setup.exe`) · **`19.58 MiB`** Portable ZIP (`WHIXPI-v1.0.0-windows-x64-portable.zip`; `whixpi.exe` `14.29 MiB` + `whixpi-desktop.exe` `21.57 MiB` + MIT `onnxruntime.dll v1.31.1` `16.45 MiB`, zero embedded weights) |
| **CPU speed (`0 MiB` GPU VRAM)** | 120 s bilingual TR+EN audio in **`14.36 s`** (**`RTF 0.12`** — `8.4×` real-time) |
| **GPU+CPU speed (`Bitig` + `OmniASR`)** | 18.5 min real video in **`108.3 s`** (**`10.27×`** real-time, peak `ΔVRAM +2.13 GB`, `100%` released `+5 s` after exit) |
| **Silence control** | 10 s digital silence → **`0` words · `0` warnings** (`bitig` + Silero VAD also **`0`** words) |
| **Privacy & network surface** | **0 telemetry**, **0 WHIXPI listening ports** (`stdio`; see `PRIVACY.md`) |
| **Content Modes** | **4 modes:** Video/YouTube, Film/Series, Music/Song, Podcast/Lecture |
| **Export formats** | **11 output formats** (up to **13 files**, all UTF-8 without BOM) |
| **License** | Source code is 100% **MIT**; AI models are downloaded separately (5/6 pinned with live `SHA-256`; `demucs-v4-mit` fail-closed) |

> **Offline-first guarantee:** Once your chosen models are downloaded, WHIXPI operates 100% offline with zero background network calls.

---

## 2. Installation & First Check

### 2.1 Standard vs. Portable Mode

1. **Windows Setup (`WHIXPI_1.0.0_x64-setup.exe`, `13.77 MiB`):** Turkish/English wizard with selectable install folder (default `%LOCALAPPDATA%\WHIXPI`, no admin rights needed). Models, settings, and logs live in `%LOCALAPPDATA%\whixpi\WHIXPI\data\` (**Models → Open Model Folder**); uninstall cleanly via Windows *Installed Apps*.
2. **Portable Mode (`WHIXPI-v1.0.0-windows-x64-portable.zip`, `19.58 MiB`):** With `portable.flag` beside the app, all settings, models, and logs live inside `<folder>\data\`, and the sidebar shows **Portable mode**. To uninstall, simply delete the folder. Both official Windows distributions bundle the SHA-256-verified official Microsoft MIT **`onnxruntime.dll v1.31.1`** (never embedded in the source repo).
3. **One-click source build:** Double-click **`build.bat`** in the repo root or run `.\build.ps1 -Target portable` (`setup` / `all`) in PowerShell to build clean packages yourself.

> **Audio decoding & ONNX Runtime note:** Standard audio files decode directly in pure Rust via `symphonia`. For video containers (`.mp4`, `.mkv`, `.mov`, etc.), keep `ffmpeg` in an app-adjacent `bin/` directory or on your `PATH`. The CPU ONNX pipeline loads `onnxruntime.dll` dynamically from the trusted app/models directory (`ORT_DYLIB_PATH` is ignored in MCP mode) with ONNX Runtime telemetry explicitly disabled (`with_telemetry(false)`).

### 2.2 Verify Your Environment

```powershell
whixpi doctor
# Machine-readable output (includes OS, VRAM, FFmpeg source, runtimes, models, MCP policy):
whixpi doctor --json
```

### 2.3 The 5 Desktop Tabs & Delayed Info Tooltips

1. **Transcribe:** Content Mode, language (`TR`/`EN`/`Auto`), **Speech Model** selector (`Auto / QiTV / Bitig / Nizarcan`), collapsible Advanced Timing, drag-and-drop queue, output formats, and custom glossary.
2. **Preview:** **Click-to-listen audio player**, live active-word highlight, language-aware search, **Bulk Find & Replace (+ Add to Custom Glossary)**, `< 0.50` low-confidence filter, `_veri.json`/`_veri_timing.json` support, keyboard-friendly inline editing, and one-click re-export.
3. **Models:** Side-by-side **Standard Starter Pack** (CPU) and **High-Accuracy Pack** (GPU + official `whisper.cpp` installer), live `% / MB` download progress, `Open Model Folder`, `SHA-256` verification, and removal.
4. **AI Bridge (MCP):** Master switch, 6 independent permission switches, Allowed Roots, and the 8-client easy/manual setup center.
5. **Settings & Privacy:** Language (`TR`/`EN`), theme (`Dark`/softened `Light`/`System`), history policy, Custom Glossary, log level, and Clean Diagnostic Bundle.

> **Tip — Delayed Info Tooltips:** Hover over (or focus with `Tab`) any control for ~`0.7 s` (`~700 ms`) to open an orange-bordered tooltip explaining what it does in plain English (or Turkish).

---

## 3. Model Manager, Dual Starter Packs & License Badges

WHIXPI's source code is **MIT**-licensed and embeds **zero** AI model weights.

### 3.1 Dual Starter Packs (Standard CPU + High-Accuracy GPU)

- **Standard Starter Pack (Fast · Any PC):** One click downloads the **3 Green CPU-only models** (`silero-vad-v6.2`, `qitv-asr-tr-parakeet`, `omniasr-ctc-300m-int8` — **`~999 MB`** total, **`0 MiB` VRAM**).
- **High-Accuracy Pack (Best Turkish · GPU Recommended):** One click downloads `silero-vad-v6.2`, `bitig-large-v1.0-q5_0` (`1.01 GB`), `omniasr-ctc-300m-int8`, and the pinned official `ggml-org/whisper.cpp b5907` runtime (`CUDA 12.4` `~701 MB` when an NVIDIA GPU is detected, or pure-MIT CPU `~8.7 MB` otherwise) with `SHA-256` verification. *(Engine install is human-GUI-only and never exposed to MCP.)*
- Every card shows a live **`% / MB` progress bar** and runs constant-time **`SHA-256`** verification before activation. Switch models anytime via **Transcribe → Speech Model** (`Auto (Best Installed)` or any installed ASR model).

### 3.2 Guardrails & Green / Yellow Badges

- **Zero-pickle policy:** Only passive tensor/text files (`.onnx`, `.gguf`, `.safetensors`, `.json`, `.txt`) are allowed; executable `.pt`, `.pth`, `.pkl`, `.ckpt` files are rejected.
- **Immutable pinning:** Downloads use HTTPS from allowlisted hosts with **40-character Git commit SHAs**, streamed to `.part` files and verified against exact byte count and `SHA-256`.
- **Green Badge (Open):** `MIT`, `Apache-2.0`, `CC-BY-4.0`.
- **Yellow Badge (Consent Required):** Requires explicit confirmation in the accessible modal (`Escape` + focus trap) or `--accept-license <id>` in the CLI.

### 3.3 Built-in Model Catalog (`v1.0.0` — 6 Models)

Full attribution details: [`../MODEL_LICENSES.md`](../MODEL_LICENSES.md).

| Model ID | Role | Badge & License | Size | Min. VRAM | Status (`v1.0.0`) |
| :--- | :--- | :---: | ---: | :---: | :--- |
| `silero-vad-v6.2` | Voice Activity Detection (VAD) | Green (`MIT`) | `2.22 MiB` | `0 MB` (CPU) | **Pinned · Starter Pack** |
| `qitv-asr-tr-parakeet` | Turkish ASR (INT8 ONNX) | Green (`CC-BY-4.0`) | `646.86 MiB` | `0 MB` (CPU) | **Pinned · Starter Pack** |
| `omniasr-ctc-300m-int8` | 20 ms Forced Aligner | Green (`Apache-2.0`) | `349.84 MiB` | `0 MB` (CPU) | **Pinned · Starter Pack** |
| `bitig-large-v1.0-q5_0` | Turkish ASR (GGML q5_0) | Green (`Apache-2.0`) | `1,031.06 MiB` | `2048 MB` | Pinned · High-Accuracy Pack / GPU (base: `openai/whisper-large-v3`, `MIT` / HF card: `Apache-2.0`; **mandatory VAD shield**, disclose outputs as machine-generated) |
| `nizarcan-parakeet-tr-en-0.6b` | Bilingual TR-EN ASR (GGUF) | **Yellow** (`NVIDIA-Open-Model-2025-10-24`) | `697.48 MiB` | `1536 MB` | Pinned · Optional fast GPU + Yellow Consent |
| `demucs-v4-mit` | Vocal separation (Music) | Green (`MIT`) | `PENDING_SHA256` *(est. `~288.9 MiB`)* | `3072 MB` | **Disabled (`"Coming Soon"`)** — *fail-closed* until clean MIT ONNX export is pinned |

---

## 4. Choosing Among the 4 Content Modes

| Mode | Best For | Automatic Tuning |
| :--- | :--- | :--- |
| **Video / YouTube** (`video`) | YouTube, tutorials, screen recordings, vlogs *(default)* | VAD `0.45`, Netflix-TR pacing (`17 CPS`, max `42` chars/line, `2` lines, `833–7000 ms`, `84 ms` gap, `75` base limit) |
| **Film / Series** (`film`) | Movies, TV shows, multi-channel dialogue | `5.1` center dialogue channel priority, whisper-friendly VAD `0.40`, colloquial preserve, `84` base limit, `2` lines DP |
| **Music / Song** (`music`) | Song lyrics, karaoke (`.ass` / `.lrc`) | Sensitive VAD `0.25`, faster pacing (`20 CPS`, `500–8000 ms`, `40 ms` gap), vocal-separation flag *(passthrough until `demucs-v4-mit` is pinned)* |
| **Podcast / Lecture** (`podcast`) | Long interviews, lectures, seminars (1–3+ hrs) | Stricter silence gate (VAD `0.50`, `450 ms`), drift-free `16 kHz u64` clock, clean `.md` output |

---

## 5. Transcribing, Advanced Timing & All 11 Output Formats

### 5.1 Step-by-Step in the Desktop App

1. Pick your **Content Mode** and **Transcription Language** (`TR` / `EN` / `Auto`). *(Choosing `EN` skips Turkish apostrophe and ITN rules automatically.)*
2. Optionally expand **Advanced Timing** to apply a preset or fine-tune bridges and line/word limits (Section 5.2).
3. Select at least one **Output Format**.
4. Drag and drop files or click **Add Files**. Drag-and-drop preserves your currently selected **mode, language, output formats, and Advanced Timing** overrides.
5. Remove pending items with **`×`**; retry any failed or cancelled item directly with **Retry** without re-adding it.
6. Click **Start** for one job or **Start All** for 2+ queued jobs.

### 5.2 Advanced Timing Presets (`TimingOverrides`)

Exact preset values from `TranscribeView.svelte`:

| Preset | `max_lines` | `base_limit` | `max_words` | `bridge_ms` | `word_bridge_ms` | Best For |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **YouTube** | `2` | `75` | *(empty · unlimited)* | `100` | `50` | Standard 16:9 YouTube and tutorials |
| **Reels / Shorts** | `1` | `24` | *(empty · unlimited)* | `150` | `80` | Vertical 9:16 single-line dynamic captions |
| **Film / Netflix** | `2` | `84` | *(empty · unlimited)* | `80` | `40` | Feature film & series dialogue |
| **Raw (No Wrap)** | `0` *(unlimited)* | *(empty · mode default)* | *(empty · unlimited)* | `0` | `0` | Unbridged raw blocks for analysis |

> **Automatic `+15%` Natural-Break Buffer:** When a subtitle ends on a natural punctuation break (`.`, `?`, `!`, `,`), WHIXPI automatically extends the base character limit by up to `+15%` (capped at `84` chars / `42 CPL` across 2 lines) so the final word of a sentence is not orphaned onto the next cue.
>
> **Preserved on re-export:** When you edit words in **Preview** and click **Re-export All Formats**, WHIXPI preserves the custom timing overrides stored in `doc.processing` (such as Reels 1-line mode).

### 5.3 All 11 Output Formats (Up to 13 Files)

All text and subtitle files are written atomically as **UTF-8 without BOM**. Selecting the **9 core formats** outputs **11 files**; adding `plain_txt` and `timed_txt` yields **13 files**:

| # | UI Label | CLI Token (Alias) | Output Filename(s) | Typical Use |
| :-: | :--- | :--- | :--- | :--- |
| 1 | **DMM Package** | `dmm_package` (`dmm`) | `<stem>_veri.json`, `<stem>_veri_timing.json`, `<stem>_veri_words.csv` | Raw word timestamps, alignment scores, Preview & automation (`schema 1.0`) |
| 2 | **Sentence SRT** | `sentence_srt` (`srt`) | `<stem>_cumle.srt` | YouTube, DaVinci Resolve, Premiere Pro, media players |
| 3 | **Word SRT** | `word_srt` (`word`) | `<stem>_kelime.srt` | Word-by-word captions for Shorts, Reels, dynamic edits |
| 4 | **Plain TXT** | `plain_txt` (`txt`) | `<stem>_duz_metin.txt` | Readable prose paragraphs separated by blank lines (no mid-sentence line breaks) |
| 5 | **Timed TXT** | `timed_txt` (`timed`) | `<stem>_zamanli.txt` | v1-compatible `[HH:MM:SS,mmm] text [HH:MM:SS,mmm]` lines |
| 6 | **VTT** | `vtt` (`webvtt`) | `<stem>.vtt` | Web video players (`WebVTT`) |
| 7 | **ASS Karaoke** | `ass_karaoke` (`ass`) | `<stem>.ass` | Word-highlighted karaoke / styled subtitles |
| 8 | **LRC** | `lrc` (`enhanced_lrc`) | `<stem>.lrc` | Synchronized song lyrics |
| 9 | **Markdown** | `markdown` (`md`) | `<stem>.md` | YAML frontmatter + `**[MM:SS]**` paragraph timestamps (Obsidian / PKM) |
| 10 | **DOCX** | `docx` | `<stem>.docx` | Clean timestamp-free prose Microsoft Word document |
| 11 | **ODT** | `odt` | `<stem>.odt` | Clean timestamp-free prose LibreOffice / OpenDocument text (Dark Mode friendly) |

---

## 6. Custom Glossary Examples (`.txt` / `.json`)

Fix brand names, technical terms, or bilingual spellings (*Claude*, *Anthropic*, *Haiku*, *WHIXPI*) **without breaking word-level timing**.

- **Persistent:** Add entries under **Settings & Privacy → Custom Glossary** and click **Save Settings**.
- **Import file:** Load a `.txt` or `.json` file directly from **Transcribe → Custom Glossary File**.

**`.txt` example (`wrong=correct`, `#` comments):**

```text
# Technical & AI terms
Cloud=Claude
Antropik=Anthropic
hiQ=Haiku
son net=Sonnet
wix pi=WHIXPI
```

**`.json` example (fine-grained control):**

```json
[
  { "wrong": "Cloud", "correct": "Claude", "case_sensitive": false, "whole_word": true },
  { "wrong": "Antropik", "correct": "Anthropic", "case_sensitive": false, "whole_word": true },
  { "wrong": "hiQ", "correct": "Haiku", "case_sensitive": false, "whole_word": true }
]
```

> **Tip:** In the CLI, `--glossary terms.txt` merges with your persistent glossary in `config.toml`.

---

## 7. Preview, Click-to-Listen Audio Player & Shortcuts

In the **Preview** tab (after a run or by opening `*_veri_timing.json` or `*_veri.json`):

- **Click-to-listen:** When the source audio is available, it loads via the secure local `read_preview_audio` IPC bridge (zero listening ports, `media-src 'self' blob:`). Click any word row to seek to its `start` timestamp; the **active word highlights live** during playback.
- **Playback speed:** Adjust speed directly in the player bar to inspect rapid speech carefully.
- **Keyboard shortcuts:**

| Key | Action |
| :---: | :--- |
| **`Space`** | Play / pause audio |
| **`←` / `→`** | Skip backward / forward |
| **`Enter`** | Play from selected word, or open / confirm inline edit |
| **`Esc`** | Cancel inline edit or close modal dialog |

- **Inline editing & validation:** Double-click (or press `Enter`) to auto-focus the input box; whitespace inside a single DMM word triggers an immediate validation warning.
- **Bulk Find & Replace (+ Add to Custom Glossary):** Replace repeated misheard brand or technical terms across the whole transcript in one click, with an optional checkbox to save the rule to your persistent Custom Glossary.
- **Filtering & re-export:** Combine language-aware search, **Low Confidence (< 0.50)** *(forced-alignment frame score)*, and timing-status filters, then click **Re-export All Formats** (preserving custom `doc.processing` timing overrides and the isolated `_kelime.srt` branch).

---

## 8. AI Bridge (`stdio` MCP — 6 Switches & 8 Clients)

WHIXPI connects with **zero open ports** over `stdio` (`whixpi mcp`) to **8 canonical clients**: `antigravity`, `claude-desktop`, `claude-code`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`.

### 8.1 Security Lock & 6 Switches

- **MCP is OFF by default.** Security settings live in `security.toml` and **cannot** be modified by AI tools.
- `security.toml` is reloaded fresh from disk before every tool call.

| Switch | Default | Real Scope (`17` Tools) |
| :--- | :---: | :--- |
| **0. Master Switch** | **OFF** | Blocks all **17** tools while OFF. |
| **1. Read & Query** | ON *(when master ON)* | 7 tools: status, `doctor`, probe, model list, schema, transcript query, redacted diagnostic summary. |
| **2. Transcribe & Re-export** | ON *(when master ON)* | 2 tools: `whixpi_transcribe` and `whixpi_reexport` strictly inside **Allowed Roots**. |
| **3. Settings & Glossary** | **OFF** | 2 tools: read/update non-security `config.toml` and Custom Glossary. |
| **4. Model Management** | **OFF** | 3 tools: download, `SHA-256`-verify, and remove pinned catalog models. |
| **5. Batch Queue** | **OFF** | 1 tool: `1–25` file batch transcription inside Allowed Roots (`whixpi_batch_transcribe`, per-item error isolation). |
| **6a. Update Policy** | **OFF** | 1 tool: query manual update policy and official GitHub Releases URL (`whixpi_update_check`, zero automatic network calls). |
| **6b. Signed Update Apply** | **OFF** | 1 tool: apply only `Minisign` (Ed25519) signature-verified packages (`whixpi_update_apply`). |

### 8.2 One-Click Setup & Single-Source `SKILL.md`

```powershell
# Print a ready-to-paste MCP config snippet (canonical hyphenated client IDs)
whixpi setup-ai --print-mcp claude-code
# Supported clients: antigravity | claude-desktop | claude-code | cursor | codex | vscode | gemini-cli | generic

# Export the single-source (SSOT) agentskills.io SKILL.md
whixpi setup-ai --export-skill .agents/skills/whixpi

# Print a one-shot setup prompt (EN / TR)
whixpi setup-ai --print-prompt en
```

---

## 9. Privacy, Updates & Issue Reporting

- **Zero telemetry:** No analytics, audio, transcripts, paths, or crash dumps leave your machine.
- **No automatic updates:** In `v1.0.0`, update checks make zero automatic network requests; cryptographic verification (`whixpi-security::updater`, Minisign Ed25519) activates only after an offline release key is pinned and only on explicit user action.
- **History & logs:** Defaults to **Session RAM Only** (optional `LocalRecent20` stores metadata only). Logs (`5 MiB × 5`, 14 days) are sanitized by `SanitizingRollingWriter`.
- **Clean Diagnostic Bundle:** Use **Settings & Privacy → Preview Clean Diagnostic Bundle** before sharing logs. Report security issues privately per [`../SECURITY.md`](../SECURITY.md).

---

## 10. CLI Quick Start & Exit Codes

```powershell
whixpi doctor --json
whixpi probe recording.mp4 --json
whixpi models list
whixpi models download silero-vad-v6.2
whixpi models download qitv-asr-tr-parakeet
whixpi models download omniasr-ctc-300m-int8
whixpi transcribe video.mp4 --mode video --lang tr --glossary glossary.txt `
  --formats dmm_package,sentence_srt,word_srt,vtt,ass,lrc,markdown,docx,odt --json --summary-only
whixpi query video_veri_timing.json --search "Claude" --low-confidence 0.5 --range 10:60 --json
whixpi reexport video_veri_timing.json --edits edits.json --formats sentence_srt,markdown --json
```

| Code | Meaning |
| :---: | :--- |
| `0` | Success |
| `2` | Invalid input, configuration error, or unsupported format |
| `3` | Security violation, MCP permission denied, Allowed Roots rejection, or signature failure |
| `4` | Missing/corrupt/unpinned model, license acceptance required, low disk/VRAM, or engine busy |
| `5` | Runtime, audio decode, I/O, or export error |
| `130` | Cancelled by user |
