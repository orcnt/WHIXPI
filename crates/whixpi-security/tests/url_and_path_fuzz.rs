use std::path::Path;

use tempfile::TempDir;
use whixpi_core::WhixpiError;
use whixpi_security::{
    ALLOWED_DOWNLOAD_EXTENSIONS, AllowedRootsGuard, FORBIDDEN_DOWNLOAD_EXTENSIONS,
    compute_sha256_file, constant_time_eq_bytes, is_reserved_windows_name, is_valid_commit_sha40,
    sanitize_output_stem, verify_download_url, verify_minisign_bytes, verify_redirect_url,
    verify_sha256_file,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SHA40: &str = "0123456789abcdef0123456789abcdef01234567";

fn assert_security_violation(res: whixpi_core::Result<()>, ctx: &str) {
    assert!(
        matches!(res, Err(WhixpiError::SecurityViolation(_))),
        "expected SecurityViolation for {ctx}, got: {res:?}"
    );
}

#[test]
fn rejects_ssrf_and_spoofed_hostnames() {
    let urls = [
        format!("https://huggingface.co.evil.com/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://evil-huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://github.com.evil.com/org/repo/raw/{SHA40}/model.onnx"),
        format!("https://not-raw.githubusercontent.com/org/repo/{SHA40}/model.onnx"),
        format!("https://127.0.0.1/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://127.0.0.1:443/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://[::1]/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://localhost/org/repo/resolve/{SHA40}/model.onnx"),
        "https://169.254.169.254/latest/meta-data/model.json".to_string(),
        format!("https://10.0.0.5/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://192.168.1.10/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://huggingface.co./org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://cdn.hf.co./org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://a..hf.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://.hf.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://hf.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://huggingface.co:8443/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://evil.com:443/org/repo/resolve/{SHA40}/model.onnx"),
    ];

    for url in &urls {
        assert_security_violation(verify_download_url(url, None), url);
        assert_security_violation(verify_redirect_url(url, None), url);
    }
}

#[test]
fn rejects_non_https_schemes_and_embedded_userinfo() {
    let urls = [
        format!("http://huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("http://github.com/org/repo/raw/{SHA40}/model.onnx"),
        format!("http://raw.githubusercontent.com/org/repo/{SHA40}/model.onnx"),
        format!("ftp://huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        "file:///etc/passwd.json".to_string(),
        "javascript:alert(1)".to_string(),
        format!("https://user:pass@huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://token@huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://user:@huggingface.co/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://huggingface.co@evil.com/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://huggingface.co:pass@127.0.0.1/org/repo/resolve/{SHA40}/model.onnx"),
    ];

    for url in &urls {
        assert_security_violation(verify_download_url(url, None), url);
        assert_security_violation(verify_redirect_url(url, None), url);
    }
}

#[test]
fn validates_hf_endpoint_override_strictly() -> TestResult {
    let mirror = format!("https://mirror.internal.example/org/repo/resolve/{SHA40}/model.onnx");
    verify_download_url(&mirror, Some("https://mirror.internal.example"))?;

    let mirror_port =
        format!("https://mirror.internal.example:8443/org/repo/resolve/{SHA40}/model.onnx");
    verify_download_url(&mirror_port, Some("https://mirror.internal.example:8443"))?;
    assert_security_violation(
        verify_download_url(&mirror, Some("https://mirror.internal.example:8443")),
        "override port mismatch",
    );
    assert_security_violation(
        verify_download_url(&mirror, Some("http://mirror.internal.example")),
        "http override",
    );
    assert_security_violation(
        verify_download_url(&mirror, Some("https://user:pw@mirror.internal.example")),
        "override with creds",
    );
    assert_security_violation(
        verify_download_url(
            "https://mirror.internal.example/org/repo/resolve/main/model.onnx",
            Some("https://mirror.internal.example"),
        ),
        "moving ref on override",
    );
    assert_security_violation(
        verify_download_url(&mirror, Some("not a url")),
        "malformed override",
    );
    for bad_override in [
        "https://localhost",
        "https://LOCALHOST:8443",
        "https://sub.localhost",
        "https://127.0.0.1",
        "https://127.0.0.1:8443",
        "https://[::1]:8443",
        "https://169.254.169.254",
        "https://2130706433",
        "https://mirror.internal.example.",
        "https://mirror..internal.example",
        "https://mirror.internal.example/sub\\hf",
        "https://mirror.internal.example/a/../b",
        "https://mirror.internal.example/%252e%252e",
        "https://mirror.internal.example/a%252fb",
        "https://mirror.internal.example/a%255cb",
        "https://mirror.internal.example/a%2500b",
        "https://mirror.internal.example\r\n",
        "https://mirror.internal.example\t",
    ] {
        assert_security_violation(
            verify_download_url(&mirror, Some(bad_override)),
            bad_override,
        );
        assert_security_violation(
            verify_redirect_url(&mirror, Some(bad_override)),
            bad_override,
        );
    }
    Ok(())
}

#[test]
fn rejects_encoded_traversal_escapes_and_null_bytes() {
    let cases = [
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%2e%2e/secret.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%2E%2E/secret.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/.%2e/secret.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%2e./secret.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%2fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%2Fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%5cmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%5Cmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model%00.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%252e%252e/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%252E%252e/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%252fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%252Fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%255cmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%255Cmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model%2500.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%25252e%25252e/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub\\model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/../../main/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/.."),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub/.."),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\0.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\r.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\n.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\t.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\x1f.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model\x7f.onnx"),
        format!("https://cas-bridge.xethub.hf.co/org/repo/resolve/{SHA40}/../../main/model.onnx"),
        "https://cas-bridge.xethub.hf.co/obj/sub\\model.onnx".to_string(),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/%2e%2e/file.json"),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/sub%2ffile.json"),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/sub%5cfile.json"),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/sub\\file.json"),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/%252e/file.json"),
    ];

    for url in &cases {
        assert_security_violation(verify_download_url(url, None), url);
        assert_security_violation(verify_redirect_url(url, None), url);
    }

    // Legitimate signed CDN query parameters containing encoded slashes remain allowed.
    let valid_redirect = "https://cas-bridge.xethub.hf.co/xet-bridge-us/opaque-id?sig=a%2Fb%2Bc%3D";
    assert!(
        verify_redirect_url(valid_redirect, None).is_ok(),
        "unexpected rejection for valid signed redirect query: {valid_redirect}"
    );
}

#[test]
fn rejects_fragmented_and_mixed_nested_percent_escapes_while_preserving_signed_queries() {
    let bad_urls = [
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%25%32%65%25%32%65/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%25%32%65/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%25%32e/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%252%65/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%252%45/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%25%35%63model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%255%63model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model%25%30%30.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%25%32%66model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%252fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%252%46model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%%32%65%%32%65/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%%32%66model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%%35%63model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model%%30%30.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%2%352%65/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/sub%2%352fmodel.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/model%25%30%61.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/%25252525252525252e/model.onnx"),
        format!("https://huggingface.co%25%32%66evil.com/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://huggingface.co%25%32%65evil.com/org/repo/resolve/{SHA40}/model.onnx"),
        format!("https://raw.githubusercontent.com/org/repo/{SHA40}/%25%32%65/file.json"),
    ];

    for url in &bad_urls {
        assert_security_violation(verify_download_url(url, None), url);
        assert_security_violation(verify_redirect_url(url, None), url);
    }

    // Signed CDN query strings with percent-encoded tokens/slashes/dots remain valid.
    let signed_cdn = "https://cas-bridge.xethub.hf.co/xet-bridge-us/obj-123?token=a%2Fb%2Bc%3D&sig=%252e&exp=999999";
    assert!(
        verify_redirect_url(signed_cdn, None).is_ok(),
        "signed CDN query string was wrongly rejected: {signed_cdn}"
    );
    // Benign space encoding in filename remains valid.
    let spaced_name =
        format!("https://huggingface.co/org/repo/resolve/{SHA40}/my%20model.onnx?download=1");
    assert!(verify_download_url(&spaced_name, None).is_ok());
}

#[test]
fn hf_resolve_cache_redirect_allows_only_safe_pinned_encoded_slashes() {
    // Live Hugging Face 307 redirect shape for small subdirectory files (e.g. QiTV `onnx/tokens.txt`).
    let valid_redirects = [
        format!(
            "https://huggingface.co/api/resolve-cache/models/ozankaraali/qitv-asr-tr-parakeet/{SHA40}/onnx%2Ftokens.txt?%2Fozankaraali%2Fqitv-asr-tr-parakeet%2Fresolve%2F{SHA40}%2Fonnx%2Ftokens.txt=&etag=%224c25f615%22"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2fconfig.json?etag=%22abc%22"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/a%2Fb%2Fvocab.txt"
        ),
    ];
    for url in &valid_redirects {
        assert!(
            verify_redirect_url(url, None).is_ok(),
            "valid HF resolve-cache redirect rejected: {url}"
        );
        // Must remain rejected as an initial catalog URL (must use /resolve/<sha40>/).
        assert_security_violation(verify_download_url(url, None), url);
    }

    // Must still reject traversal, unpinned refs, nested encodings, non-HF hosts, and forbidden extensions.
    let bad_redirects = [
        "https://huggingface.co/api/resolve-cache/models/org/repo/main/onnx%2Ftokens.txt"
            .to_string(),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2F..%2Ftokens.txt"
        ),
        format!("https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/..%2Ftokens.txt"),
        format!("https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/.%2Ftokens.txt"),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2F%2e%2e%2Ftokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2F%2Ftokens.txt"
        ),
        format!("https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/%2Ftokens.txt"),
        format!("https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2F"),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%252Ftokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%25%32%66tokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2F%252e%252e%2Ftokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%5Ctokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Ftokens%00.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Fpayload.exe"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Fweights.pkl"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Fsub/tokens.txt"
        ),
        format!(
            "https://huggingface.co/api/resolve-cache/models/%2e%2e/repo/{SHA40}/onnx%2Ftokens.txt"
        ),
        format!(
            "https://cas-bridge.xethub.hf.co/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Ftokens.txt"
        ),
        format!(
            "https://raw.githubusercontent.com/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Ftokens.txt"
        ),
        format!(
            "https://huggingface.co:8443/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Ftokens.txt"
        ),
    ];
    for url in &bad_redirects {
        assert_security_violation(verify_redirect_url(url, None), url);
    }

    // Override endpoint mirror serving the same pinned resolve-cache shape works too.
    let mirror = format!(
        "https://mirror.internal.example/api/resolve-cache/models/org/repo/{SHA40}/onnx%2Ftokens.txt"
    );
    assert!(verify_redirect_url(&mirror, Some("https://mirror.internal.example")).is_ok());
    assert_security_violation(verify_redirect_url(&mirror, None), &mirror);
}

#[test]
fn rejects_moving_refs_and_invalid_commit_shas() {
    let short39 = &SHA40[..39];
    let long41 = format!("{SHA40}a");
    let non_hex = "0123456789abcdef0123456789abcdef0123456g";

    assert!(is_valid_commit_sha40(SHA40));
    assert!(is_valid_commit_sha40(&SHA40.to_ascii_uppercase()));
    assert!(!is_valid_commit_sha40("main"));
    assert!(!is_valid_commit_sha40(short39));
    assert!(!is_valid_commit_sha40(&long41));
    assert!(!is_valid_commit_sha40(non_hex));

    let bad_urls = [
        "https://huggingface.co/org/repo/resolve/main/model.onnx".to_string(),
        "https://huggingface.co/org/repo/resolve/master/model.onnx".to_string(),
        "https://huggingface.co/org/repo/resolve/HEAD/model.onnx".to_string(),
        "https://huggingface.co/org/repo/resolve/v1.0.0/model.onnx".to_string(),
        "https://huggingface.co/org/repo/resolve/refs/pr/1/model.onnx".to_string(),
        format!("https://huggingface.co/org/repo/resolve/{short39}/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{long41}/model.onnx"),
        format!("https://huggingface.co/org/repo/resolve/{non_hex}/model.onnx"),
        format!("https://huggingface.co/org/repo/blob/{SHA40}/model.onnx"),
        "https://cdn-lfs.hf.co/org/repo/resolve/main/model.onnx".to_string(),
        "https://raw.githubusercontent.com/org/repo/master/data.onnx".to_string(),
        "https://raw.githubusercontent.com/org/repo/main/data.onnx".to_string(),
        "https://raw.githubusercontent.com/org/repo/HEAD/data.onnx".to_string(),
        "https://raw.githubusercontent.com/org/repo/refs/heads/main/data.onnx".to_string(),
        format!("https://raw.githubusercontent.com/org/repo/{short39}/data.onnx"),
        format!("https://raw.githubusercontent.com/org/repo/{long41}/data.onnx"),
        format!("https://raw.githubusercontent.com/org/repo/{non_hex}/data.onnx"),
        "https://raw.githubusercontent.com/org/repo".to_string(),
    ];

    for url in &bad_urls {
        assert_security_violation(verify_download_url(url, None), url);
        if url.contains("/resolve/") || url.contains("raw.githubusercontent.com") {
            assert_security_violation(verify_redirect_url(url, None), url);
        }
    }
}

#[test]
fn rejects_all_forbidden_extensions_across_case_query_and_redirect() {
    let explicit = [
        ".pkl", ".pt", ".pth", ".ckpt", ".exe", ".dll", ".ps1", ".bat", ".sh", ".py",
    ];
    for req in explicit {
        assert!(
            FORBIDDEN_DOWNLOAD_EXTENSIONS.contains(&req),
            "missing required forbidden extension {req}"
        );
    }

    for ext in FORBIDDEN_DOWNLOAD_EXTENSIONS {
        let lower = format!("https://huggingface.co/org/repo/resolve/{SHA40}/weights{ext}");
        let upper = format!(
            "https://huggingface.co/org/repo/resolve/{SHA40}/weights{}",
            ext.to_ascii_uppercase()
        );
        let with_query =
            format!("https://huggingface.co/org/repo/resolve/{SHA40}/weights{ext}?download=1#frag");
        let double_ext = format!("https://huggingface.co/org/repo/resolve/{SHA40}/model.onnx{ext}");
        let redirect_url = format!("https://cas-bridge.xethub.hf.co/obj/abc123{ext}?token=signed");

        for u in [&lower, &upper, &with_query, &double_ext] {
            assert_security_violation(verify_download_url(u, None), u);
            assert_security_violation(verify_redirect_url(u, None), u);
        }
        assert_security_violation(verify_redirect_url(&redirect_url, None), &redirect_url);
    }
}

#[test]
fn allows_all_passive_extensions_and_rejects_unlisted_or_extensionless_downloads() -> TestResult {
    for ext in ALLOWED_DOWNLOAD_EXTENSIONS {
        let url = format!("https://huggingface.co/org/repo/resolve/{SHA40}/model{ext}");
        verify_download_url(&url, None)?;
    }

    // Redirect CDN hops may omit file extension when host is allowlisted.
    verify_redirect_url(
        "https://cas-bridge.xethub.hf.co/xet-bridge-us/opaque-id?sig=1",
        None,
    )?;
    verify_redirect_url(
        "https://objects.githubusercontent.com/github-production-release-asset/12345?sig=1",
        None,
    )?;

    // Initial download rejects unlisted archive/script/extensionless paths.
    for suffix in [
        "model.zip",
        "model.tar.gz",
        "model.7z",
        "model.wasm",
        "weights",
        "",
    ] {
        let url = format!("https://huggingface.co/org/repo/resolve/{SHA40}/{suffix}");
        assert_security_violation(verify_download_url(&url, None), &url);
    }
    Ok(())
}

#[test]
fn rejects_all_windows_reserved_device_names_and_superscripts() -> TestResult {
    let mut reserved = vec![
        "CON".to_string(),
        "PRN".to_string(),
        "AUX".to_string(),
        "NUL".to_string(),
        "COM\u{00B9}".to_string(),
        "COM\u{00B2}".to_string(),
        "COM\u{00B3}".to_string(),
        "LPT\u{00B9}".to_string(),
        "LPT\u{00B2}".to_string(),
        "LPT\u{00B3}".to_string(),
    ];
    for d in 0..=9 {
        reserved.push(format!("COM{d}"));
        reserved.push(format!("LPT{d}"));
    }

    let tmp = TempDir::new()?;
    let root_str = tmp.path().to_str().ok_or("non-utf8 temp path")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;

    for name in &reserved {
        let lower = name.to_lowercase();
        let with_ext = format!("{name}.mp4");
        let with_double_ext = format!("{name}.wav.bak");
        let trailing_space = format!("{name} ");

        for variant in [
            name.as_str(),
            lower.as_str(),
            &with_ext,
            &with_double_ext,
            &trailing_space,
        ] {
            assert!(
                is_reserved_windows_name(variant),
                "expected reserved detection for `{variant}`"
            );
        }

        let input_path = tmp.path().join(&with_ext);
        assert!(
            matches!(
                guard.verify_input_path(&input_path),
                Err(WhixpiError::SecurityViolation(_))
            ),
            "expected guard input rejection for `{}`",
            input_path.display()
        );
        let output_dir = tmp.path().join(name);
        assert!(
            matches!(
                guard.verify_output_dir(&output_dir),
                Err(WhixpiError::SecurityViolation(_))
            ),
            "expected guard output rejection for `{}`",
            output_dir.display()
        );

        let sanitized = sanitize_output_stem(name)?;
        assert!(
            !is_reserved_windows_name(&sanitized),
            "sanitize_output_stem failed to neutralize `{name}` -> `{sanitized}`"
        );
    }

    // Legitimate look-alikes must NOT be falsely rejected.
    for ok_name in [
        "CONSOLE.mp4",
        "AUXILIARY.wav",
        "NULLABLE.srt",
        "COM10.wav",
        "LPT10.mp4",
    ] {
        assert!(
            !is_reserved_windows_name(ok_name),
            "false positive for `{ok_name}`"
        );
    }
    Ok(())
}

#[test]
fn rejects_ads_nul_control_bytes_trailing_dots_spaces_and_bad_chars() -> TestResult {
    let tmp = TempDir::new()?;
    let root_str = tmp.path().to_str().ok_or("non-utf8 temp path")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;
    let base = tmp.path().display();

    let bad_inputs = [
        format!(r"{base}\video.mp4:Zone.Identifier"),
        format!(r"{base}\video.mp4::$DATA"),
        format!(r"{base}\dir:stream\video.mp4"),
        format!("{base}\\video.mp4\0.wav"),
        format!("{base}\\video\x01.mp4"),
        format!("{base}\\video\r.mp4"),
        format!("{base}\\video\n.mp4"),
        format!("{base}\\video\t.mp4"),
        format!("{base}\\video\x7f.mp4"),
        format!(r"{base}\video.mp4."),
        format!(r"{base}\video.mp4 "),
        format!(r"{base}\dir.\video.mp4"),
        format!(r"{base}\dir \video.mp4"),
        format!(r"{base}\bad<name>.mp4"),
        format!(r"{base}\bad|name.mp4"),
        format!(r"{base}\bad?name.mp4"),
        format!(r"{base}\bad*name.mp4"),
        format!(r#"{base}\bad"name.mp4"#),
        r"\\?\C:\Windows\System32\cmd.exe".to_string(),
        r"\\.\pipe\whixpi".to_string(),
        r"\\192.168.1.5\share\video.mp4".to_string(),
        "//server/share/video.mp4".to_string(),
        "C:relative.mp4".to_string(),
        "".to_string(),
        format!(r"{base}\sub\"),
    ];

    for raw in &bad_inputs {
        assert!(
            matches!(
                guard.verify_input_path(Path::new(raw)),
                Err(WhixpiError::SecurityViolation(_))
            ),
            "expected SecurityViolation for input `{raw:?}`"
        );
    }
    Ok(())
}

#[test]
fn allowed_roots_guard_empty_fails_closed_for_all_path_forms() -> TestResult {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("a.wav");
    std::fs::write(&file, b"audio")?;

    let guard = AllowedRootsGuard::new(&[])?;
    for candidate in [
        file.as_path(),
        Path::new("a.wav"),
        Path::new("../a.wav"),
        Path::new(""),
    ] {
        assert!(matches!(
            guard.verify_input_path(candidate),
            Err(WhixpiError::PathOutsideAllowedRoots)
        ));
    }
    for candidate in [tmp.path(), Path::new("out"), Path::new("../out")] {
        assert!(matches!(
            guard.verify_output_dir(candidate),
            Err(WhixpiError::PathOutsideAllowedRoots)
        ));
    }
    Ok(())
}

#[test]
fn allowed_roots_guard_blocks_sibling_prefix_confusion_and_outside_access() -> TestResult {
    let tmp = TempDir::new()?;
    let allowed = tmp.path().join("media");
    let sibling = tmp.path().join("media_evil");
    std::fs::create_dir_all(&allowed)?;
    std::fs::create_dir_all(&sibling)?;
    let evil_file = sibling.join("secret.wav");
    std::fs::write(&evil_file, b"secret")?;

    let root_str = allowed.to_str().ok_or("non-utf8")?.to_string();
    let guard = AllowedRootsGuard::new(&[root_str])?;

    assert!(matches!(
        guard.verify_input_path(&evil_file),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    assert!(matches!(
        guard.verify_output_dir(&sibling),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    assert!(matches!(
        guard.verify_input_path(&allowed),
        Err(WhixpiError::InvalidInput(_))
    ));
    let missing = allowed.join("does_not_exist.wav");
    assert!(matches!(
        guard.verify_input_path(&missing),
        Err(WhixpiError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound
    ));
    let existing_file = allowed.join("inside.wav");
    std::fs::write(&existing_file, b"ok")?;
    assert!(matches!(
        guard.verify_output_dir(&existing_file),
        Err(WhixpiError::InvalidInput(_))
    ));
    Ok(())
}

#[test]
fn allowed_roots_guard_multi_root_turkish_paths_and_invalid_root_rejection() -> TestResult {
    let tmp = TempDir::new()?;
    let root1 = tmp.path().join("Alparslan Orçun Videolar");
    let root2 = tmp.path().join("İkinci Kök");
    let outside = tmp.path().join("Yetkisiz Klasör");
    std::fs::create_dir_all(&root1)?;
    std::fs::create_dir_all(&root2)?;
    std::fs::create_dir_all(&outside)?;

    let f1 = root1.join("kayıt_1.mp4");
    let f2 = root2.join("kayıt_2.wav");
    let f_out = outside.join("gizli.mp4");
    std::fs::write(&f1, b"1")?;
    std::fs::write(&f2, b"2")?;
    std::fs::write(&f_out, b"3")?;

    // Reject relative root, file-as-root, and missing root.
    assert!(matches!(
        AllowedRootsGuard::new(&["relative/root".to_string()]),
        Err(WhixpiError::SecurityViolation(_))
    ));
    let f1_str = f1.to_str().ok_or("non-utf8")?.to_string();
    assert!(matches!(
        AllowedRootsGuard::new(&[f1_str]),
        Err(WhixpiError::SecurityViolation(_))
    ));
    let missing_str = tmp
        .path()
        .join("missing")
        .to_str()
        .ok_or("non-utf8")?
        .to_string();
    assert!(matches!(
        AllowedRootsGuard::new(&[missing_str]),
        Err(WhixpiError::SecurityViolation(_))
    ));

    let r1 = root1.to_str().ok_or("non-utf8")?.to_string();
    let r2 = root2.to_str().ok_or("non-utf8")?.to_string();
    let guard = AllowedRootsGuard::new(&[r1, r2])?;

    assert!(guard.verify_input_path(&f1)?.is_file());
    assert!(guard.verify_input_path(&f2)?.is_file());
    assert!(guard.verify_input_path(Path::new("kayıt_2.wav"))?.is_file());
    assert!(matches!(
        guard.verify_input_path(&f_out),
        Err(WhixpiError::PathOutsideAllowedRoots)
    ));
    Ok(())
}

#[test]
fn sanitize_output_stem_neutralizes_traversal_ads_controls_and_length() -> TestResult {
    let nasty = "..\\..\\sub:Zone.Identifier/Bölüm\x01 4*\"<>|?...";
    let clean = sanitize_output_stem(nasty)?;
    assert!(!clean.contains(".."));
    assert!(!clean.contains('/'));
    assert!(!clean.contains('\\'));
    assert!(!clean.contains(':'));
    assert!(!clean.contains('*'));
    assert!(!clean.contains('<'));
    assert!(!clean.contains('>'));
    assert!(!clean.contains('|'));
    assert!(!clean.contains('?'));
    assert!(clean.contains("Bölüm"));

    let huge = "ş".repeat(300);
    let capped = sanitize_output_stem(&huge)?;
    assert_eq!(capped.chars().count(), 120);

    for emptyish in ["", "   ", "...", "___", "/\\:", "bad\0name"] {
        assert!(
            sanitize_output_stem(emptyish).is_err(),
            "expected err for `{emptyish:?}`"
        );
    }
    Ok(())
}

#[test]
fn crypto_helpers_handle_empty_file_lengths_and_malformed_minisign() -> TestResult {
    let tmp = TempDir::new()?;
    let empty = tmp.path().join("empty.bin");
    std::fs::write(&empty, b"")?;

    let expected_empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert_eq!(compute_sha256_file(&empty)?, expected_empty);
    assert_eq!(verify_sha256_file(&empty, expected_empty)?, expected_empty);

    assert!(constant_time_eq_bytes(b"", b""));
    assert!(!constant_time_eq_bytes(b"abc", b"ab"));
    assert!(!constant_time_eq_bytes(b"abc", b"abd"));

    assert!(matches!(
        verify_minisign_bytes("", "", b"data"),
        Err(WhixpiError::SignatureVerification(_))
    ));
    assert!(matches!(
        verify_minisign_bytes("line1\nline2\nline3", "sig", b"data"),
        Err(WhixpiError::SignatureVerification(_))
    ));
    assert!(matches!(
        verify_minisign_bytes(
            "bad comment\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
            "sig",
            b"data"
        ),
        Err(WhixpiError::SignatureVerification(_))
    ));
    Ok(())
}
