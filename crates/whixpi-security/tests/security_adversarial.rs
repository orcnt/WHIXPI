use std::path::Path;

use tempfile::TempDir;
use whixpi_core::WhixpiError;
use whixpi_security::{
    AllowedRootsGuard, compute_sha256_file, constant_time_eq_bytes, is_reserved_windows_name,
    sanitize_output_stem, verify_download_url, verify_minisign_bytes, verify_redirect_url,
    verify_sha256_file,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SAMPLE_SHA40: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn empty_allowed_roots_fails_closed() -> TestResult {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("sample.wav");
    std::fs::write(&file, b"audio")?;

    let guard = AllowedRootsGuard::new(&[])?;
    assert!(matches!(
        guard.verify_input_path(&file),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    assert!(matches!(
        guard.verify_output_dir(tmp.path()),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    Ok(())
}

#[test]
fn allows_valid_file_and_dir_inside_root() -> TestResult {
    let tmp = TempDir::new()?;
    let sub = tmp.path().join("sub");
    std::fs::create_dir_all(&sub)?;
    let file = sub.join("turkce_video.mp4");
    std::fs::write(&file, b"data")?;

    let root_str = tmp.path().to_str().ok_or("non-utf8 temp path")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;

    let verified_file = guard.verify_input_path(&file)?;
    assert!(verified_file.is_file());

    let verified_dir = guard.verify_output_dir(&sub)?;
    assert!(verified_dir.is_dir());

    let future_dir = tmp.path().join("new_outputs").join("ep01");
    let verified_future = guard.verify_output_dir(&future_dir)?;
    assert!(verified_future.ends_with(Path::new("new_outputs").join("ep01")));
    Ok(())
}

#[test]
fn rejects_parent_traversal_escape() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("allowed");
    std::fs::create_dir_all(&root)?;
    let outside = tmp.path().join("secret.txt");
    std::fs::write(&outside, b"secret")?;

    let root_str = root.to_str().ok_or("non-utf8")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;

    let traversal_abs = format!(r"{}\..\secret.txt", root.display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&traversal_abs)),
        Err(WhixpiError::SecurityViolation(_))
    ));
    assert!(matches!(
        guard.verify_input_path(Path::new("../secret.txt")),
        Err(WhixpiError::SecurityViolation(_))
    ));
    assert!(matches!(
        guard.verify_input_path(&outside),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    Ok(())
}

#[test]
fn rejects_ads_nul_and_reserved_windows_names() -> TestResult {
    let tmp = TempDir::new()?;
    let root_str = tmp.path().to_str().ok_or("non-utf8")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;

    let ads = format!(r"{}\file.mp4:hidden", tmp.path().display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&ads)),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let con = format!(r"{}\CON.txt", tmp.path().display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&con)),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let com_sup = format!("{}\\COM\u{00B9}", tmp.path().display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&com_sup)),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let lpt_sup = format!("{}\\LPT\u{00B3}.srt", tmp.path().display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&lpt_sup)),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let with_nul = format!("{}\\video.mp4\0.txt", tmp.path().display());
    assert!(matches!(
        guard.verify_input_path(Path::new(&with_nul)),
        Err(WhixpiError::SecurityViolation(_))
    ));

    assert!(is_reserved_windows_name("CON"));
    assert!(is_reserved_windows_name("con.txt"));
    assert!(is_reserved_windows_name("NUL.tar.gz"));
    assert!(is_reserved_windows_name("COM0"));
    assert!(is_reserved_windows_name("LPT9"));
    assert!(is_reserved_windows_name("COM\u{00B9}"));
    assert!(is_reserved_windows_name("COM\u{00B2}"));
    assert!(is_reserved_windows_name("LPT\u{00B3}.log"));
    assert!(!is_reserved_windows_name("video\u{00B9}"));
    assert!(!is_reserved_windows_name("CONSOLE.mp4"));
    Ok(())
}

#[test]
fn sanitize_output_stem_cleans_dangerous_tokens_and_preserves_turkish() -> TestResult {
    let clean = sanitize_output_stem("../../Bölüm 3: Türkçe ŞğüıÖÇ?.mp4")?;
    assert!(!clean.contains(".."));
    assert!(!clean.contains('/'));
    assert!(!clean.contains('\\'));
    assert!(!clean.contains(':'));
    assert!(!clean.contains('?'));
    assert!(clean.contains("Bölüm 3"));
    assert!(clean.contains("Türkçe ŞğüıÖÇ"));

    let reserved = sanitize_output_stem("CON")?;
    assert!(!is_reserved_windows_name(&reserved));

    let reserved_sup = sanitize_output_stem("COM\u{00B9}.srt")?;
    assert!(!is_reserved_windows_name(&reserved_sup));

    assert!(sanitize_output_stem("...").is_err());
    assert!(sanitize_output_stem("   ").is_err());
    assert!(sanitize_output_stem("bad\0stem").is_err());
    Ok(())
}

#[test]
fn download_url_policy_enforces_https_hosts_sha_and_extensions() -> TestResult {
    let pinned_hf = format!(
        "https://huggingface.co/turkish-sa-asr/bitig-large-v1.0/resolve/{SAMPLE_SHA40}/ggml/ggml-bitig-large-v1.0-q5_0.bin"
    );
    verify_download_url(&pinned_hf, None)?;

    let github_onnx = "https://github.com/snakers4/silero-vad/raw/0123456789abcdef0123456789abcdef01234567/src/silero_vad/data/silero_vad.onnx";
    verify_download_url(github_onnx, None)?;

    let raw_gh_pinned = "https://raw.githubusercontent.com/snakers4/silero-vad/be95df9152c0d7618fa1edfeb296fc3dae32376f/src/silero_vad/data/silero_vad.onnx";
    verify_download_url(raw_gh_pinned, None)?;
    verify_redirect_url(raw_gh_pinned, None)?;

    let raw_gh_moving = "https://raw.githubusercontent.com/snakers4/silero-vad/master/src/silero_vad/data/silero_vad.onnx";
    assert!(matches!(
        verify_download_url(raw_gh_moving, None),
        Err(WhixpiError::SecurityViolation(_))
    ));
    assert!(matches!(
        verify_redirect_url(raw_gh_moving, None),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let hf_cdn_redirect = "https://cas-bridge.xethub.hf.co/xet-bridge-us/abcdef?token=xyz";
    verify_redirect_url(hf_cdn_redirect, None)?;

    // HTTP downgrade rejected.
    let http_url = format!("http://huggingface.co/org/repo/resolve/{SAMPLE_SHA40}/model.onnx");
    assert!(matches!(
        verify_download_url(&http_url, None),
        Err(WhixpiError::SecurityViolation(_))
    ));

    // Moving ref `/resolve/main/` rejected.
    let moving_hf = "https://huggingface.co/org/repo/resolve/main/model.onnx";
    assert!(matches!(
        verify_download_url(moving_hf, None),
        Err(WhixpiError::SecurityViolation(_))
    ));

    // Short SHA rejected.
    let short_sha = "https://huggingface.co/org/repo/resolve/deadbeef/model.onnx";
    assert!(matches!(
        verify_download_url(short_sha, None),
        Err(WhixpiError::SecurityViolation(_))
    ));

    // Spoofed host rejected.
    let spoofed = format!("https://evil-huggingface.co/org/repo/resolve/{SAMPLE_SHA40}/model.onnx");
    assert!(matches!(
        verify_download_url(&spoofed, None),
        Err(WhixpiError::SecurityViolation(_))
    ));

    // Forbidden executable/pickle extensions rejected.
    for bad_ext in [
        "model.pt",
        "model.pth",
        "model.pkl",
        "model.ckpt",
        "setup.exe",
        "plugin.dll",
        "run.bat",
        "run.ps1",
        "run.sh",
        "script.py",
    ] {
        let u = format!("https://huggingface.co/org/repo/resolve/{SAMPLE_SHA40}/{bad_ext}");
        assert!(
            matches!(
                verify_download_url(&u, None),
                Err(WhixpiError::SecurityViolation(_))
            ),
            "expected rejection for {bad_ext}"
        );
    }

    // Valid HTTPS override allowed; HTTP override rejected.
    let mirror_url =
        format!("https://mirror.example.org/org/repo/resolve/{SAMPLE_SHA40}/model.onnx");
    verify_download_url(&mirror_url, Some("https://mirror.example.org"))?;
    assert!(matches!(
        verify_download_url(&mirror_url, Some("http://mirror.example.org")),
        Err(WhixpiError::SecurityViolation(_))
    ));
    assert!(matches!(
        verify_download_url(
            "https://mirror.example.org/org/repo/resolve/main/model.onnx",
            Some("https://mirror.example.org")
        ),
        Err(WhixpiError::SecurityViolation(_))
    ));
    Ok(())
}

#[test]
fn sha256_verification_accepts_match_and_rejects_mismatch() -> TestResult {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("model.onnx");
    std::fs::write(&file, b"whixpi-test-weights")?;

    let digest = compute_sha256_file(&file)?;
    assert_eq!(digest.len(), 64);

    let verified = verify_sha256_file(&file, &digest.to_ascii_uppercase())?;
    assert_eq!(verified, digest);
    assert!(constant_time_eq_bytes(b"abcd", b"abcd"));
    assert!(!constant_time_eq_bytes(b"abcd", b"abce"));

    let wrong = "0".repeat(64);
    assert!(matches!(
        verify_sha256_file(&file, &wrong),
        Err(WhixpiError::ModelHashMismatch { .. })
    ));

    assert!(matches!(
        verify_sha256_file(&file, "not-a-sha256"),
        Err(WhixpiError::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn minisign_rejects_invalid_and_tampered_signatures() -> TestResult {
    // Public-key + signature format test vector (synthetic invalid key/signature rejection).
    let fake_pk = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    let bogus_sig = "untrusted comment: test\nRWQf6LRCGA9i500000000000000000000000000000000000000000000000000000000000000000000000000000000000000=\ntrusted comment: test\n00000000000000000000000000000000000000000000000000000000000000000000000000000000000000==";
    assert!(matches!(
        verify_minisign_bytes(fake_pk, bogus_sig, b"whixpi payload"),
        Err(WhixpiError::SignatureVerification(_))
    ));
    assert!(matches!(
        verify_minisign_bytes("bad-pk", "bad-sig", b"payload"),
        Err(WhixpiError::SignatureVerification(_))
    ));
    Ok(())
}

#[cfg(windows)]
#[test]
fn rejects_directory_junction_escape_on_windows() -> TestResult {
    let tmp = TempDir::new()?;
    let allowed = tmp.path().join("allowed");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&allowed)?;
    std::fs::create_dir_all(&outside)?;
    let secret = outside.join("secret.mp4");
    std::fs::write(&secret, b"secret")?;

    let junction = allowed.join("junc");
    let status = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &junction.display().to_string(),
            &outside.display().to_string(),
        ])
        .output()?;
    if !status.status.success() {
        // Environment restricted junction creation; skip cleanly without failing.
        return Ok(());
    }

    let root_str = allowed.to_str().ok_or("non-utf8")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;
    let escaped = junction.join("secret.mp4");
    let input_res = guard.verify_input_path(&escaped);
    let output_res = guard.verify_output_dir(&junction);
    let _ = std::fs::remove_dir(&junction);
    assert!(matches!(
        input_res,
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    assert!(matches!(
        output_res,
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    Ok(())
}
