use url::Url;
use whixpi_core::{Result, WhixpiError};

/// Exact allowlisted download hostnames (subdomains matched ONLY for `*.hf.co`).
pub const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "huggingface.co",
    "github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// Passive weight and metadata extensions permitted for model downloads.
pub const ALLOWED_DOWNLOAD_EXTENSIONS: &[&str] = &[
    ".onnx",
    ".onnx_data",
    ".gguf",
    ".bin",
    ".safetensors",
    ".json",
    ".txt",
    ".vocab",
    ".model",
    ".tokens",
    ".bpe",
];

/// Executable and unsafe archive/pickle extensions explicitly rejected.
pub const FORBIDDEN_DOWNLOAD_EXTENSIONS: &[&str] = &[
    ".pt", ".pth", ".pkl", ".pickle", ".ckpt", ".exe", ".dll", ".bat", ".cmd", ".ps1", ".sh",
    ".py", ".pyc", ".msi", ".vbs", ".js", ".so", ".dylib",
];

/// Returns `true` if `sha` is exactly 40 ASCII hexadecimal characters.
#[must_use]
pub fn is_valid_commit_sha40(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns `true` if `hex` is exactly 64 ASCII hexadecimal characters.
#[must_use]
pub fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validates an initial model download URL against:
/// 1. HTTPS-only scheme (rejects `http://` downgrade and embedded credentials),
/// 2. Allowlisted hosts (or an explicit valid HTTPS `hf_endpoint_override`),
/// 3. No traversal tokens in path,
/// 4. Immutable 40-char commit SHA pinning for Hugging Face `/resolve/<sha>/` URLs,
/// 5. Strict passive weight extension allowlist (rejects `.pt`, `.pth`, `.pkl`, `.ckpt`, etc.).
pub fn verify_download_url(url: &str, hf_endpoint_override: Option<&str>) -> Result<()> {
    let parsed = parse_and_verify_common(url, hf_endpoint_override, false)?;
    let host_lower = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| WhixpiError::SecurityViolation("download URL missing host".to_string()))?;
    let override_host = parse_override_endpoint(hf_endpoint_override)?.map(|(h, _)| h);

    let is_hf_origin =
        host_lower == "huggingface.co" || override_host.as_deref() == Some(host_lower.as_str());
    let path = parsed.path();
    let path_lower = path.to_ascii_lowercase();

    if is_hf_origin || (host_lower.ends_with(".hf.co") && path_lower.contains("/resolve/")) {
        verify_hf_pinned_path(path, true)?;
    }

    if host_lower == "raw.githubusercontent.com" {
        verify_github_raw_pinned_path(path)?;
    }

    if host_lower == "github.com" {
        verify_github_download_path(path)?;
    }

    verify_passive_extension(path, true)?;
    Ok(())
}

/// Validates an HTTP redirect target URL during a model download.
/// CDN hops (such as `*.hf.co` or `objects.githubusercontent.com`) may serve signed opaque
/// object paths without a file extension or `/resolve/<sha>/`, so extensions are enforced
/// whenever present (blocking all forbidden extensions), while scheme, host allowlist,
/// credentials, traversal, and HF `/resolve/` pinning remain strictly enforced.
pub fn verify_redirect_url(url: &str, hf_endpoint_override: Option<&str>) -> Result<()> {
    let parsed = parse_and_verify_common(url, hf_endpoint_override, true)?;
    let path = parsed.path();
    let path_lower = path.to_ascii_lowercase();
    let host_lower = parsed
        .host_str()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if path_lower.contains("/resolve/") {
        verify_hf_pinned_path(path, true)?;
    }
    if path_lower.starts_with(HF_RESOLVE_CACHE_PREFIX) {
        verify_hf_resolve_cache_commit(path)?;
    }
    if host_lower == "raw.githubusercontent.com" {
        verify_github_raw_pinned_path(path)?;
    }
    if host_lower == "github.com" {
        verify_github_download_path(path)?;
    }

    if let Some(last_seg) = extract_hf_resolve_cache_filename(path) {
        verify_passive_extension(last_seg, true)?;
    } else {
        verify_passive_extension(path, false)?;
    }
    Ok(())
}

fn parse_and_verify_common(
    url: &str,
    hf_endpoint_override: Option<&str>,
    allow_hf_resolve_cache_encoded_slash: bool,
) -> Result<Url> {
    verify_raw_url_safety(url, "download", allow_hf_resolve_cache_encoded_slash)?;

    let parsed = Url::parse(url)
        .map_err(|_| WhixpiError::SecurityViolation("malformed download URL".to_string()))?;

    if parsed.scheme() != "https" {
        return Err(WhixpiError::SecurityViolation(
            "only HTTPS download URLs are allowed".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(WhixpiError::SecurityViolation(
            "embedded credentials in download URL are forbidden".to_string(),
        ));
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| WhixpiError::SecurityViolation("download URL missing host".to_string()))?;
    let host_lower = host.to_ascii_lowercase();
    if host_lower.ends_with('.') || host_lower.contains("..") {
        return Err(WhixpiError::SecurityViolation(
            "invalid download host format".to_string(),
        ));
    }

    let override_ep = parse_override_endpoint(hf_endpoint_override)?;
    let matches_override = match &override_ep {
        Some((ov_host, ov_port)) => {
            host_lower == *ov_host && parsed.port_or_known_default() == Some(*ov_port)
        }
        None => false,
    };

    let matches_builtin =
        is_builtin_allowed_host(&host_lower) && parsed.port().is_none_or(|p| p == 443);

    if !matches_builtin && !matches_override {
        return Err(WhixpiError::SecurityViolation(format!(
            "download host '{host_lower}' is not in the allowlist"
        )));
    }

    let is_hf_origin = (host_lower == "huggingface.co" && parsed.port().is_none_or(|p| p == 443))
        || matches_override;
    let path_str = parsed.path();
    let path_lower = path_str.to_ascii_lowercase();
    let hf_resolve_cache_ok = allow_hf_resolve_cache_encoded_slash
        && is_hf_origin
        && is_safe_hf_resolve_cache_path(path_str);

    if path_lower.contains('\0')
        || (!hf_resolve_cache_ok && has_forbidden_percent_escape(&path_lower, true))
        || path_lower.contains("%2e%2e")
        || path_lower.contains(".%2e")
        || path_lower.contains("%2e.")
        || path_lower.contains('\\')
        || path_str.split('/').any(|seg| seg == "..")
    {
        return Err(WhixpiError::SecurityViolation(
            "path traversal or forbidden escape sequence in download URL".to_string(),
        ));
    }

    Ok(parsed)
}

const MAX_PERCENT_DECODE_PASSES: usize = 8;

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Simulates iterative percent-decoding (handles fragmented/mixed nested encodings such as
/// `%25%32%65`, `%25%32e`, `%252%65`, `%25%35%63`, `%25%30%30`, `%25%32%66`, `%%32%65`, etc.)
/// and rejects decoded `/`, `\`, `\0`, control characters, `..` segments, and nested `.`.
fn has_forbidden_percent_escape(input_lower: &str, block_nested_dot: bool) -> bool {
    if !input_lower.contains('%') {
        return false;
    }

    let mut current = input_lower.as_bytes().to_vec();
    for pass in 0..MAX_PERCENT_DECODE_PASSES {
        let mut next = Vec::with_capacity(current.len());
        let mut changed = false;
        let mut i = 0usize;

        while i < current.len() {
            if current[i] == b'%'
                && let (Some(&hi), Some(&lo)) = (current.get(i + 1), current.get(i + 2))
                && let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo))
            {
                let decoded = (h << 4) | l;
                if matches!(decoded, b'/' | b'\\')
                    || decoded < 0x20
                    || decoded == 0x7F
                    || (block_nested_dot && pass >= 1 && decoded == b'.')
                {
                    return true;
                }
                next.push(decoded);
                changed = true;
                i += 3;
                continue;
            }
            next.push(current[i]);
            i += 1;
        }

        if !changed {
            return false;
        }
        if next.split(|&b| b == b'/').any(|seg| seg == b"..") {
            return true;
        }
        current = next;
    }

    // Reject excessively deep nested percent-encoding chains (e.g. > 8 layers of `%25`).
    true
}

/// Validates raw URL text BEFORE `url::Url::parse` can normalize `\` -> `/` or collapse `..`.
fn verify_raw_url_safety(
    raw: &str,
    context: &str,
    allow_hf_resolve_cache_encoded_slash: bool,
) -> Result<()> {
    if raw.bytes().any(|b| b == b'\\' || b < 0x20 || b == 0x7F) {
        return Err(WhixpiError::SecurityViolation(format!(
            "forbidden backslash or control character in {context} URL"
        )));
    }

    let Some((_, after_scheme)) = raw.split_once("://") else {
        return Err(WhixpiError::SecurityViolation(format!(
            "malformed {context} URL"
        )));
    };

    let before_qf = after_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let (raw_authority, raw_path) = before_qf.find('/').map_or((before_qf, ""), |idx| {
        (&before_qf[..idx], &before_qf[idx..])
    });

    if has_forbidden_percent_escape(&raw_authority.to_ascii_lowercase(), true) {
        return Err(WhixpiError::SecurityViolation(format!(
            "path traversal or forbidden escape sequence in {context} URL"
        )));
    }

    let hf_resolve_cache_ok =
        allow_hf_resolve_cache_encoded_slash && is_safe_hf_resolve_cache_path(raw_path);
    if !hf_resolve_cache_ok && has_forbidden_percent_escape(&raw_path.to_ascii_lowercase(), true) {
        return Err(WhixpiError::SecurityViolation(format!(
            "path traversal or forbidden escape sequence in {context} URL"
        )));
    }

    let raw_path_lower = raw_path.to_ascii_lowercase();
    if raw_path.split('/').any(|seg| seg == "..")
        || raw_path_lower.contains("%2e%2e")
        || raw_path_lower.contains(".%2e")
        || raw_path_lower.contains("%2e.")
    {
        return Err(WhixpiError::SecurityViolation(format!(
            "path traversal or forbidden escape sequence in {context} URL"
        )));
    }

    Ok(())
}

const HF_RESOLVE_CACHE_PREFIX: &str = "/api/resolve-cache/models/";

/// Hugging Face redirects small subdirectory files (e.g. `onnx/tokens.txt`, `onnx/config.json`)
/// to `/api/resolve-cache/models/<owner>/<repo>/<40-hex-sha>/onnx%2Ftokens.txt?...`.
/// Permit single-level percent-encoded slash (`%2F` / `%2f`) *strictly* inside that pinned
/// redirect path while still forbidding traversal, empty segments, double encoding, backslashes,
/// control characters, and non-passive file extensions.
fn split_hf_resolve_cache_encoded_segments(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix(HF_RESOLVE_CACHE_PREFIX)?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let commit = parts.next()?;
    let encoded_rel = parts.next()?;
    // Exactly 4 slash-separated segments after prefix (the relative file path uses `%2F`).
    if parts.next().is_some() {
        return None;
    }
    for fixed in [owner, repo] {
        if fixed.is_empty()
            || fixed == "."
            || fixed == ".."
            || fixed.contains('%')
            || fixed.contains('\\')
        {
            return None;
        }
    }
    if !is_valid_commit_sha40(commit) || encoded_rel.is_empty() {
        return None;
    }
    // Split on literal ASCII-case-insensitive `%2F` (`%2f` / `%2F`) only.
    let bytes = encoded_rel.as_bytes();
    let mut segs = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut saw_encoded_slash = false;
    while i < bytes.len() {
        if i + 2 < bytes.len()
            && bytes[i] == b'%'
            && bytes[i + 1] == b'2'
            && matches!(bytes[i + 2], b'f' | b'F')
        {
            segs.push(&encoded_rel[start..i]);
            i += 3;
            start = i;
            saw_encoded_slash = true;
            continue;
        }
        i += 1;
    }
    segs.push(&encoded_rel[start..]);
    if !saw_encoded_slash || segs.len() < 2 {
        return None;
    }
    for seg in &segs {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return None;
        }
        if has_forbidden_percent_escape(&seg.to_ascii_lowercase(), true) {
            return None;
        }
    }
    Some(segs)
}

fn is_safe_hf_resolve_cache_path(path: &str) -> bool {
    let Some(segs) = split_hf_resolve_cache_encoded_segments(path) else {
        return false;
    };
    segs.last()
        .is_some_and(|last| verify_passive_extension(last, true).is_ok())
}

fn extract_hf_resolve_cache_filename(path: &str) -> Option<&str> {
    split_hf_resolve_cache_encoded_segments(path).and_then(|segs| segs.last().copied())
}

fn parse_override_endpoint(override_opt: Option<&str>) -> Result<Option<(String, u16)>> {
    let Some(untrimmed) = override_opt else {
        return Ok(None);
    };
    if untrimmed.trim().is_empty() {
        return Ok(None);
    }
    if untrimmed
        .bytes()
        .any(|b| b == b'\\' || b < 0x20 || b == 0x7F)
    {
        return Err(WhixpiError::SecurityViolation(
            "forbidden backslash or control character in hf_endpoint_override URL".to_string(),
        ));
    }
    let raw = untrimmed.trim_matches(' ');
    verify_raw_url_safety(raw, "hf_endpoint_override", false)?;
    let parsed = Url::parse(raw).map_err(|_| {
        WhixpiError::SecurityViolation("malformed hf_endpoint_override URL".to_string())
    })?;
    if parsed.scheme() != "https" {
        return Err(WhixpiError::SecurityViolation(
            "hf_endpoint_override must use HTTPS".to_string(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(WhixpiError::SecurityViolation(
            "hf_endpoint_override must not contain credentials".to_string(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| {
            WhixpiError::SecurityViolation("hf_endpoint_override missing host".to_string())
        })?
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with('.')
        || host.contains("..")
        || matches!(parsed.host(), Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)))
    {
        return Err(WhixpiError::SecurityViolation(
            "hf_endpoint_override host must be a valid non-local domain name".to_string(),
        ));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    Ok(Some((host, port)))
}

fn is_builtin_allowed_host(host_lower: &str) -> bool {
    if ALLOWED_DOWNLOAD_HOSTS.contains(&host_lower) {
        return true;
    }
    // Allow strict subdomains of `.hf.co` (e.g. `cas-bridge.xethub.hf.co`, `cdn-lfs.hf.co`).
    host_lower.len() > ".hf.co".len()
        && host_lower.ends_with(".hf.co")
        && !host_lower.starts_with('.')
}

fn verify_hf_pinned_path(path: &str, required: bool) -> Result<()> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    // Valid HF pinned resolve paths:
    // - `/<owner>/<repo>/resolve/<sha40>/<file...>`
    // - `/datasets/<owner>/<repo>/resolve/<sha40>/<file...>`
    let resolve_idx = if segs
        .first()
        .is_some_and(|s| s.eq_ignore_ascii_case("datasets"))
    {
        3
    } else {
        2
    };

    let has_resolve_at_expected = segs
        .get(resolve_idx)
        .is_some_and(|s| s.eq_ignore_ascii_case("resolve"));

    if !has_resolve_at_expected {
        if required {
            return Err(WhixpiError::SecurityViolation(
                "Hugging Face download URL must use /<owner>/<repo>/resolve/<40-hex-commit-sha>/<file>".to_string(),
            ));
        }
        return Ok(());
    }

    // Ensure owner/repo segments before `resolve` are non-empty and not moving ref keywords.
    for seg in &segs[..resolve_idx] {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return Err(WhixpiError::SecurityViolation(
                "Hugging Face URL contains invalid repository path segment".to_string(),
            ));
        }
    }

    let commit = segs.get(resolve_idx + 1).copied().unwrap_or("");
    if !is_valid_commit_sha40(commit) {
        return Err(WhixpiError::SecurityViolation(
            "Hugging Face URL must pin a 40-character hex commit SHA (moving refs like /resolve/main/ are forbidden)".to_string(),
        ));
    }
    if segs.len() <= resolve_idx + 2 || segs[resolve_idx + 2..].iter().any(|s| s.is_empty()) {
        return Err(WhixpiError::SecurityViolation(
            "Hugging Face URL missing target file path after commit SHA".to_string(),
        ));
    }
    Ok(())
}

/// Validates `/api/resolve-cache/models/<owner>/<repo>/<40-hex-sha>/<file>` regardless of `%2F`.
fn verify_hf_resolve_cache_commit(path: &str) -> Result<()> {
    let lower = path.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix(HF_RESOLVE_CACHE_PREFIX) else {
        return Ok(());
    };
    let segs: Vec<&str> = rest.split('/').collect();
    let commit = segs.get(2).copied().unwrap_or("");
    if segs.len() < 4 || segs[0].is_empty() || segs[1].is_empty() || !is_valid_commit_sha40(commit)
    {
        return Err(WhixpiError::SecurityViolation(
            "Hugging Face resolve-cache redirect must pin a 40-character hex commit SHA"
                .to_string(),
        ));
    }
    Ok(())
}

/// Validates `raw.githubusercontent.com/<owner>/<repo>/<40-hex-commit-sha>/<file>` pinning.
fn verify_github_raw_pinned_path(path: &str) -> Result<()> {
    let mut segs = path.trim_start_matches('/').split('/');
    let owner = segs.next().unwrap_or("");
    let repo = segs.next().unwrap_or("");
    let commit = segs.next().unwrap_or("");
    let file = segs.next().unwrap_or("");
    if owner.is_empty() || repo.is_empty() || file.is_empty() || !is_valid_commit_sha40(commit) {
        return Err(WhixpiError::SecurityViolation(
            "raw.githubusercontent.com URL must pin a 40-character hex commit SHA".to_string(),
        ));
    }
    Ok(())
}

/// Validates `github.com` download URLs: permits immutable release tag downloads
/// (`/<owner>/<repo>/releases/download/<tag>/<file>`, forbidding `latest`) and
/// commit-pinned raw files (`/<owner>/<repo>/raw/<sha40>/<file>`).
fn verify_github_download_path(path: &str) -> Result<()> {
    let segs: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if segs.len() < 5 || segs[0].is_empty() || segs[1].is_empty() {
        return Err(WhixpiError::SecurityViolation(
            "github.com download URL must reference a pinned release asset or commit-pinned raw path".to_string(),
        ));
    }
    if segs[2].eq_ignore_ascii_case("releases")
        && segs[3].eq_ignore_ascii_case("download")
        && segs.len() >= 6
        && !segs[4].is_empty()
        && !segs[4].eq_ignore_ascii_case("latest")
        && !segs[5].is_empty()
    {
        return Ok(());
    }
    if segs[2].eq_ignore_ascii_case("raw") && is_valid_commit_sha40(segs[3]) && !segs[4].is_empty()
    {
        return Ok(());
    }
    Err(WhixpiError::SecurityViolation(
        "github.com moving ref URLs (e.g. /raw/main/ or /releases/latest/) are forbidden"
            .to_string(),
    ))
}

fn percent_decode_single_pass(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn verify_passive_extension(path: &str, require_allowed: bool) -> Result<()> {
    let raw_filename = path.rsplit('/').next().unwrap_or("");
    let decoded = percent_decode_single_pass(raw_filename).to_ascii_lowercase();
    if decoded.is_empty() {
        if require_allowed {
            return Err(WhixpiError::SecurityViolation(
                "download URL missing target filename".to_string(),
            ));
        }
        return Ok(());
    }

    let stripped = decoded.trim_end_matches(|c: char| c == '.' || c.is_ascii_whitespace());

    // Explicitly reject forbidden extensions (including percent-encoded and trailing-dot bypasses).
    for ext in FORBIDDEN_DOWNLOAD_EXTENSIONS {
        if decoded.ends_with(ext) || stripped.ends_with(ext) {
            return Err(WhixpiError::SecurityViolation(format!(
                "forbidden download file extension '{ext}'"
            )));
        }
    }

    if decoded != stripped {
        return Err(WhixpiError::SecurityViolation(
            "download filename must not contain trailing dots or whitespace".to_string(),
        ));
    }

    let matches_allowed = ALLOWED_DOWNLOAD_EXTENSIONS
        .iter()
        .any(|ext| decoded.ends_with(ext));

    if require_allowed && !matches_allowed {
        return Err(WhixpiError::SecurityViolation(
            "download file extension is not in the passive weight allowlist".to_string(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod f1_download_tests {
    use super::*;

    #[test]
    fn percent_encoded_and_trailing_dot_extensions_are_rejected() {
        let sha = "a".repeat(40);
        assert!(verify_redirect_url("https://cdn-lfs.hf.co/obj/setup.%65xe", None).is_err());
        assert!(verify_redirect_url("https://cdn-lfs.hf.co/obj/setup.exe.", None).is_err());
        assert!(
            verify_download_url(
                &format!("https://huggingface.co/org/repo/resolve/{sha}/model.onnx."),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn hf_raw_resolve_spoof_and_github_moving_refs_are_rejected() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        // Spoofed /raw/main/resolve/<sha>/ must be rejected
        assert!(
            verify_download_url(
                &format!("https://huggingface.co/org/repo/raw/main/resolve/{sha}/model.onnx"),
                None
            )
            .is_err()
        );
        // Uppercase /RESOLVE/main/ redirect must be rejected
        assert!(
            verify_redirect_url(
                "https://huggingface.co/org/repo/RESOLVE/main/model.onnx",
                None
            )
            .is_err()
        );
        // Non-%2F resolve-cache with moving ref `main` must be rejected
        assert!(
            verify_redirect_url(
                "https://huggingface.co/api/resolve-cache/models/org/repo/main/model.onnx",
                None
            )
            .is_err()
        );
        // Moving github.com refs must be rejected
        assert!(
            verify_download_url("https://github.com/org/repo/raw/main/model.onnx", None).is_err()
        );
        assert!(
            verify_download_url(
                "https://github.com/org/repo/releases/latest/download/model.bin",
                None
            )
            .is_err()
        );
        // Valid pinned github.com release download & raw SHA still pass
        assert!(
            verify_download_url(
                "https://github.com/org/repo/releases/download/v1.0.0/model.bin",
                None
            )
            .is_ok()
        );
        assert!(
            verify_download_url(
                &format!("https://github.com/org/repo/raw/{sha}/tokens.txt"),
                None
            )
            .is_ok()
        );
    }
}
