# Security Policy (`SECURITY.md`)

> **Core Security Posture:** **0 telemetry** · **0 listening network ports** · **fail-closed defaults** · **human-only `security.toml`**.
> For the full STRIDE threat analysis, trust boundaries, and verification suite references, see [`docs/THREAT_MODEL.md`](docs/THREAT_MODEL.md).

## Supported Versions

| Version | Status | Security Fixes |
| :--- | :--- | :---: |
| `1.0.x` (`v1.0.0`) | Current stable release | Yes |
| Older snapshots / unpinned forks | Unsupported | No |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

1. Report issues privately via **GitHub Security Advisories** on the repository (`https://github.com/orcnt/WHIXPI/security/advisories/new`).
2. Include:
   - WHIXPI version (`whixpi --version`), component (`cli`, `mcp`, `desktop`, `models`, `export`, etc.), and Windows OS build,
   - Minimal reproduction steps or proof-of-concept input,
   - Impact assessment (e.g., path escape, privilege escalation, PII leak, supply-chain bypass, DoS).
3. **Do not** attach raw personal audio, unredacted file paths, usernames, or API tokens. If sharing diagnostics, use only output redacted by `SanitizingRollingWriter` (`whixpi doctor --json` or the diagnostic bundle preview).

## Architecture & Hardening Summary

- **Zero Telemetry & Zero Listening Ports:** No analytics or crash-reporting SDKs; ONNX Runtime telemetry is explicitly disabled (`with_telemetry(false)`). Neither `whixpi.exe` nor `whixpi-desktop.exe` opens any TCP listening port or UDP socket (`0` TCP, `0` UDP); GUI↔engine (`serve-ipc`) and AI clients (`whixpi mcp`) communicate strictly over **`stdio`** with a `1 MiB` (`1,048,576`-byte) bounded line reader. *(Windows desktop transparency note: the system WebView2 child process `msedgewebview2.exe` may open standard ephemeral high UDP sockets with `0` TCP listening ports — see [`PRIVACY.md`](PRIVACY.md).)*
- **Windows Hardening:** Both `whixpi.exe` and `whixpi-desktop` invoke `harden_process_startup` first (`SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)` and `WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP)`). Subprocesses run without a shell (`CREATE_NO_WINDOW`), inside `ChildJobObject` (`KILL_ON_JOB_CLOSE`), and FFmpeg/FFprobe lock protocols with `-nostdin -hide_banner -loglevel error -protocol_whitelist file,pipe`. `CARGO_TARGET_DIR` engine lookup fallback exists only under `#[cfg(debug_assertions)]` (`dev_target_dir = None` and no `PATH` fallback in `--release` builds).
- **Dual-Layer Redacted Logging:** Local rotating logs (`5 MiB × 5`, 14-day retention) pass through `SanitizingRollingWriter` (idempotent secret/token redaction including quoted values, single-pass quoted/unquoted space-containing path redaction, handle-local `pending_line` isolation with UTF-8 boundary-safe 64 KiB splits, `<= 1024` char cap). Session history defaults to `SessionRamOnly`. See [`PRIVACY.md`](PRIVACY.md).
- **WebView CSP & Supply-Chain Policy:** `withGlobalTauri: false`, `dangerousDisableAssetCspModification: false`, no raw `fs`/`shell` capabilities, `unknown-registry = "deny"`, `unknown-git = "deny"`, `wildcards = "deny"`, and banned crates (`openssl-sys`, `fs2`, `file-rotate`) enforced in [`deny.toml`](deny.toml). Full target CSP policy (`apps/whixpi-desktop/src-tauri/tauri.conf.json`):
  - `default-src 'self'`
  - `base-uri 'self'`
  - `object-src 'none'`
  - `form-action 'self'`
  - `frame-ancestors 'none'`
  - `img-src 'self' data:`
  - `style-src 'self' 'unsafe-inline'` *(retained transparently for Svelte dynamic inline styles)*
  - `font-src 'self'`
  - `script-src 'self'`
  - `media-src 'self' blob:` *(for the local in-memory preview audio player)*
  - `connect-src 'self'` *(current `tauri.conf.json` value for local Tauri asset/IPC compatibility; target tightening is `connect-src 'none'` once WebView IPC is confirmed without `'self'`)*

## Supply-Chain Verification (`SHA-256` + `Minisign`)

### 1. AI Model Downloads
- **Passive formats only:** `.pt`, `.pth`, `.pkl`, `.pickle`, `.ckpt`, and executable/script extensions are strictly rejected.
- **Immutable pinning:** URLs must use HTTPS, allowlisted hosts (plus optional validated HTTPS `hf_endpoint_override`), pre-parse raw-URL escape checks (blocking `\`, control chars, `..`, single/double/nested percent-encoded escapes such as `%252e`/`%25%32%65`/`%252f`/`%255c`/`%2500`), and 40-character Git commit SHAs.
- **Atomic verification:** Downloads stream to `.part` with an exact byte cap, require `2×` free disk space, and verify constant-time `SHA-256` before atomic rename. Unverified local models are blocked unless `allow_unverified_local_models = true` is explicitly set by the user in `security.toml`.
- Verify installed models anytime:
  ```powershell
  whixpi models verify <model-id>
  ```

### 2. Release Binaries & Signed Updates (`SHA-256` + Optional `Ed25519` / `Minisign`)
Official releases publish `SHA256SUMS.txt` alongside release installers and portable archives (`WHIXPI_1.0.0_x64-setup.exe`, `WHIXPI-v1.0.0-windows-x64-portable.zip`; CI workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) names its portable archive `whixpi-<tag>-x86_64-pc-windows-msvc-portable.zip`). When offline `Minisign` signing secrets are configured in CI, `.github/workflows/release.yml` additionally publishes `*.minisig`, `whixpi-release-manifest.json`, and `latest.json`; without signing keys it intentionally omits unsigned signature/updater manifests (*fail-closed*).

```powershell
# 1. Verify SHA-256 digest of a downloaded v1.0.0 release artifact
Get-FileHash -Path ".\WHIXPI_1.0.0_x64-setup.exe" -Algorithm SHA256
Get-FileHash -Path ".\WHIXPI-v1.0.0-windows-x64-portable.zip" -Algorithm SHA256
# Compare the lowercase hash against the matching line in SHA256SUMS.txt

# 2. Verify a Minisign signature (for future releases published with an offline release key)
minisign -V -P "<WHIXPI_MINISIGN_PUBKEY>" -m ".\SHA256SUMS.txt" -x ".\SHA256SUMS.txt.minisig"
minisign -V -P "<WHIXPI_MINISIGN_PUBKEY>" -m ".\whixpi-<tag>-x86_64-pc-windows-msvc-portable.zip" -x ".\whixpi-<tag>-x86_64-pc-windows-msvc-portable.zip.minisig"
```

- **Fail-closed verifier (`whixpi-security::updater`, `crates/whixpi-security/src/updater.rs`):**
  - Enforces **verify-before-parse** order: checks pinned public key (`is_release_pubkey_pinned`), enforces **`MAX_MANIFEST_BYTES = 256 KiB`** (`262,144` bytes) and `MAX_SIGNATURE_BYTES = 16 KiB`, verifies Ed25519 Minisign pre-hashed signature (`allow_legacy = false`) *before* parsing JSON, and deserializes strictly with `#[serde(deny_unknown_fields)]`.
  - Enforces strict **SemVer 2.0.0** precedence and hardcoded anti-downgrade invariant **`ALLOW_DOWNGRADES = false`** (candidate `<=` current never returns an approved manifest).
  - Restricts release and asset URLs strictly to `https://github.com/orcnt/WHIXPI/releases/` with iterative percent-decode checks (`MAX_PERCENT_DECODE_PASSES = 8`), no userinfo, no query/fragment, no IP literals, and no traversal segments.
  - Desktop updater policy (`apps/whixpi-desktop/src-tauri/tauri.conf.json`): `"requireSignedVersion": true`, `"allowDowngrades": false`, and `check_updates_on_start = false`.
- **`v1.0.0` fail-closed state (manual GitHub Releases + `SHA256SUMS.txt`):** `PINNED_RELEASE_PUBKEY` in `crates/whixpi-security/src/updater.rs`, `plugins.updater.pubkey` in `tauri.conf.json`, and the CLI/MCP pin in `crates/whixpi-cli/src/mcp.rs` are intentionally empty (`""`) for `v1.0.0`. Official `v1.0.0` releases are verified via `SHA256SUMS.txt` and upgraded manually from GitHub Releases; unsigned, self-signed, placeholder, or unpinned in-app updates are always rejected fail-closed (`UpdateCheckOutcome::PubkeyNotPinned`). Offline `Minisign` key signing remains optional for future `1.x` releases.

## MCP 6-Switch Policy (17 Tools) & Read-Only `security.toml` Lock

Full specification: [`docs/MCP_REFERENCE.md`](docs/MCP_REFERENCE.md).

- **Separate policy file:** Security settings live in `security.toml`, physically separated from `config.toml`. Only explicit human actions (desktop UI via `save_security_config_human_only` or manual file editing) can write `security.toml`.
- **Reloaded per call:** `whixpi mcp` reloads `security.toml` from disk before every `tools/call` request.
- **Default-closed master switch:** `mcp_enabled = false` blocks **all 17 tools** until a human explicitly enables it.

| Switch | `security.toml` Key | Default | Tools |
| :---: | :--- | :---: | :--- |
| **0 (Master)** | `mcp_enabled` | **`false`** | Gates all **17** tools |
| **1 (`Read`)** | `mcp_allow_read` | `true` *(when master ON)* | `7` (`whixpi_status`, `whixpi_doctor`, `whixpi_probe_media`, `whixpi_models_list`, `whixpi_schema`, `whixpi_query_transcript`, `whixpi_diagnostic_summary`) |
| **2 (`Transcribe`)** | `mcp_allow_transcribe` | `true` *(when master ON)* | `2` (`whixpi_transcribe`, `whixpi_reexport`) |
| **3 (`ConfigGlossary`)** | `mcp_allow_config_glossary` | **`false`** | `2` (`whixpi_config_get`, `whixpi_config_set`) |
| **4 (`ModelManage`)** | `mcp_allow_model_manage` | **`false`** | `3` (`whixpi_models_download`, `whixpi_models_verify`, `whixpi_models_remove`) |
| **5 (`BatchQueue`)** | `mcp_allow_batch_queue` | **`false`** | `1` (`whixpi_batch_transcribe`, 1–25 files, per-item isolation) |
| **6a (`UpdateCheck`)** | `mcp_allow_update_check` | **`false`** | `1` (`whixpi_update_check`, local policy & official Releases URL) |
| **6b (`UpdateApply`)** | `mcp_allow_update_apply` | **`false`** | `1` (`whixpi_update_apply`, `<= 256 MiB`, `Minisign` required) |

- **Filesystem Containment:** `AllowedRootsGuard` uses handle-based `cap-std 4.0.3` (`RUSTSEC-2026-0482`) confinement; empty `allowed_roots` fails closed, and traversal (`..`), NTFS ADS (`:`), UNC/device paths, reserved device names (`CON`, `NUL`, `COM¹`/`LPT³`), and symlinks/junctions are blocked.
- **Privilege-Escalation Lock:** `whixpi_config_set` (and CLI `config set`) refuse `mcp*`, `allowed_root*`, `security*`, `allow_unverified_local_models`, `require_signed_version`, `enable_unsafe_trace`, and `*redact*` keys (exit code `3`). MCP additionally blocks `output_dir_override`, `models_dir`, `hf_endpoint_override`, `check_updates_on_start`, `log_level`, and `history_mode`, and ignores `WHIXPI_MODELS_DIR`, `ORT_DYLIB_PATH`, and `WHIXPI_WHISPER_CLI` overrides.
