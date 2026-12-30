# Privacy Policy (`PRIVACY.md`)

**Short version:** WHIXPI collects **zero** data. Everything runs 100% locally on your machine.

## 1. Zero Telemetry, Zero Analytics & Zero Listening Ports
- WHIXPI does not include Sentry, Google Analytics, PostHog, Mixpanel, or any telemetry SDK.
- ONNX Runtime telemetry is explicitly disabled at initialization (`with_telemetry(false)`).
- No usage statistics, audio files, transcripts, filenames, file paths, custom glossaries,
  hardware IDs, or crash dumps are ever sent to the authors or any third party.
- **Zero WHIXPI listening ports:** Neither `whixpi.exe` (CLI / `serve-ipc` / `mcp`) nor
  `whixpi-desktop.exe` opens any TCP listening port or UDP socket (`0` TCP, `0` UDP).
  *(Transparency note for Windows desktop: the OS-provided Chromium/WebView2 child process
  `msedgewebview2.exe` used to render the local UI may open ephemeral high UDP sockets with `0`
  TCP listening ports as standard WebView2 runtime behavior; WHIXPI itself never binds a network
  server.)*

## 2. Network Requests (User-Initiated Only)
WHIXPI makes network connections **only** when you explicitly trigger a model or optional runtime
download in the UI/CLI:
1. **Model Download:** Connects over HTTPS to allowlisted hosts (`huggingface.co`, `*.hf.co`,
   `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`,
   `raw.githubusercontent.com`, or an explicitly user-configured HTTPS `HF_ENDPOINT` mirror).
   Those hosts receive standard HTTP metadata (such as your IP address) under their own privacy
   policies.
2. **Optional Managed `whisper.cpp` Engine Download (Desktop GUI Only):** When you explicitly
   install the High-Accuracy Pack or click **Install Engine** for `bitig-large-v1.0-q5_0` in the
   desktop `Models` tab, WHIXPI downloads the cryptographically pinned official
   `ggml-org/whisper.cpp` `b5907` Windows archive from `github.com` /
   `release-assets.githubusercontent.com` (`whisper-bin-win-cuda-12.4.0-x64.zip`, ~`701.5 MiB`
   with NVIDIA CUDA 12.4 runtime DLLs on NVIDIA GPUs, or pure-MIT `whisper-bin-x64.zip`,
   ~`8.74 MiB` on CPU-only machines), verifies exact byte length and `SHA-256`, and extracts only
   allowlisted runtime files (`whisper-cli.exe` and required DLLs). This download is never
   triggered automatically and is completely unavailable to MCP / AI clients.
3. **Update Check (`v1.0.0` Fail-Closed, Zero Automatic Requests):** WHIXPI never performs
   background or startup update checks (`check_updates_on_start = false`). In `v1.0.0`, both
   the desktop update check and `whixpi_update_check` make **no** automatic network requests:
   they return the local update policy and the official GitHub Releases link
   (`https://github.com/orcnt/WHIXPI/releases/`). Cryptographic manifest verification via
   `whixpi-security::updater` (Minisign Ed25519) activates only after an offline release public
   key is pinned and only upon explicit user action.

Once models are downloaded, WHIXPI works 100% offline.

## 3. Local Logs & Processing History
- **History:** Defaults to **RAM-only (session-only)** — zero history is written to disk when
  the application closes. An optional local recent-list (metadata only, max 20 entries, never
  transcript text) can be enabled in Settings.
- **Logs:** Stored exclusively on your local machine in a user-only ACL folder, rotated at
  5 MiB x 5 (auto-pruned after 14 days), and passed through a dual-layer allowlist + redaction
  filter (`SanitizingRollingWriter`) that strips user names, file paths, tokens, and transcripts.
- **Diagnostic Bundle:** Always displayed in full preview for your review before you choose
  whether to copy or save it.
