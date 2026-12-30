# Model Licenses (`MODEL_LICENSES.md`)

WHIXPI source code is MIT-licensed and contains **zero** embedded AI model weights.
Users download models locally on demand from pinned, immutable Git commit URLs verified by exact
byte length and `SHA-256`. Each model is classified with a transparent badge:

| Badge | Meaning |
| --- | --- |
| Green | Permissive open-source license (`MIT`, `Apache-2.0`, `CC-BY-4.0`) — commercial and personal use allowed with attribution. |
| Yellow | Custom open-model license with additional upstream terms — requires explicit user acceptance (`--accept-license` or confirmation modal) before download. |

## Catalog Entries (`v1.0.0` — 6 Built-in Models)

These **6** entries match `crates/whixpi-models/src/catalog.rs` (`builtin_catalog()`) exactly:

| # | Model ID | Display Name | Role | License | Badge | Size | Min. VRAM | Status (`v1.0.0`) |
| :-: | :--- | :--- | :--- | :--- | :---: | ---: | :---: | :--- |
| 1 | `silero-vad-v6.2` | Silero VAD v6.2 | VAD | `MIT` | Green | `2.22 MiB` (`2,327,524` B) | `0 MB` (CPU) | Pinned · Starter Pack |
| 2 | `qitv-asr-tr-parakeet` | QiTV ASR TR Parakeet TDT 0.6B (INT8 ONNX) | ASR | `CC-BY-4.0` | Green | `646.86 MiB` (`678,279,354` B) | `0 MB` (CPU) | Pinned · Starter Pack (base: `nvidia/parakeet-tdt-0.6b-v3`, `CC-BY-4.0`) |
| 3 | `bitig-large-v1.0-q5_0` | Bitig Large v1.0 (GGML q5_0) | ASR | `Apache-2.0` | Green | `1,031.06 MiB` (`1,081,140,203` B) | `2048 MB` | Pinned · High-Accuracy Pack / Optional GPU (base: `openai/whisper-large-v3`, `MIT` / HF card `Apache-2.0`; see CV27 notice below) |
| 4 | `omniasr-ctc-300m-int8` | OmniASR CTC 300M Forced Aligner (INT8 ONNX) | Aligner | `Apache-2.0` | Green | `349.84 MiB` (`366,832,416` B) | `0 MB` (CPU) | Pinned · Starter Pack (base: Meta `omniASR-CTC-300M`, `Apache-2.0`) |
| 5 | `demucs-v4-mit` | Demucs v4 htdemucs (MIT ONNX) | Vocal | `MIT` | Green | `PENDING_SHA256` (`0` B pinned; est. `~288.9 MiB`) | `3072 MB` | **Fail-Closed / Not Downloadable (`"Yakında"`)** — awaiting clean MIT ONNX export & SHA-256 pin |
| 6 | `nizarcan-parakeet-tr-en-0.6b` | Parakeet Unified TR-EN 0.6B (Q8_0 GGUF) | ASR | `NVIDIA-Open-Model-2025-10-24` | **Yellow** | `697.48 MiB` (`731,357,952` B) | `1536 MB` | Pinned · Optional GPU, explicit user consent required |

### Notes & Upstream Attributions
- **`silero-vad-v6.2`:** `snakers4/silero-vad` tag `v6.2`, `MIT`.
- **`qitv-asr-tr-parakeet`:** `ozankaraali/qitv-asr-tr-parakeet`, `CC-BY-4.0`; derived from `nvidia/parakeet-tdt-0.6b-v3` (`CC-BY-4.0`, verified directly on Hugging Face).
- **`bitig-large-v1.0-q5_0`:** `turkish-sa-asr/bitig-large-v1.0`, `Apache-2.0`; fine-tuned from base model `openai/whisper-large-v3` (`MIT` / HF card `Apache-2.0`). Per the upstream Common Voice 27 / Mozilla Data Collective `NOTICE`, outputs should be disclosed as machine-generated (*makine üretimi*).
- **`omniasr-ctc-300m-int8`:** `SajayR/omniasr-ctc-300m-forced-aligner`, `Apache-2.0`; quantized derivative of Meta `omniASR-CTC-300M` (`Apache-2.0`).
- **`demucs-v4-mit`:** Upstream `facebookresearch/demucs` (`MIT`). Intentionally carries `PENDING_SHA256` and `bytes: 0` in `v1.0.0` (`is_pinned() == false`), so it cannot be downloaded and appears disabled as `"Yakında"` / `"Coming Soon"` in the desktop UI until an official clean MIT ONNX export is published and pinned.
- **`nizarcan-parakeet-tr-en-0.6b`:** `nizarcan/parakeet-unified-tr-en-0.6b`, **NVIDIA Open Model License Agreement (Oct 24, 2025)** subject to NVIDIA Trustworthy AI Terms (not OSI open source; not covered by WHIXPI's MIT license).

See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) and [`NOTICE`](NOTICE) for full pinned commit SHAs, legal notices, and external runtime attributions.
