use tempfile::TempDir;
use whixpi_core::WhixpiError;
use whixpi_models::{
    CATALOG_VERSION, LicenseBadge, ModelCatalogEntry, ModelFileSpec, ModelManager, PENDING_SHA256,
    builtin_catalog,
};
use whixpi_security::{compute_sha256_file, verify_download_url};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SAMPLE_SHA40: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn builtin_catalog_has_six_entries_and_fails_closed_until_pinned() -> TestResult {
    assert_eq!(CATALOG_VERSION, 1);
    let catalog = builtin_catalog();
    assert_eq!(catalog.len(), 6);

    let expected_ids = [
        "silero-vad-v6.2",
        "qitv-asr-tr-parakeet",
        "bitig-large-v1.0-q5_0",
        "omniasr-ctc-300m-int8",
        "demucs-v4-mit",
        "nizarcan-parakeet-tr-en-0.6b",
    ];
    for id in expected_ids {
        assert!(
            catalog.iter().any(|e| e.id == id),
            "missing expected catalog entry: {id}"
        );
    }

    let nizarcan = catalog
        .iter()
        .find(|e| e.id == "nizarcan-parakeet-tr-en-0.6b")
        .ok_or("missing nizarcan entry")?;
    assert_eq!(nizarcan.badge, LicenseBadge::Yellow);
    assert_eq!(nizarcan.license_id, "NVIDIA-Open-Model-2025-10-24");

    for entry in &catalog {
        if entry.id == "demucs-v4-mit" {
            assert!(
                !entry.is_pinned(),
                "demucs-v4-mit should stay fail-closed until official MIT ONNX release"
            );
            for file in &entry.files {
                assert_eq!(file.sha256, PENDING_SHA256);
                assert_eq!(file.bytes, 0);
            }
        } else {
            assert!(
                entry.is_pinned(),
                "expected live verified cryptographic pin for {}",
                entry.id
            );
            for file in &entry.files {
                assert!(
                    file.bytes > 0,
                    "expected exact byte count for {}",
                    file.relative_path
                );
                assert_ne!(file.sha256, PENDING_SHA256);
                verify_download_url(&file.url, None)?;
            }
        }
    }

    let tmp = TempDir::new()?;
    let mgr = ModelManager::new(tmp.path().to_path_buf(), None);
    let statuses = mgr.list_status();
    assert_eq!(statuses.len(), 6);
    assert!(statuses.iter().all(|s| !s.installed && !s.verified));
    Ok(())
}

#[tokio::test]
async fn download_blocks_yellow_license_without_acceptance() -> TestResult {
    let tmp = TempDir::new()?;
    let mgr = ModelManager::new(tmp.path().to_path_buf(), None);

    let err = mgr
        .download_model("nizarcan-parakeet-tr-en-0.6b", None)
        .await;
    assert!(matches!(
        err,
        Err(WhixpiError::ModelLicenseNotAccepted { .. })
    ));

    let err_wrong = mgr
        .download_model("nizarcan-parakeet-tr-en-0.6b", Some("MIT"))
        .await;
    assert!(matches!(
        err_wrong,
        Err(WhixpiError::ModelLicenseNotAccepted { .. })
    ));
    Ok(())
}

#[tokio::test]
async fn download_fails_closed_for_placeholder_hashes() -> TestResult {
    let tmp = TempDir::new()?;
    let mgr = ModelManager::new(tmp.path().to_path_buf(), None);

    // Unpinned catalog entries (such as demucs-v4-mit) remain strictly fail-closed.
    let err_pending = mgr.download_model("demucs-v4-mit", None).await;
    assert!(matches!(err_pending, Err(WhixpiError::Config(_))));
    Ok(())
}

#[tokio::test]
async fn download_rejects_unknown_model_and_unpinned_url() -> TestResult {
    let tmp = TempDir::new()?;
    let custom = vec![ModelCatalogEntry {
        id: "bad-url-model".to_string(),
        display_name: "Bad URL".to_string(),
        kind: "vad".to_string(),
        license_id: "MIT".to_string(),
        badge: LicenseBadge::Green,
        min_free_vram_mb: 0,
        files: vec![ModelFileSpec {
            relative_path: "model.onnx".to_string(),
            url: "https://huggingface.co/org/repo/resolve/main/model.onnx".to_string(),
            bytes: 16,
            sha256: "a".repeat(64),
        }],
    }];
    let mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, custom);

    assert!(matches!(
        mgr.download_model("nonexistent-model", None).await,
        Err(WhixpiError::ModelNotFound(_))
    ));
    assert!(matches!(
        mgr.download_model("bad-url-model", None).await,
        Err(WhixpiError::SecurityViolation(_))
    ));
    Ok(())
}

#[test]
fn verify_and_remove_local_pinned_model() -> TestResult {
    let tmp = TempDir::new()?;
    let model_dir = tmp.path().join("demo-vad");
    std::fs::create_dir_all(&model_dir)?;
    let model_file = model_dir.join("silero_vad.onnx");
    let payload = b"synthetic-onnx-bytes-for-test";
    std::fs::write(&model_file, payload)?;
    let digest = compute_sha256_file(&model_file)?;

    let custom = vec![ModelCatalogEntry {
        id: "demo-vad".to_string(),
        display_name: "Demo VAD".to_string(),
        kind: "vad".to_string(),
        license_id: "MIT".to_string(),
        badge: LicenseBadge::Green,
        min_free_vram_mb: 0,
        files: vec![ModelFileSpec {
            relative_path: "silero_vad.onnx".to_string(),
            url: format!("https://huggingface.co/org/demo/resolve/{SAMPLE_SHA40}/silero_vad.onnx"),
            bytes: u64::try_from(payload.len())?,
            sha256: digest,
        }],
    }];

    let mgr = ModelManager::with_catalog(tmp.path().to_path_buf(), None, custom);
    assert!(mgr.verify_model("demo-vad")?);

    let statuses = mgr.list_status();
    assert_eq!(statuses.len(), 1);
    assert!(statuses[0].installed);
    assert!(statuses[0].verified);

    // Tampering with file bytes must invalidate verification immediately.
    let mut tampered = payload.to_vec();
    tampered[0] ^= 0xFF;
    std::fs::write(&model_file, tampered)?;
    assert!(!mgr.verify_model("demo-vad")?);

    // Removal cleans up the directory and is idempotent on repeat calls.
    mgr.remove_model("demo-vad")?;
    assert!(!model_dir.exists());
    mgr.remove_model("demo-vad")?;
    assert!(!mgr.verify_model("demo-vad")?);
    Ok(())
}
