# WHIXPI — Engineering & Agent Rules

WHIXPI is a 100% MIT-licensed, zero-telemetry local desktop app, CLI, and stdio MCP server
built in Rust (`2024` edition, MSRV `1.101.0`) + Tauri v2 (`Svelte 5`, `Tailwind v4`).

## Build, Test & Quality Gates
- One-command Windows source build: `.\build.ps1 -Target portable` (or `setup` / `all`), or double-click `build.bat`.
- Optional build cache outside space-containing paths: set `CARGO_TARGET_DIR` in your shell (default: repo `target/`).
- Check: `cargo check --workspace`
- Lint (mandatory, zero warnings — run on BOTH workspace and excluded `src-tauri`):
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo clippy --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --all-targets -- -D warnings`
- Tests: `cargo test --workspace` and `cargo test --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml`
- License & supply-chain audit: `cargo deny check`
- Frontend: `cd apps/whixpi-desktop && npm.cmd ci && npm.cmd run check && npm.cmd run build`
  - **Mandatory i18n/hygiene check:** `npm run check` runs `scripts/check-no-literal-string.mjs`. Raw UI strings, `{@html}`, and external CDN/font links in `.svelte` files are forbidden; add every user-facing label to both `src/lib/i18n/tr.ts` and `src/lib/i18n/en.ts`.
- **CRITICAL — Desktop Release Build (`custom-protocol`):** Production builds MUST run `npm run build` first and then:
  `cargo build --release --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol`
  Building without `--features custom-protocol` makes WebView2 try `http://localhost:5173` (`ERR_CONNECTION_REFUSED`). Note: `tauri build --bundles nsis` patches `whixpi-desktop.exe` in place with NSIS bundle metadata, so always run `cargo build --release --locked --manifest-path apps/whixpi-desktop/src-tauri/Cargo.toml --features custom-protocol` before staging a clean Portable build if NSIS was just built.
- **CRITICAL — Portable Staging Safety:** Always pass `-PreserveUserData` to `packaging/scripts/build_portable.ps1` when updating an existing portable folder so user-downloaded `data/models/` and `bin/` are never wiped. Without a shared `CARGO_TARGET_DIR`, pass `-CliExe target/release/whixpi.exe -DesktopExe apps/whixpi-desktop/src-tauri/target/release/whixpi-desktop.exe` explicitly (`src-tauri` is excluded from the root workspace).

## Where to Edit (Quick Codebase Map)
| Change Target | Primary Files |
| :--- | :--- |
| Core contracts (`DmmDocument`, `AppConfig`, `SecurityConfig`, `ContentMode`) | `crates/whixpi-core/src/` |
| Pipeline orchestration, GPU+CPU pipelining, silence-aware chunking, `serve-ipc` | `crates/whixpi-cli/src/pipeline.rs` |
| Engine selection (`QiTV`/`Bitig`/`Nizarcan`), ORT DLL policy, dynamic CPU threads | `crates/whixpi-cli/src/live_engine.rs` |
| 17-tool `stdio` MCP server & 6 permission switches | `crates/whixpi-cli/src/mcp.rs`, `crates/whixpi-cli/src/setup_ai.rs`, `integrations/skill/SKILL.md` |
| Model catalog (40-char SHA + SHA-256) & managed `whisper.cpp` installer | `crates/whixpi-models/src/catalog.rs`, `crates/whixpi-models/src/runtime.rs` |
| VAD & Hallucination Shield | `crates/whixpi-vad/src/` |
| ASR engines (`Parakeet` ONNX, `whisper.cpp`/`transcribe.cpp` subprocess) | `crates/whixpi-asr/src/` |
| 20 ms forced alignment (`OmniASR` CTC Viterbi, pruned log-softmax, TR phonetic proxy) | `crates/whixpi-align/src/onnx_omniasr.rs`, `viterbi.rs`, `phonetic_proxy.rs` |
| Turkish NLP, glossary, ITN & sentence guards | `crates/whixpi-nlp/src/` |
| 3 isolated timing branches (`DMM raw`, `Chronos 2.0`, `Miller 2.0 DP` + `+15%` natural-break buffer) | `crates/whixpi-timing/src/branches.rs`, `chronos.rs`, `miller.rs` |
| 11 output formats (13 files) & shared prose paragraph grouper (`TXT`/`MD`/`DOCX`/`ODT`) | `crates/whixpi-export/src/paragraphs.rs`, `subtitles.rs`, `office.rs`, `dmm.rs` |
| Security (`cap-std` sandbox, URL checks, `Minisign` updater) | `crates/whixpi-security/src/` |
| Desktop Tauri commands & Svelte 5 views (`TR`/`EN` i18n) | `apps/whixpi-desktop/src-tauri/src/lib.rs`, `apps/whixpi-desktop/src/lib/` |

## Non-Negotiable Code Guardrails
- Workspace lints DENY `unsafe_code`, `clippy::unwrap_used`, `clippy::expect_used`,
  `clippy::panic`, `clippy::todo`, `clippy::dbg_macro`.
  Narrow `#[allow(unsafe_code)]` is permitted ONLY in `whixpi-platform` (Win32 API) and FFI bridges,
  always accompanied by an explicit `// SAFETY:` comment.
- Zero listening network ports (`localhost` HTTP/WS servers are forbidden). GUI↔engine and MCP use `stdio` only.
- Zero telemetry. Network calls occur only on explicit user action (model/runtime download or manual update check).
- Never bundle model weights, proprietary GPU DLLs (`CUDA`/`DirectML`), or GPL/AGPL binaries/code into this repo.
- Never leak transcript text, user names, full local paths, or secrets into logs. All log output MUST go
  through `whixpi-log`'s allowlist + `SanitizingRollingWriter` (5 MiB x 5).
- Never trade transcription/timing accuracy for speed (e.g. do not downgrade `whisper-cli` beam search `-bs 5` or drop `OmniASR` forced alignment).

## Security & Windows Invariants
- MCP filesystem boundary MUST use `cap-std >= 4.0.3` (`RUSTSEC-2026-0482` patched).
- Privilege-Escalation Lock: MCP tools MUST NEVER mutate `security.toml` (MCP permissions, `AllowedRoots`,
  or log redaction settings) and MUST NEVER gain a "full disk access" or "add allowed folder" tool.
  Only human UI or manual local file edits may modify `security.toml`.
- Managed `whisper.cpp` runtime install (`whixpi-models/src/runtime.rs`) is human-GUI-only (never exposed to MCP),
  uses pinned release URL + `SHA-256` + strict binary/DLL allowlist, and in MCP mode `models_dir/runtime` / env overrides are strictly ignored.
- `whixpi_update_apply` requires `Ed25519`/`Minisign` cryptographic signature verification (`requireSignedVersion: true`, `ALLOW_DOWNGRADES = false`).
- Model downloads MUST pin 40-char commit SHA URLs, enforce allowlisted HTTPS hosts, cap byte size,
  download to `.part`, verify `SHA-256`, and atomically rename. Never allow `.pt`/`.pth`/`.pkl`/`.ckpt`.
- Windows subprocesses: `Command::new` without shell, `LC_NUMERIC=C`, `dunce::canonicalize` before `ffmpeg`,
  `-nostdin -protocol_whitelist file,pipe`, `Job Object` (`KILL_ON_JOB_CLOSE`), `SetDefaultDllDirectories`,
  `PowerCreateRequest` during active runs, `CreateMutexW` (`Local\`) GPU lock, AV-retry (`32`/`5`) atomic writes.
- Windows manifests MUST include `<activeCodePage>UTF-8</activeCodePage>`.

## DMM Timing Contract (`schema 1.0`) & Export Invariants
- `*_veri_timing.json` and `*_veri_words.csv` MUST be UTF-8 **without BOM**, strict JSON (no `NaN`/`Infinity`).
- `sentences[].id` and `words[].id` MUST be 1-based sequential integers.
- Never fabricate `start`/`end` timestamps; represent missing/invalid states via `timing_status`.
- `processing.ffmpeg_executable` MUST NEVER contain full local paths — emit only `"bundled"` or `"system_path"`.
- Turkish ordinal guard: `"3. videosu"`, `"1. bölümde"` and abbreviations (`"vb."`, `"ör."`, `"Dr."`) MUST NOT split sentences or paragraphs.
- Prose export policy: `_duz_metin.txt` uses blank-line-separated readable paragraphs; `.md` keeps `**[MM:SS]**` per paragraph; `.docx` and `.odt` stay clean, timestamp-free prose documents (timestamps belong in `.md` and `_zamanli.txt`).
