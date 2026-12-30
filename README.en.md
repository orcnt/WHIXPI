<div align="center">

# WHIXPI

[Türkçe](README.md) | **English**

**100% local, zero-telemetry, zero-open-port, Turkish-first word/sentence-timed subtitle studio, CLI, and `stdio` MCP server — pure Rust + Tauri v2.**

[![License: MIT](https://img.shields.io/badge/License-MIT-2ea44f.svg)](LICENSE)
[![Rust 1.101 · Edition 2024](https://img.shields.io/badge/Rust-1.101%20%7C%202024-orange.svg)](Cargo.toml)
[![Tauri v2.13.1](https://img.shields.io/badge/Tauri-v2.13.1-24C8DB.svg)](apps/whixpi-desktop)
[![Telemetry: 0](https://img.shields.io/badge/Telemetry-0-brightgreen.svg)](PRIVACY.md)
[![Open Ports: 0](https://img.shields.io/badge/Open%20Ports-0%20(stdio)-brightgreen.svg)](SECURITY.md)

</div>

---

**WHIXPI** is an open-source transcription and subtitle engine that runs fast even without a GPU, never sends audio or transcripts off your machine, and delivers **20 ms** word-level forced alignment.

One pure-Rust engine (`whixpi.exe`) powers three **zero-port** surfaces:

- **Desktop App (`Tauri v2.13.1` · `Svelte 5` · `Tailwind CSS v4`):** Talks to the engine solely via `stdio` JSON Lines (`serve-ipc`). Includes multi-file queue, transcription language selector (`TR`/`EN`/`Auto`), Speech Model selector, collapsible Advanced Timing controls, click-to-listen Preview audio player, delayed info tooltips, and metadata-only local history.
- **CLI (`whixpi`):** `11` subcommands, scriptable, deterministic exit codes, JSON/JSONL output.
- **AI / MCP Bridge (`whixpi mcp`):** `stdio` JSON-RPC 2.0 MCP server with `17` tools, a default-OFF master switch (`mcp_enabled = false`), `6` granular permission groups, and a `cap-std` Allowed Roots sandbox.

> **Licensing separation:** Source code is **100% MIT** ([`LICENSE`](LICENSE)). **Zero AI model weights** are bundled in the repo. Models are downloaded directly from upstream sources with 40-char commit SHA pinning, exact byte size checks, and atomic `SHA-256` verification.

---

## Screenshots

| Transcribe View (Dark Mode · EN) | Transcribe View (Warm-Stone Light Mode · TR) |
| :---: | :---: |
| ![WHIXPI Transcribe View — Dark Mode (EN)](docs/screenshots/08-transcribe-dark-en.png) | ![WHIXPI Transcribe View — Light Mode](docs/screenshots/02-transcribe-light-tr.png) |
| **Info Tooltip (~700 ms delayed)** | **Click-to-Listen Preview & Edit (Dark Mode)** |
| ![Info Tooltip](docs/screenshots/03-tooltip-dark-tr.png) | ![Preview View — Dark Mode](docs/screenshots/04-preview-dark-tr.png) |

---

## Highlights (`v1.0`)

- **Dual Starter Packs (Standard CPU + High-Accuracy GPU):** Side-by-side **Standard Starter Pack** (`~999 MB`, `0 MiB` VRAM, works on any PC) and **High-Accuracy Pack** (`Bitig Large v1.0` + `Silero VAD` + `OmniASR` + 1-click `SHA-256`-verified official `ggml-org/whisper.cpp` installer) inside the `Models` tab.
- **Zero-quality-loss GPU+CPU pipelined execution (`~10.3×` real-time):** GPU transcribes chunk `N+1` while CPU runs `20 ms` `OmniASR` forced alignment on chunk `N`; silence-aware `180 s` chunk splitting avoids cutting words at chunk boundaries (`108.3 s` on an `18.5 min` video, peak `ΔVRAM +2.13 GB`, `100%` released `+5 s` after exit).
- **Readable prose & clean office documents:** Shared paragraph grouper outputs `_duz_metin.txt` as clean readable paragraphs, `.md` with `**[MM:SS]**` per paragraph, and `.docx`/`.odt` as clean timestamp-free documents.
- **Click-to-listen Preview player (2 GB+ videos) & delayed info tooltips:** Word-click audio playback, `< 0.50` low-confidence filter, `_veri.json` / `_veri_timing.json` support, and **Bulk Find & Replace (+ Add to Custom Glossary)** — with zero open network ports.
- **Official Windows Installer + Portable Packages & `SHA256SUMS.txt`:** `WHIXPI_1.0.0_x64-setup.exe` (`13.77 MiB`) and `WHIXPI-v1.0.0-windows-x64-portable.zip` (`19.58 MiB`) ship with official Microsoft MIT `onnxruntime.dll v1.31.1` and `SHA256SUMS.txt` verification; the built-in `Minisign` verify-before-parse updater (`ALLOW_DOWNGRADES = false`) stays intentionally *fail-closed* until an offline key is pinned.

---

## Downloads & Distribution (`v1.0.0`)

| Package | Size | Install & Model Directory | Uninstall |
| :--- | :---: | :--- | :--- |
| **Windows Setup (`WHIXPI_1.0.0_x64-setup.exe`)** | **`13.77 MiB`** | Turkish/English wizard with selectable install folder (default `%LOCALAPPDATA%\WHIXPI`, no UAC required). Models and settings live in `%LOCALAPPDATA%\whixpi\WHIXPI\data\` (`Models → Open Model Folder`). | Clean uninstall via Windows *Installed Apps*. |
| **Portable (`WHIXPI-v1.0.0-windows-x64-portable.zip`)** | **`19.58 MiB`** | No installer needed; `portable.flag` keeps all models, settings, and logs inside `<folder>\data\`. | Simply delete the extracted folder. |

```powershell
# Verify downloaded SHA-256 against SHA256SUMS.txt
Get-FileHash -Path ".\WHIXPI_1.0.0_x64-setup.exe" -Algorithm SHA256
Get-FileHash -Path ".\WHIXPI-v1.0.0-windows-x64-portable.zip" -Algorithm SHA256
```

---

## Legacy Python → WHIXPI `v1.0` Comparison (Verified Measurements)

Rebuilt from the legacy Python/PyInstaller/CUDA bundle (`~6.9 GB`) into pure Rust + Tauri v2:

| Metric | Legacy Python Edition (WhisperX) | WHIXPI `v1.0` (Pure Rust / Tauri v2) |
| :--- | :--- | :--- |
| **Distribution footprint** | `~6.9 GB` (5-part zip, PyTorch/CUDA bundled) | **`13.77 MiB`** Setup `.exe` · **`19.58 MiB`** Portable `.zip` · **`52.71 MiB`** unpacked (`whixpi-desktop.exe` `21.57 MiB` + `whixpi.exe` `14.29 MiB` + MIT `onnxruntime.dll v1.31.1` `16.45 MiB`) |
| **Stack** | Python + CustomTkinter + CUDA required | **`15` pure-Rust crates** (`edition 2024`, `unsafe_code = "deny"`) + `Tauri v2.13.1` + `Svelte 5` |
| **Telemetry / Listening ports** | Unclear ecosystem / GUI | **`0` telemetry** · **`0` WHIXPI listening ports** (`stdio`) |
| **Default CPU speed (`120 s` TR+EN)** | CUDA GPU practically required | Raw ASR (`qitv`): **`4.38 s`** (`RTF 0.0365`, `~27×` RT) · **Full 11-file pipeline:** **`14.36 s`** (`RTF 0.12`, `8.4×` RT, **`0 MiB` VRAM**) |
| **Idle RTX 4060 Ti GPU speed** | Python/CUDA stack | **`Bitig` (`A2`):** `9.65 s` (`12.4×` RT) · **15 min stress:** `63.58 s` (**`14.2×` RT**, `drift 0.0 s`) · **`Nizarcan` (`B1`):** `1.78 s` inference (**`67.6×` RT**) |
| **Silence hallucination (`10 s` digital zero)** | Risk of Whisper phantom outro | Default `qitv` (CPU) **`0` words** · `nizarcan` (GPU) **`0` words** · standalone `bitig` *FAIL* → **Silero VAD v6.2 + `HallucinationShield`** enforced |
| **Export formats** | `7` basic files | **`11` output formats (`13` files)** — UTF-8 without BOM, DMM `schema 1.0` parity |
| **CLI & Automation** | None | **`11` subcommands** · deterministic exit codes (`0, 2, 3, 4, 5, 130`) |
| **AI / MCP Bridge** | None | **`17` tools** · `mcp_enabled = false` (all tools gated); Switches 1–2 ON / Switches 3–6b OFF · `cap-std 4.0.3` Allowed Roots · `1 MiB` line cap |
| **Automated tests & audits** | No dedicated unit/security suite | **`607/607`** Rust+Tauri tests (`--locked`), `clippy -D warnings` **`0`**, `svelte-check` **`0`**, `60/60` live MCP & `16/16` security/portability checks |

> **Measurement distinction:** Distribution footprint (`13.77 MiB` Setup · `19.58 MiB` Portable ZIP · `52.71 MiB` unpacked) covers `whixpi-desktop.exe`, `whixpi.exe`, and official MIT `onnxruntime.dll v1.31.1`; zero AI model weights are bundled. Raw ASR (`4.38 s`) and the full 11-format E2E pipeline (`14.36 s` CPU / `108.3 s` for `18.5 min` GPU+CPU pipelined) represent separate scopes.

---

## Idle RTX 4060 Ti Speed & Hardware Profile

Measured on an idle RTX 4060 Ti 16 GB + Ryzen 5 7500F (6C/12T) with real Turkish+English recordings:

| Run / Scenario | Time | RTF / Speed | 1-Hour Video | Isolated `ΔVRAM` | VRAM Leak (`+5 s`) | Accuracy / Stability Note |
| :--- | ---: | :---: | :---: | ---: | :---: | :--- |
| **`Bitig CUDA` + `OmniASR` (full `18.5 min` / `1,111.6 s`, 11 formats)** | **`108.3 s`** *(E2E)* | **`0.097×`** (**`10.27×`** RT) | **`~5.8 min`** | **`+2,186 MB`** (`~2.13 GB`) | **`-35 MB`** (**PASS**) | GPU+CPU pipelined + silence-aware `180 s` split; `2,825` words, `0` warnings, `0` boundary duplicates |
| **`Bitig CUDA` (`A2` raw ASR, `120 s`)** | **`9.65 s`** *(wall median)* | **`0.0805×`** (**`12.4×`** RT) | `~4.83 min` | `2,204 MiB` | `+14 MiB` (**PASS**) | `A1` raw: `10.63 s` (`0.0885×`), `leak 6 MiB` |
| **`Bitig CUDA` Stress (`15 min` / `900 s` raw ASR)** | **`63.58 s`** *(wall)* | **`0.0706×`** (**`14.2×`** RT) | **`~4.24 min`** | **`2,215 MiB`** (`~2.2 GB`) | **`+5 MiB`** (**PASS**) | **`drift = 0.0 s`**, `2,340` words |
| **`Nizarcan CUDA` (`B1` raw ASR, `120 s`)** | **`1.78 s`** *(infer only)* | **`0.0148×`** (**`67.6×`** RT) | **`~1.18 min`** | **`1,383 MiB`** (`~1.38 GB`) | **`0 MiB`** (**PASS**) | Wall median `3.06 s` |

> *Reference note:* WER/CER values above are measured against a semi-automated draft reference (`ant1_120s_ref.txt`, **draft WER**; human listening verification pending). All `7/7` idle-GPU runs passed the `leak ≤ 32 MiB` gate.

---

## 4 Content Modes

| Mode (`--mode`) | Best For | Key Defaults |
| :--- | :--- | :--- |
| **`video`** | YouTube, tutorials, narration | Balanced VAD (`0.45`), `42 CPL`, `2` lines, `17 CPS`, `833–7000 ms`, `84 ms` gap |
| **`film`** | Movies and series | 5.1 center-channel (`FC`) priority, whisper-friendly VAD (`0.40`), colloquial preservation, Netflix TR TTSG |
| **`music`** | Music and songs | Low VAD (`0.25`), `20 CPS`, `40 ms` gap, karaoke ASS/LRC *(vocal separation awaits `demucs-v4-mit`)* |
| **`podcast`** | Long talks and lectures | Stricter VAD (`0.50`), `450 ms` silence threshold, context-friendly Markdown and notes |

---

## 11 Output Formats (`13` Files)

All outputs are **UTF-8 (no BOM)** and keep **3 isolated timing branches** (`dmm_words` raw aligned · `word_srt_words` `_kelime.srt` · `miller_sentences` `_cumle.srt`):

1. **`dmm_package` (`3` files):** `<name>_veri.json`, `<name>_veri_timing.json`, `<name>_veri_words.csv` — DMM `schema 1.0` (`timed_words + untimed_words == total_words`)
2. **`sentence_srt`:** `<name>_cumle.srt` — sentence-level SRT (`Miller 2.0` Netflix TR DP)
3. **`word_srt`:** `<name>_kelime.srt` — isolated word-level SRT
4. **`vtt`:** `<name>.vtt` — WebVTT
5. **`ass_karaoke`:** `<name>.ass` — ASS word karaoke
6. **`lrc`:** `<name>.lrc` — timed lyrics
7. **`markdown`:** `<name>.md` — Obsidian YAML frontmatter with `**[MM:SS]**` paragraph timestamps
8. **`docx`:** `<name>.docx` — clean timestamp-free Microsoft Word document
9. **`odt`:** `<name>.odt` — clean timestamp-free OpenDocument text
10. **`plain_txt`:** `<name>_duz_metin.txt` — readable paragraphs separated by blank lines
11. **`timed_txt`:** `<name>_zamanli.txt` — `[HH:MM:SS,mmm] text [HH:MM:SS,mmm]` *(v1 compatible)*

---

## 1-Minute AI / MCP Setup (`whixpi setup-ai`)

WHIXPI connects directly over `stdio` JSON-RPC 2.0 (`whixpi mcp`) without opening any network port. **8 clients** are supported: `claude-code`, `antigravity`, `claude-desktop`, `cursor`, `codex`, `vscode`, `gemini-cli`, `generic`.

```powershell
# 1. Print a one-time safe setup prompt (en or tr)
whixpi setup-ai --print-prompt en

# 2. Generate ready-to-paste client MCP configuration
whixpi setup-ai --print-mcp claude-code
whixpi setup-ai --print-mcp antigravity
whixpi setup-ai --print-mcp gemini-cli

# 3. Export the agentskills.io-compatible SKILL.md
whixpi setup-ai --export-skill .agents/skills/whixpi
```

### Default Security Policy & `17` Tools

The master switch (**`mcp_enabled`**) defaults to **OFF (`false`)**, locking **all 17 tools** until a human explicitly enables it. Once the master switch is turned on, `Read` (Switch 1) and `Transcribe` (Switch 2) default to **ON (`true`)**, while sensitive permissions — config/glossary, model management, batch queue, and updates (Switches 3–6b) — default to **OFF (`false`)** (matching `SECURITY.md` and `crates/whixpi-core/src/config.rs` exactly).

Every call reloads `security.toml` from disk, and the AI agent **cannot** modify `mcp_*`, `allowed_roots`, or `security_*` keys via `whixpi_config_set` (*Privilege-Escalation Lock*).

| Switch | `security.toml` Key | Default | Tools | Names |
| :---: | :--- | :---: | :---: | :--- |
| **0 (Master)** | `mcp_enabled` | **`false`** | `17` | Gates all **17** tools |
| **1 (`Read`)** | `mcp_allow_read` | `true` *(when master ON)* | `7` | `whixpi_status`, `whixpi_doctor`, `whixpi_probe_media`, `whixpi_models_list`, `whixpi_schema`, `whixpi_query_transcript`, `whixpi_diagnostic_summary` |
| **2 (`Transcribe`)** | `mcp_allow_transcribe` | `true` *(when master ON)* | `2` | `whixpi_transcribe`, `whixpi_reexport` |
| **3 (`ConfigGlossary`)** | `mcp_allow_config_glossary` | **`false`** | `2` | `whixpi_config_get`, `whixpi_config_set` |
| **4 (`ModelManage`)** | `mcp_allow_model_manage` | **`false`** | `3` | `whixpi_models_download`, `whixpi_models_verify`, `whixpi_models_remove` |
| **5 (`BatchQueue`)** | `mcp_allow_batch_queue` | **`false`** | `1` | `whixpi_batch_transcribe` (`1..=25` files, partial-failure isolation) |
| **6a (`UpdateCheck`)** | `mcp_allow_update_check` | **`false`** | `1` | `whixpi_update_check` (local policy & official Releases URL) |
| **6b (`UpdateApply`)** | `mcp_allow_update_apply` | **`false`** | `1` | `whixpi_update_apply` (unsigned updates rejected) |

---

## Model Catalog & License Badges

Zero weights are bundled in the repo. See [`MODEL_LICENSES.md`](MODEL_LICENSES.md) for full details on the **6 built-in catalog entries**.

| Model ID | Role | License / Badge | Status & Measured Notes |
| :--- | :--- | :---: | :--- |
| `silero-vad-v6.2` | Speech detection (VAD) | ![MIT](https://img.shields.io/badge/Green-MIT-2ea44f.svg) | **Active (pinned · Starter Pack)** · `0 MiB` VRAM; runs ahead of every ASR engine |
| `qitv-asr-tr-parakeet` | **Default CPU ASR** | ![CC-BY-4.0](https://img.shields.io/badge/Green-CC--BY--4.0-2ea44f.svg) | **Active (pinned · Starter Pack)** · `0 MiB` VRAM; raw `4.38 s`, `7.67%` draft WER / `7/9` EN with 5-rule glossary, `0` words on silence |
| `omniasr-ctc-300m-int8` | 20 ms forced alignment | ![Apache-2.0](https://img.shields.io/badge/Green-Apache--2.0-2ea44f.svg) | **Active (pinned · Starter Pack)** · `0 MiB` VRAM; column-pruned CTC Viterbi (`MAX_VITERBI_CELLS` guard) |
| `bitig-large-v1.0-q5_0` | Optional high-quality GPU ASR | ![Apache-2.0](https://img.shields.io/badge/Green-Apache--2.0-2ea44f.svg) | **Active (pinned)** · base model: `openai/whisper-large-v3` (`MIT` / HF card: `Apache-2.0`); idle GPU `A2` `9.65 s` (`RTF 0.0805×`), `6.71%` draft WER / `1.69%` CER, `Δ 2,204 MiB`. **Requires Silero VAD** |
| `nizarcan-parakeet-tr-en-0.6b` | Optional ultra-fast TR/EN GPU ASR | ![Yellow License](https://img.shields.io/badge/Yellow-NVIDIA--Open--Model-d97706.svg) | **Active (pinned, requires `--accept-license`)** · idle GPU `B1` **`67.6×` RT** (`1.78 s` inference), `Δ 1,383 MiB`, `0` words on silence |
| `demucs-v4-mit` | Music vocal separation | ![MIT](https://img.shields.io/badge/Green-MIT-2ea44f.svg) | **Pending (*fail-closed* / `"Coming Soon"`)** · Awaiting official clean MIT ONNX export and `SHA-256` pinning |

> *Reference note:* WER/CER numbers above are measured against a semi-automated draft reference (`ant1_120s_ref.txt`, labeled **draft WER**). `openai/whisper-large-v3` (`MIT`) is not a separate catalog entry; it is only the upstream base model of `bitig-large-v1.0-q5_0`.

---

## Quick Start (CLI)

```powershell
# 1. Inspect hardware, VRAM, FFmpeg/runtimes, model integrity, and security summary
whixpi doctor --json

# 2. Download the 3 core models for the default CPU pipeline
whixpi models list
whixpi models download silero-vad-v6.2
whixpi models download qitv-asr-tr-parakeet
whixpi models download omniasr-ctc-300m-int8

# 3. Transcribe and export up to 11 formats (13 files) with summary JSON
whixpi transcribe video.mp4 `
  --mode video `
  --lang tr `
  --formats dmm_package,sentence_srt,word_srt,vtt,ass_karaoke,lrc,markdown,docx,odt,plain_txt,timed_txt `
  --json `
  --summary-only

# 4. Query only a slice or low-confidence words without loading the full transcript
whixpi query video_veri_timing.json --search "Claude" --low-confidence 0.5 --range 10:60 --json

# 5. Apply word edits and re-export selected formats
whixpi reexport video_veri_timing.json --edits edits.json --formats sentence_srt,markdown --json
```

**Exit codes:** `0` ok · `2` input/format error · `3` security/permission/signature denial · `4` model/license/disk/VRAM · `5` runtime/IO · `130` canceled.

---

## Architecture & Security Guarantees

- **Zero Telemetry:** No Sentry, analytics, or background phone-home calls; ONNX Runtime telemetry explicitly disabled (`with_telemetry(false)`).
- **Zero Listening Ports:** `whixpi.exe` and `whixpi-desktop.exe` open `0` TCP/UDP sockets; GUI IPC (`serve-ipc`) and MCP (`mcp`) run exclusively over `stdio` *(standard Windows WebView2 child processes may open ephemeral high UDP sockets with `0` TCP listening ports — see [`PRIVACY.md`](PRIVACY.md))*.
- **Allowed Roots Sandbox (`cap-std 4.0.3`):** Rejects `..`, ADS `:`, Windows reserved device names, and symlink/junction escapes.
- **Privilege-Escalation Lock:** `security.toml` is immutable via MCP; env-var DLL/model overrides are blocked in `mcp` mode.
- **PII-Redacted Rolling Logs:** `SanitizingRollingWriter` (`5 MiB × 5`, 14-day pruning) masks paths, tokens, usernames, and transcript text.
- **Model Supply Chain:** Passive tensors only (`.pt`/`.pth`/`.pkl`/`.ckpt` rejected), 40-char commit SHA URL pinning, allowlisted HTTPS hosts, and atomic `SHA-256` verification.
- **Signed Updates:** `Ed25519` / `Minisign` verify-before-parse enforcement (`requireSignedVersion: true`, `ALLOW_DOWNGRADES = false`).
- **Windows Hardening:** `SetDefaultDllDirectories`, `Job Object` (`KILL_ON_JOB_CLOSE`), shell-free subprocesses, and `-protocol_whitelist file,pipe`.

---

## Honest Limitations & Known Notes

No hype — open items remaining from live verification:

1. **Draft reference (`ant1_120s_ref.txt`):** GPU benchmark WER/CER figures use a semi-automated 4-model consensus draft reference (`±1–2` point uncertainty). Human listening verification is pending.
2. **Physical `4 GB` VRAM smoke test pending:** On idle RTX 4060 Ti tests, `Bitig` (`Δ 2,202–2,215 MiB`) and `Nizarcan` (`Δ 1,360–1,407 MiB`) fit comfortably within `4 GB`-class budgets and all `7/7` runs passed `vram_leak ≤ 32 MiB`, but real `4 GB` hardware testing is still open to community reports.
3. **`Bitig` standalone silence hallucination & Windows Vulkan:** On `10 s` digital silence without VAD, `bitig-large-v1.0-q5_0` hallucinated `"İzlediğiniz için teşekkür ederim."` (`4` words). Inside WHIXPI it is gated behind **Silero VAD v6.2 + `HallucinationShield`**. The `whisper.cpp` `b5907` Windows CUDA 12.4 bundle omits `ggml-vulkan.dll`.
4. **`v1.0.0` verification policy (`SHA256SUMS.txt` · fail-closed `Minisign`):** Official `v1.0.0` Setup and Portable releases are verified via `SHA256SUMS.txt`; `PINNED_RELEASE_PUBKEY` and `tauri.conf.json` `pubkey` remain intentionally empty so `whixpi_update_apply` fails closed and rejects unsigned/in-app updates (offline `Minisign` signing remains optional for future `1.x` releases).
5. **`demucs-v4-mit` pending:** Music-mode vocal separation stays *fail-closed* until a clean MIT ONNX export is published and `SHA-256`-pinned (passthrough + `20 CPS` + ASS/LRC work today; UI shows `"Coming Soon"`).
6. **Installer model directory (`v1.0.0` vs. `v1.1`):** `WHIXPI_1.0.0_x64-setup.exe` installs binaries into your chosen folder while storing downloaded models under `%LOCALAPPDATA%\whixpi\WHIXPI\data\models` (the Portable ZIP keeps everything under `<folder>\data\`). `v1.1` will add a writable `<install_dir>\models\` default, a 3-option in-app model folder selector, and an optional uninstaller cleanup checkbox.

---

## Building from Source

**Quick start (Windows — one command):**
Double-click **`build.bat`** in the repo root to choose Portable / Setup, or run in PowerShell:

```powershell
# Portable ZIP + SHA256SUMS.txt (auto-downloads & SHA-256 verifies official Microsoft MIT onnxruntime.dll)
.\build.ps1 -Target portable

# Windows NSIS Setup (.exe) or both (+ optional -RunTests)
.\build.ps1 -Target all -RunTests
```

**Manual step-by-step build:**

```powershell
# 1. Core Rust workspace (15 crates)
cargo build --release --locked -p whixpi-cli
cargo test --workspace --locked

# 2. Desktop frontend (Tauri v2 + Svelte 5)
Push-Location apps/whixpi-desktop
npm ci
npm run check
npm run build
Pop-Location

# 3. Desktop binary (--features custom-protocol is REQUIRED)
# Note: src-tauri is excluded from the root workspace, so without a shared CARGO_TARGET_DIR
# its output is written to apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe.
cargo build --release --locked --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol

# 4. Portable staging (pass -PreserveUserData to keep downloaded data/ and bin/)
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/scripts/build_portable.ps1 `
  -CliExe target/release/whixpi.exe `
  -DesktopExe apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe `
  -PreserveUserData
```

See [`CONTRIBUTING.md`](CONTRIBUTING.md), [`AGENTS.md`](AGENTS.md), and [`AI_POLICY.md`](AI_POLICY.md) for human and AI contributor guidelines.

---

## Documentation & Community

- [`README.md`](README.md) — Türkçe ana sayfa
- [`ROADMAP.md`](ROADMAP.md) — `v1.0` → `v1.1` → `v2.0` roadmap
- [`docs/USER_GUIDE_EN.md`](docs/USER_GUIDE_EN.md) · [`docs/USER_GUIDE_TR.md`](docs/USER_GUIDE_TR.md) — User guide
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) · [`docs/MCP_REFERENCE.md`](docs/MCP_REFERENCE.md) · [`docs/DMM_TIMING_CONTRACT.md`](docs/DMM_TIMING_CONTRACT.md)
- [`MODEL_LICENSES.md`](MODEL_LICENSES.md) · [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) · [`LICENSE`](LICENSE) (MIT)
- [`SECURITY.md`](SECURITY.md) · [`PRIVACY.md`](PRIVACY.md) · [`DISCLAIMER.md`](DISCLAIMER.md)
- [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) · [`CHANGELOG.md`](CHANGELOG.md)
