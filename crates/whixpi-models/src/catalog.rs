use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use whixpi_security::is_valid_sha256_hex;

/// Built-in model catalog schema version.
pub const CATALOG_VERSION: u32 = 1;

/// Placeholder 40-char commit SHA used until Phase 0 populates live verified Git commits.
/// `download_model` strictly refuses to fetch any file carrying this sentinel.
pub const PENDING_COMMIT_SHA: &str = "0000000000000000000000000000000000000000";

/// Placeholder 64-char SHA-256 digest used until Phase 0 populates live verified hashes.
/// `download_model` strictly refuses to fetch any file carrying this sentinel.
pub const PENDING_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LicenseBadge {
    Green,
    Yellow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelFileSpec {
    pub relative_path: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

impl ModelFileSpec {
    /// Returns `true` only when size, SHA-256, and commit URL are pinned to real non-placeholder values.
    #[must_use]
    pub fn is_pinned(&self) -> bool {
        self.bytes > 0
            && is_valid_sha256_hex(&self.sha256)
            && !self.sha256.eq_ignore_ascii_case(PENDING_SHA256)
            && !self.url.contains(PENDING_COMMIT_SHA)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub kind: String,
    pub license_id: String,
    pub badge: LicenseBadge,
    pub min_free_vram_mb: u64,
    pub files: Vec<ModelFileSpec>,
}

impl ModelCatalogEntry {
    /// Returns `true` when every file in the catalog entry carries real pinned metadata.
    #[must_use]
    pub fn is_pinned(&self) -> bool {
        !self.files.is_empty() && self.files.iter().all(ModelFileSpec::is_pinned)
    }

    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        self.files
            .iter()
            .fold(0u64, |acc, f| acc.saturating_add(f.bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelStatus {
    pub id: String,
    pub display_name: String,
    pub kind: String,
    pub license_id: String,
    pub badge: LicenseBadge,
    pub installed: bool,
    pub verified: bool,
    /// `true` when every file in the catalog entry carries live pinned size, commit SHA, and SHA-256.
    #[serde(default)]
    pub pinned: bool,
    pub total_bytes: u64,
}

/// Returns the green-licensed, cryptographically pinned starter pack model IDs.
///
/// None of these entries require Yellow license acceptance.
#[must_use]
pub fn starter_pack_ids() -> &'static [&'static str] {
    &[
        "silero-vad-v6.2",
        "qitv-asr-tr-parakeet",
        "omniasr-ctc-300m-int8",
    ]
}

/// Returns the green-licensed, cryptographically pinned high-accuracy pack model IDs
/// (`Silero VAD + Bitig Large v1.0 + OmniASR CTC 300M`).
#[must_use]
pub fn high_accuracy_pack_ids() -> &'static [&'static str] {
    &[
        "silero-vad-v6.2",
        "bitig-large-v1.0-q5_0",
        "omniasr-ctc-300m-int8",
    ]
}

/// Returns the 6 curated v1.0 catalog entries.
///
/// 5 of 6 models carry live-verified immutable 40-char Git commit SHAs, exact byte sizes,
/// and SHA-256 digests fetched directly from upstream Hugging Face / GitHub repositories.
/// `demucs-v4-mit` remains fail-closed (`PENDING_SHA256`) until our clean MIT ONNX release is published.
#[must_use]
pub fn builtin_catalog() -> Vec<ModelCatalogEntry> {
    vec![
        // 1. Silero VAD v6.2 — MIT (Green), 2.22 MiB FP32 ONNX (0 MB VRAM).
        //    Commit verified from `snakers4/silero-vad` tag `v6.2`.
        ModelCatalogEntry {
            id: "silero-vad-v6.2".to_string(),
            display_name: "Silero VAD v6.2".to_string(),
            kind: "vad".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![ModelFileSpec {
                relative_path: "silero_vad.onnx".to_string(),
                url: "https://raw.githubusercontent.com/snakers4/silero-vad/be95df9152c0d7618fa1edfeb296fc3dae32376f/src/silero_vad/data/silero_vad.onnx".to_string(),
                bytes: 2_327_524,
                sha256: "1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3".to_string(),
            }],
        },
        // 2. QiTV ASR TR Parakeet TDT 0.6B INT8 ONNX — CC-BY-4.0 (Green), CPU-friendly (~646.86 MiB).
        //    Commit `5f2c263bbf0305e900204fe1e903884edf8c9913` verified live on Hugging Face.
        ModelCatalogEntry {
            id: "qitv-asr-tr-parakeet".to_string(),
            display_name: "QiTV ASR TR Parakeet TDT 0.6B (INT8 ONNX)".to_string(),
            kind: "asr".to_string(),
            license_id: "CC-BY-4.0".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![
                ModelFileSpec {
                    relative_path: "encoder.int8.onnx".to_string(),
                    url: "https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet/resolve/5f2c263bbf0305e900204fe1e903884edf8c9913/onnx/encoder.int8.onnx".to_string(),
                    bytes: 667_923_028,
                    sha256: "c497a03ee7b54470abc69f09b4885292a6dde2d16f2b887fc7219166f496367b".to_string(),
                },
                ModelFileSpec {
                    relative_path: "decoder.int8.onnx".to_string(),
                    url: "https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet/resolve/5f2c263bbf0305e900204fe1e903884edf8c9913/onnx/decoder.int8.onnx".to_string(),
                    bytes: 7_913_112,
                    sha256: "732acc29c3b08860e0f1487da8f85fa28cf09f6166033d980cb26d16a309b369".to_string(),
                },
                ModelFileSpec {
                    relative_path: "joiner.int8.onnx".to_string(),
                    url: "https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet/resolve/5f2c263bbf0305e900204fe1e903884edf8c9913/onnx/joiner.int8.onnx".to_string(),
                    bytes: 2_418_000,
                    sha256: "80669894f8de7957dc1cba8542e7cc68a94b2fee0e9c3f9587a5a933a34370f8".to_string(),
                },
                ModelFileSpec {
                    relative_path: "tokens.txt".to_string(),
                    url: "https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet/resolve/5f2c263bbf0305e900204fe1e903884edf8c9913/onnx/tokens.txt".to_string(),
                    bytes: 24_800,
                    sha256: "726bb9cd3a5ee313d4c6386900655bb5e8441a90cd245a138c5ddbc89c8c49d0".to_string(),
                },
                ModelFileSpec {
                    relative_path: "config.json".to_string(),
                    url: "https://huggingface.co/ozankaraali/qitv-asr-tr-parakeet/resolve/5f2c263bbf0305e900204fe1e903884edf8c9913/onnx/config.json".to_string(),
                    bytes: 414,
                    sha256: "e8194df793edfd8e90557a28d9750ad1ad789fc33bc078d4c79644866dd514b3".to_string(),
                },
            ],
        },
        // 3. Bitig Large v1.0 GGML q5_0 — Apache-2.0 (Green), 1031.06 MiB (4 GB VRAM safe).
        //    Commit `6c33b0f0d82c4822eaf6ec9258ef37c494d85ec3` verified live on Hugging Face.
        ModelCatalogEntry {
            id: "bitig-large-v1.0-q5_0".to_string(),
            display_name: "Bitig Large v1.0 (GGML q5_0)".to_string(),
            kind: "asr".to_string(),
            license_id: "Apache-2.0".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 2048,
            files: vec![ModelFileSpec {
                relative_path: "ggml-bitig-large-v1.0-q5_0.bin".to_string(),
                url: "https://huggingface.co/turkish-sa-asr/bitig-large-v1.0/resolve/6c33b0f0d82c4822eaf6ec9258ef37c494d85ec3/ggml/ggml-bitig-large-v1.0-q5_0.bin".to_string(),
                bytes: 1_081_140_203,
                sha256: "ce454dcd9527d0fb17a081f360b5dea4c1d04d3b99a91db82643feae067e0130".to_string(),
            }],
        },
        // 4. OmniASR CTC 300M Forced Aligner INT8 — Apache-2.0 (Green), 349.84 MiB (CPU ok).
        //    Commit `3bf7ccf2e5215a7ae70e3d64442732c6cbdde945` verified live on Hugging Face.
        ModelCatalogEntry {
            id: "omniasr-ctc-300m-int8".to_string(),
            display_name: "OmniASR CTC 300M Forced Aligner (INT8 ONNX)".to_string(),
            kind: "aligner".to_string(),
            license_id: "Apache-2.0".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 0,
            files: vec![
                ModelFileSpec {
                    relative_path: "model_quantized.onnx".to_string(),
                    url: "https://huggingface.co/SajayR/omniasr-ctc-300m-forced-aligner/resolve/3bf7ccf2e5215a7ae70e3d64442732c6cbdde945/onnx/model_quantized.onnx".to_string(),
                    bytes: 366_697_972,
                    sha256: "d71a6b19e0a5300682653028bb20552984ca96f23a0b827a641e6b88a4468716".to_string(),
                },
                ModelFileSpec {
                    relative_path: "vocab.json".to_string(),
                    url: "https://huggingface.co/SajayR/omniasr-ctc-300m-forced-aligner/resolve/3bf7ccf2e5215a7ae70e3d64442732c6cbdde945/vocab.json".to_string(),
                    bytes: 134_444,
                    sha256: "13692bf30ce4491ff583b72b469a4ee7f6196d5c286136f7f7024dbbd9e44b7c".to_string(),
                },
            ],
        },
        // 5. Demucs v4 htdemucs (MIT ONNX) — MIT (Green), clean export from official Meta MIT repo.
        //    Intentionally kept fail-closed until official MIT ONNX export is published to Releases.
        ModelCatalogEntry {
            id: "demucs-v4-mit".to_string(),
            display_name: "Demucs v4 htdemucs (MIT ONNX)".to_string(),
            kind: "vocal".to_string(),
            license_id: "MIT".to_string(),
            badge: LicenseBadge::Green,
            min_free_vram_mb: 3072,
            files: vec![ModelFileSpec {
                relative_path: "htdemucs.onnx".to_string(),
                url: "https://github.com/orcnt/WHIXPI/releases/download/models-pending/htdemucs.onnx"
                    .to_string(),
                bytes: 0, // pending_pin: official MIT export (~288.9 MiB)
                sha256: PENDING_SHA256.to_string(),
            }],
        },
        // 6. Nizarcan Parakeet Unified TR-EN 0.6B Q8_0 GGUF — NVIDIA Open Model License (Yellow).
        //    Requires explicit license acceptance before download (`transcribe.cpp` RNN-T).
        //    Commit `8ba00597f88b7fd4f341d7406668e995e9e6a8d3` verified live on Hugging Face.
        ModelCatalogEntry {
            id: "nizarcan-parakeet-tr-en-0.6b".to_string(),
            display_name: "Parakeet Unified TR-EN 0.6B (Q8_0 GGUF)".to_string(),
            kind: "asr".to_string(),
            license_id: "NVIDIA-Open-Model-2025-10-24".to_string(),
            badge: LicenseBadge::Yellow,
            min_free_vram_mb: 1536,
            files: vec![ModelFileSpec {
                relative_path: "parakeet-unified-tr-en-0.6b-Q8_0.gguf".to_string(),
                url: "https://huggingface.co/nizarcan/parakeet-unified-tr-en-0.6b/resolve/8ba00597f88b7fd4f341d7406668e995e9e6a8d3/parakeet-unified-tr-en-0.6b-Q8_0.gguf".to_string(),
                bytes: 731_357_952,
                sha256: "2b180883aee70cab2ef4d8359f3b22a0289e61dd9f594a3b018eb8515046d9d7".to_string(),
            }],
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn starter_pack_ids_are_cataloged_green_and_pinned() {
        let ids = starter_pack_ids();
        assert_eq!(
            ids,
            &[
                "silero-vad-v6.2",
                "qitv-asr-tr-parakeet",
                "omniasr-ctc-300m-int8",
            ]
        );

        let catalog = builtin_catalog();
        let mut seen = HashSet::new();
        for id in ids {
            assert!(seen.insert(*id), "duplicate starter pack id: {id}");
            let entry = catalog.iter().find(|e| e.id == *id);
            assert!(
                entry.is_some(),
                "starter pack id missing from catalog: {id}"
            );
            if let Some(entry) = entry {
                assert_eq!(
                    entry.badge,
                    LicenseBadge::Green,
                    "starter pack model must be Green licensed: {id}"
                );
                assert!(
                    entry.is_pinned(),
                    "starter pack model must be cryptographically pinned: {id}"
                );
            }
        }
    }

    #[test]
    fn high_accuracy_pack_ids_are_cataloged_green_and_pinned() {
        let ids = high_accuracy_pack_ids();
        assert_eq!(
            ids,
            &[
                "silero-vad-v6.2",
                "bitig-large-v1.0-q5_0",
                "omniasr-ctc-300m-int8",
            ]
        );

        let catalog = builtin_catalog();
        let mut seen = HashSet::new();
        for id in ids {
            assert!(seen.insert(*id), "duplicate high-accuracy pack id: {id}");
            let entry = catalog.iter().find(|e| e.id == *id);
            assert!(
                entry.is_some(),
                "high-accuracy pack id missing from catalog: {id}"
            );
            if let Some(entry) = entry {
                assert_eq!(
                    entry.badge,
                    LicenseBadge::Green,
                    "high-accuracy pack model must be Green licensed: {id}"
                );
                assert!(
                    entry.is_pinned(),
                    "high-accuracy pack model must be cryptographically pinned: {id}"
                );
            }
        }
    }
}
