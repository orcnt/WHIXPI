# Third-Party Notices (`THIRD_PARTY_NOTICES.md`)

> **Disclaimer:** This document is provided for attribution and transparency and does **not**
> constitute legal advice. Counts and SPDX license expressions below were extracted directly
> from **both** `Cargo.lock` graphs (`Cargo.lock` in the root workspace and the excluded
> `apps/whixpi-desktop/src-tauri/Cargo.lock`) via `cargo metadata --locked`,
> `apps/whixpi-desktop/package-lock.json`, and `crates/whixpi-models/src/catalog.rs` on
> **2026-12-29**. Automated license/advisory enforcement is configured for CI via
> [`.github/workflows/security.yml`](.github/workflows/security.yml) using [`deny.toml`](deny.toml).
> *(Audit tooling note: `cargo-deny` CLI is not installed in the local Windows audit environment;
> both `Cargo.lock` graphs were verified locally via `cargo metadata --locked` and PowerShell
> license inspection, yielding **`0` GPL / AGPL / SSPL / CPAL / LGPL / closed-source** crates on
> `x86_64-pc-windows-msvc`.)*

---

## Zero-Bundling Guarantee (Source Repository)

WHIXPI's MIT-licensed **source repository**:

- Embeds **zero** AI model weights (`.onnx`, `.gguf`, `.bin`, `.safetensors`, `.pt`, `.pth`, `.pkl`, `.ckpt`),
- Embeds **zero** `FFmpeg` binaries or libraries,
- Embeds **zero** proprietary GPU/runtime DLLs (`CUDA`, `cuBLAS`, `cuDNN`, `DirectML.dll`),
- Embeds **zero** `onnxruntime.dll` binaries (see Section 6 for the optional official Microsoft MIT `onnxruntime.dll` packaged in portable Windows release archives).

All downloadable models and optional external runtimes listed in Sections 5 and 6 remain
governed solely by their respective upstream licenses and are never covered by WHIXPI's MIT license.

---

## 1. Dependency & Copyleft Audit Summary

| Scope | Target / Scope | External Packages | Missing License | Non-Registry Sources | GPL / AGPL / SSPL / CPAL / LGPL / Closed-Source | Reciprocal `MPL-2.0` (Unmodified) |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| Root Cargo workspace (15 MIT crates) | `x86_64-pc-windows-msvc` | **264** (`248` non-dev, `16` dev-only) | `0` | `0` | **`0`** | `17` |
| Root Cargo workspace (all platforms in `Cargo.lock`) | Unfiltered lockfile | `326` | `0` | `0` | `0` elected *(see `r-efi` note)* | `17` |
| Tauri desktop (`src-tauri`, 1 MIT crate) | `x86_64-pc-windows-msvc` | **342** (`342` non-dev, `0` dev-only) | `0` | `0` | **`0`** | `5` |
| Tauri desktop (all platforms in `Cargo.lock`) | Unfiltered lockfile | `536` | `0` | `0` | `0` elected *(see `r-efi` note)* | `5` |
| **Combined unique Rust crates** | **`x86_64-pc-windows-msvc`** | **`405`** (`201` shared) | **`0`** | **`0`** | **`0`** | **`21`** |
| Desktop frontend (`package-lock.json`) | Runtime + dev/build | **138** (`3` runtime, `135` dev) | `0` | — | **`0`** | `12` *(dev-only `lightningcss`)* |

- **No banned crates present:** `openssl-sys`, `fs2`, and `file-rotate` (banned in `deny.toml`) are absent from both Cargo dependency graphs.
- **Disjunctive `r-efi` note (non-Windows lockfile only):** `r-efi 7.2.0` (root) and `r-efi 5.3.0`, `7.2.0` (Tauri) appear in unfiltered cross-platform `Cargo.lock` metadata under `MIT OR Apache-2.0 OR LGPL-2.1-or-later`. They are **not** included in the `x86_64-pc-windows-msvc` target graph and, where present in cross-platform resolution, are elected under `MIT` or `Apache-2.0` (never `LGPL-2.1-or-later`).
- **Stale entries removed:** Prior draft notices mentioned `ffmpeg-sidecar`, `akana-core`, `abece`, `subtitler`, `rmcp`, `Paraglide JS`, and `@tanstack/virtual`, none of which are dependencies of this repository. (`zeroize` *is* present transitively in the Cargo graphs.)

---

## 2. Exact Rust License Distribution (`x86_64-pc-windows-msvc`)

All **405** unique external crates resolved across the root workspace and `src-tauri` on `x86_64-pc-windows-msvc` satisfy `deny.toml`:

| Count | SPDX License Expression |
| :---: | :--- |
| 192 | `MIT OR Apache-2.0` |
| 78 | `MIT` |
| 36 | `Apache-2.0 OR MIT` |
| 21 | `MPL-2.0` *(file-level reciprocal; unmodified — see Section 3.3)* |
| 18 | `Unicode-3.0` |
| 9 | `MIT/Apache-2.0` |
| 7 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| 4 | `Apache-2.0` |
| 4 | `Unlicense OR MIT` *(elected under `MIT`)* |
| 4 | `Unlicense/MIT` *(elected under `MIT`)* |
| 3 | `BSD-3-Clause` |
| 3 | `ISC` |
| 3 | `MIT OR Apache-2.0 OR Zlib` |
| 2 | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| 2 | `Apache-2.0 OR ISC OR MIT` |
| 2 | `CC0-1.0 OR MIT-0 OR Apache-2.0` *(elected under `Apache-2.0`)* |
| 2 | `MIT OR Zlib OR Apache-2.0` |
| 2 | `Zlib` |
| 2 | `Zlib OR Apache-2.0 OR MIT` |
| 1 | `0BSD OR Apache-2.0` *(elected under `Apache-2.0`)* |
| 1 | `0BSD OR MIT OR Apache-2.0` *(elected under `MIT` or `Apache-2.0`)* |
| 1 | `Apache-2.0 / MIT` |
| 1 | `Apache-2.0 AND ISC` (`ring 0.17.14`) |
| 1 | `Apache-2.0 AND MIT` (`dpi 0.1.2`) |
| 1 | `Apache-2.0 OR BSL-1.0` (`ryu 1.0.23`) |
| 1 | `Apache-2.0 WITH LLVM-exception` (`winx 0.36.5`) |
| 1 | `BSD-3-Clause AND MIT` (`brotli 9.1.6`) |
| 1 | `BSD-3-Clause/MIT` (`brotli-decompressor 6.4.2`) |
| 1 | `ISC AND (Apache-2.0 OR ISC)` (`aws-lc-rs 1.20.0`) |
| 1 | `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)` (`aws-lc-sys 0.48.0`) |
| **405** | **Total unique external crates (`x86_64-pc-windows-msvc`)** |

*(In unfiltered cross-platform lockfile metadata, `webpki-root-certs 1.0.12` is also present under `CDLA-Permissive-2.0`.)*

---

## 3. Direct Rust Dependencies & Notable Attributions

### 3.1 Root Workspace Direct External Dependencies (31)

| Crate | Version | License |
| :--- | :--- | :--- |
| `cap-std` | `4.0.3` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `chrono` | `0.4.46` | `MIT OR Apache-2.0` |
| `clap` | `4.6.10` | `MIT OR Apache-2.0` |
| `csv` | `1.4.0` | `Unlicense/MIT` |
| `directories` | `6.0.0` | `MIT OR Apache-2.0` |
| `dunce` | `1.0.5` | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| `fs4` | `1.1.1` | `MIT OR Apache-2.0` |
| `futures-util` | `0.3.34` | `MIT OR Apache-2.0` |
| `hex` | `0.4.3` | `MIT OR Apache-2.0` |
| `minisign-verify` | `0.3.2` | `MIT` |
| `ort` | `2.0.0-rc.15` | `MIT OR Apache-2.0` |
| `parking_lot` | `0.13.0` | `MIT OR Apache-2.0` |
| `quick-xml` | `0.43.0` | `MIT` |
| `regex` | `1.13.2` | `MIT OR Apache-2.0` |
| `reqwest` | `0.13.5` | `MIT OR Apache-2.0` |
| `rubato` | `5.2.0` | `MIT OR Apache-2.0` |
| `schemars` | `1.2.3` | `MIT` |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` |
| `sha2` | `0.11.3` | `MIT OR Apache-2.0` |
| `symphonia` | `0.6.1` | `MPL-2.0` |
| `thiserror` | `2.0.27` | `MIT OR Apache-2.0` |
| `tokio` | `1.55.1` | `MIT` |
| `toml` | `1.2.3+spec-1.1.0` | `MIT OR Apache-2.0` |
| `tracing` | `0.1.45` | `MIT` |
| `tracing-subscriber` | `0.3.24` | `MIT` |
| `unicode-normalization` | `0.1.26` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `url` | `2.5.9` | `MIT OR Apache-2.0` |
| `uuid` | `1.30.0` | `Apache-2.0 OR MIT` |
| `windows-sys` | `0.52.0`, `0.61.2`, `0.101.0` | `MIT OR Apache-2.0` |
| `zip` | `9.10.1` | `MIT` |

### 3.2 Tauri Desktop Direct External Dependencies (10)

| Crate | Version | License |
| :--- | :--- | :--- |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` |
| `tauri` | `2.13.1` | `Apache-2.0 OR MIT` |
| `tauri-plugin-dialog` | `2.9.0` | `Apache-2.0 OR MIT` |
| `tauri-plugin-opener` | `2.7.3` | `Apache-2.0 OR MIT` |
| `tauri-plugin-updater` | `2.14.1` | `Apache-2.0 OR MIT` |
| `tauri-plugin-window-state` | `2.5.1` | `Apache-2.0 OR MIT` |
| `tokio` | `1.55.1` | `MIT` |
| `tracing` | `0.1.45` | `MIT` |
| `uuid` | `1.30.0` | `Apache-2.0 OR MIT` |

*(Dev-only root test dependencies include `proptest 1.12.0` and `tempfile 3.27.0`, both `MIT OR Apache-2.0`.)*

### 3.3 `MPL-2.0` Unmodified Crate Dependencies (21 on Windows, 6 Crate Families)

These dependencies carry the file-level reciprocal **Mozilla Public License 2.0 (`MPL-2.0`)**. WHIXPI uses them strictly as unmodified crates from `crates.io`; their source code remains available from their upstream repositories:

- **Audio decoding (`symphonia 0.6.1`, 16 crates):** `symphonia`, `symphonia-bundle-flac`, `symphonia-bundle-mp3`, `symphonia-codec-aac`, `symphonia-codec-adpcm`, `symphonia-codec-alac`, `symphonia-codec-pcm`, `symphonia-codec-vorbis`, `symphonia-common`, `symphonia-core`, `symphonia-format-caf`, `symphonia-format-isomp4`, `symphonia-format-mkv`, `symphonia-format-ogg`, `symphonia-format-riff`, `symphonia-metadata` — https://github.com/pdeljanov/Symphonia
- **Path lookup:** `option-ext 0.2.0` — https://github.com/soc/option-ext.git
- **Tauri / WebView CSS tooling (4 crates):**
  - `cssparser 0.38.0`, `cssparser-macros 0.7.1` — https://github.com/servo/rust-cssparser
  - `selectors 0.41.0` — https://github.com/servo/stylo
  - `dtoa-short 0.3.5` — https://github.com/upsuper/dtoa-short

### 3.4 Notable Permissive Transitive Notices (`Apache-2.0`, `BSD-3-Clause`, `ISC`, `Unicode-3.0`, `Zlib`)

- **TLS / Cryptography:**
  - `aws-lc-rs 1.20.0` (`ISC AND (Apache-2.0 OR ISC)`) and `aws-lc-sys 0.48.0` (`ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)`) — https://github.com/aws/aws-lc-rs (includes AWS-LC / OpenSSL-derived attribution notices preserved in the upstream crate).
  - `ring 0.17.14` (`Apache-2.0 AND ISC`) — https://github.com/briansmith/ring.
  - `rustls 0.23.49`, `hyper-rustls 0.27.11` (`Apache-2.0 OR ISC OR MIT`); `rustls-webpki 0.103.17`, `untrusted 0.9.0`, `libloading 0.9.1` (`ISC`); `subtle 2.6.1` (`BSD-3-Clause`).
- **`Apache-2.0` only:** `borsh-derive 1.9.0`, `sync_wrapper 1.0.3`, `tao 0.38.0`, `zopfli 0.8.4`.
- **`Apache-2.0 WITH LLVM-exception`:** `winx 0.36.5`.
- **`BSD-3-Clause` / mixed:** `alloc-no-stdlib 3.0.0`, `alloc-stdlib 0.3.0`, `subtle 2.6.1` (`BSD-3-Clause`); `brotli 9.1.6` (`BSD-3-Clause AND MIT`); `brotli-decompressor 6.4.2` (`BSD-3-Clause/MIT`); `dpi 0.1.2` (`Apache-2.0 AND MIT`).
- **`Zlib`:** `foldhash 0.2.0`, `zlib-rs 0.6.10`.
- **`Unicode-3.0` (20 crates incl. `AND`):** `unicode-ident 1.0.27`, `unicode-normalization 0.1.26` (`(MIT OR Apache-2.0) AND Unicode-3.0`), plus `icu_collections`, `icu_locale_core`, `icu_normalizer`, `icu_normalizer_data`, `icu_properties`, `icu_properties_data`, `icu_provider` (`2.4.0`), `litemap 0.8.3`, `potential_utf 0.1.6`, `tinystr 0.8.5`, `writeable 0.6.4`, `yoke 0.8.4`, `yoke-derive 0.8.4`, `zerofrom 0.1.8`, `zerofrom-derive 0.1.8`, `zerotrie 0.2.5`, `zerovec 0.11.9`, `zerovec-derive 0.11.7`.
- **Full upstream license texts** for all Cargo crates are published in each crate's package tarball on `crates.io` and preserved inside the Cargo registry cache (`LICENSE*`, `NOTICE*`).

---

## 4. Desktop Frontend npm Dependencies (`apps/whixpi-desktop/package-lock.json`)

**Total resolved entries (excluding root):** `138` (`3` runtime, `135` dev/build; `0` missing licenses; `0` GPL/AGPL/SSPL/CPAL/LGPL).

| Count | License | Scope |
| :---: | :--- | :--- |
| 115 | `MIT` | dev/build |
| 12 | `MPL-2.0` | dev/build (`lightningcss 1.33.0` + 11 optional platform binaries) |
| 4 | `Apache-2.0` | dev/build (incl. `typescript 5.9.3`) |
| 2 | `MIT OR Apache-2.0` | runtime (`@tauri-apps/plugin-dialog 2.9.0`, `@tauri-apps/plugin-opener 2.7.3`) |
| 1 | `Apache-2.0 OR MIT` | runtime (`@tauri-apps/api 2.13.0`) |
| 1 | `0BSD` | dev/build optional (`tslib 2.8.1` under `@tailwindcss/oxide-wasm32-wasi`) |
| 1 | `BSD-3-Clause` | dev/build (`source-map-js 1.3.0`) |
| 1 | `BlueOak-1.0.0` | dev/build (`graceful-fs 4.2.12`) |
| 1 | `ISC` | dev/build (`picocolors 1.1.1`) |

- **Direct runtime packages:** `@tauri-apps/api 2.13.0`, `@tauri-apps/plugin-dialog 2.9.0`, `@tauri-apps/plugin-opener 2.7.3`.
- **Direct dev packages:** `svelte 5.63.0` (`MIT`), `tailwindcss 4.3.5` (`MIT`), `@tailwindcss/vite 4.3.5` (`MIT`), `@sveltejs/vite-plugin-svelte 5.1.1` (`MIT`), `svelte-check 4.8.2` (`MIT`), `typescript 5.9.3` (`Apache-2.0`), `vite 6.4.6` (`MIT`).

---

## 5. Optional Downloaded AI Models (NOT Bundled in Repository or Installer)

WHIXPI does **not** embed, mirror, convert, or redistribute AI model weights. When a user
explicitly downloads a model directly from its pinned upstream commit URL, that model remains
governed solely by its own license (see also [`MODEL_LICENSES.md`](MODEL_LICENSES.md)):

### 5.1 `qitv-asr-tr-parakeet` — Default CPU ASR (`CC-BY-4.0`, Green Badge)
- **Title:** QiTV ASR TR Parakeet TDT 0.6B (INT8 ONNX)
- **Authors:** `ozankaraali` (QiTV fine-tune & export); base model by **NVIDIA**
- **Source:** https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet (pinned commit `5f2c263bbf0305e900204fe1e903884edf8c9913`)
- **Upstream Base Model:** `nvidia/parakeet-tdt-0.6b-v3` (`CC-BY-4.0`) — https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3
- **License:** Creative Commons Attribution 4.0 International (`CC-BY-4.0`) — https://creativecommons.org/licenses/by/4.0/
- **Changes / Attribution Notes:** Modified from `nvidia/parakeet-tdt-0.6b-v3` with a custom 2,048-token Turkish/English SentencePiece vocabulary, Turkish+English fine-tuning, and INT8 ONNX export. No endorsement by upstream authors or NVIDIA is implied, and no additional DRM or restrictive terms are imposed on the model.

### 5.2 `bitig-large-v1.0-q5_0` — Optional High-Accuracy GPU ASR (`Apache-2.0`, Green Badge)
- **Title:** Bitig Large v1.0 (GGML `q5_0`)
- **Authors:** `turkish-sa-asr`; base model `openai/whisper-large-v3` (GitHub `openai/whisper`: `MIT`; Hugging Face card: `Apache-2.0`)
- **Source:** https://huggingface.co/turkish-sa-asr/bitig-large-v1.0 (pinned commit `6c33b0f0d82c4822eaf6ec9258ef37c494d85ec3`)
- **License:** `Apache-2.0` — https://www.apache.org/licenses/LICENSE-2.0
- **Modification & Upstream `NOTICE` Requirement:** Quantized to GGML `q5_0` (`ggml-bitig-large-v1.0-q5_0.bin`). Per the upstream `NOTICE` file (**Common Voice 27 / Mozilla Data Collective** terms), outputs generated by this model should be disclosed to end users as **machine-generated** (*makine üretimi*). Retain upstream copyright, license, and `NOTICE` files if redistributing model weights.

### 5.3 `omniasr-ctc-300m-int8` — Default Forced Aligner (`Apache-2.0`, Green Badge)
- **Title:** OmniASR CTC 300M Forced Aligner (INT8 ONNX)
- **Authors:** `SajayR`; base model Meta `omniASR-CTC-300M` (`Apache-2.0`)
- **Source:** https://huggingface.co/SajayR/omniasr-ctc-300m-forced-aligner (pinned commit `3bf7ccf2e5215a7ae70e3d64442732c6cbdde945`)
- **License:** `Apache-2.0` — https://www.apache.org/licenses/LICENSE-2.0
- **Changes / Attribution Notes:** INT8 ONNX quantized derivative of Meta `omniASR-CTC-300M` (`Apache-2.0`). Replaces the non-commercial `mms-300m` (`CC-BY-NC-4.0`) aligner lineage; retain Meta's upstream copyright and any `NOTICE` file if redistributing weights.

### 5.4 `nizarcan-parakeet-tr-en-0.6b` — Optional Fast GPU TR+EN ASR (`NVIDIA Open Model License (2025-10-24)`, Yellow Badge)
- **Title:** Parakeet Unified TR-EN 0.6B (`Q8_0` GGUF)
- **Authors:** `nizarcan`; base model `nvidia/parakeet-unified-en-0.6b`
- **Source:** https://huggingface.co/nizarcan/parakeet-unified-tr-en-0.6b (pinned commit `8ba00597f88b7fd4f341d7406668e995e9e6a8d3`)
- **License:** **NVIDIA Open Model License Agreement (Last Modified October 24, 2025)** — https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/
- **Referenced Terms:** **NVIDIA Trustworthy AI Terms (Last Modified June 27, 2024)** — https://www.nvidia.com/en-us/agreements/trustworthy-ai/terms/
- **Important Legal Distinction (NOT OSI Open Source):**
  - This model is **optional** and gated behind explicit user license acceptance (`--accept-license` / Yellow Badge modal) before download.
  - Commercial use and derivative models are permitted under NVIDIA's agreement, and NVIDIA claims no ownership over generated transcripts/outputs.
  - **Trustworthy AI restrictions:** Prohibits illegal surveillance, unauthorized biometric data collection/processing, illegal harassment/abuse/threatening/bullying, and intentionally misleading or deceiving others. External terms may be updated unilaterally by NVIDIA; bypassing safety guardrails triggers automatic termination; indemnification applies to the user's own use/distribution.
  - **Training data attribution note:** Per the upstream Hugging Face card, fine-tuning data includes `CC BY 3.0`, `CC0`, and `CC BY 4.0` components (`YODAS`, `Common Voice`, `FLEURS`).
  - **If a third party redistributes the model weights directly** (WHIXPI does **not**), Section 3 of the NVIDIA agreement requires delivering a full copy of the agreement and a `Notice` file containing verbatim:
    > `Licensed by NVIDIA Corporation under the NVIDIA Open Model License`

### 5.5 `silero-vad-v6.2` — Voice Activity Detection (`MIT`, Green Badge)
- **Source:** https://github.com/snakers4/silero-vad (pinned commit `be95df9152c0d7618fa1edfeb296fc3dae32376f`, tag `v6.2`)
- **License:** `MIT`

### 5.6 `demucs-v4-mit` — Vocal Separation (`MIT`, Green Badge — Currently Fail-Closed)
- **Upstream Source:** https://github.com/facebookresearch/demucs (`Copyright (c) Meta Platforms, Inc. and affiliates.`)
- **License:** `MIT`
- **Status (`v1.0.0`):** Intentionally left unpinned (`PENDING_SHA256`, `bytes: 0`) in `crates/whixpi-models/src/catalog.rs` and cannot be downloaded (`"Yakında"` / `"Coming Soon"` in UI) until an official clean MIT ONNX export is published and pinned with an exact byte length and `SHA-256` digest.

---

## 6. External Runtimes & Portable Package Binary Notices

| Component | Upstream Repository | License | How WHIXPI Interacts |
| :--- | :--- | :--- | :--- |
| **`whisper.cpp`** (`whisper-cli`) | https://github.com/ggml-org/whisper.cpp | `MIT` (`Copyright (c) 2023-2026 The ggml authors`); Windows CUDA 12.4 archive includes NVIDIA CUDA 12.4 runtime DLLs under NVIDIA's upstream EULA | **Not bundled in repository or default installers.** Optionally installed on explicit human desktop GUI action (never via MCP) from pinned official `ggml-org/whisper.cpp` `b5907` GitHub Releases with exact byte-size + `SHA-256` verification and strict allowlist extraction (`whisper-bin-x64.zip` pure MIT CPU or `whisper-bin-win-cuda-12.4.0-x64.zip` CUDA 12.4 on NVIDIA GPUs). Invoked strictly as an external subprocess. |
| **`transcribe.cpp`** (`transcribe-cli`) | https://github.com/anomalyco/transcribe.cpp | `MIT` | Optional user-supplied external CLI subprocess for GGUF RNN-T models (e.g., `nizarcan-parakeet-tr-en-0.6b`). Not bundled. |
| **`ONNX Runtime`** (`onnxruntime.dll`) | https://github.com/microsoft/onnxruntime | `MIT` (`Copyright (c) Microsoft Corporation`) | **Not embedded in source repository.** Loaded dynamically at runtime via `ort` (`load-dynamic`) from the trusted directory beside the binary (`ORT_DYLIB_PATH` is ignored in MCP mode). Official Windows Setup and Portable release packages include the SHA-256-verified official Microsoft MIT `onnxruntime.dll v1.31.1` (`+ onnxruntime_providers_shared.dll`, `ORT-LICENSE.txt`, `ORT-ThirdPartyNotices.txt`). |
| **`FFmpeg`** (`ffmpeg` / `ffprobe`) | https://www.ffmpeg.org/legal.html | **`LGPL-2.1+`** (default) or **`GPL-2.0+`** (if built with `--enable-gpl`) | **Never bundled.** Invoked strictly as an optional user-installed external process with `-nostdin -hide_banner -loglevel error -protocol_whitelist file,pipe`. Separate process boundary; users are responsible for the license and codec terms of the `FFmpeg` build they install. |
| **GPU SDK DLLs** (`CUDA`, `cuBLAS`, `cuDNN`, `DirectML.dll`) | Vendor EULAs | Proprietary vendor EULAs | **Never bundled** in this MIT repository or default installers. *(If the user explicitly installs the optional `whisper.cpp b5907` CUDA 12.4 archive via the desktop GUI, NVIDIA CUDA 12.4 runtime DLLs — `cudart64_12.dll`, `cublas64_12.dll`, `cublaslt64_12.dll`, `nvrtc64_120_0.dll`, `nvrtc-builtins64_124.dll`, `nvblas64_12.dll` — are downloaded directly from the official upstream GitHub release under NVIDIA's terms.)* |
