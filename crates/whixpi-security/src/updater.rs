use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use minisign_verify::PublicKey;
use serde::{Deserialize, Serialize};
use url::{Host, Url};
use whixpi_core::{Result, WhixpiError};

use crate::crypto::verify_minisign_bytes;
use crate::download::is_valid_sha256_hex;

/// Pinned official WHIXPI release Minisign (Ed25519) public key.
///
/// Intentionally empty until the offline release signing key ceremony is completed.
/// Because [`is_release_pubkey_pinned`] and [`verify_signed_release_manifest`] are
/// strictly fail-closed, an empty or placeholder key refuses all automatic updates.
pub const PINNED_RELEASE_PUBKEY: &str = "";

/// Strict canonical URL prefix allowed for official WHIXPI release manifests and assets.
pub const OFFICIAL_RELEASE_URL_PREFIX: &str = "https://github.com/orcnt/WHIXPI/releases/";

/// Supported schema version for [`ReleaseManifest`].
pub const RELEASE_MANIFEST_SCHEMA_VERSION: &str = "1.0";

/// Maximum accepted manifest payload size (256 KiB) to prevent memory/CPU DoS.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

/// Maximum accepted Minisign signature text size (16 KiB).
const MAX_SIGNATURE_BYTES: usize = 16 * 1024;

/// Maximum number of assets permitted in a single release manifest.
const MAX_RELEASE_ASSETS: usize = 64;

/// Maximum declared byte size for a single release asset (4 GiB).
const MAX_ASSET_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Hardcoded anti-downgrade policy invariant: downgrades are never permitted.
pub const ALLOW_DOWNGRADES: bool = false;

/// Maximum iterative percent-decoding passes used to detect nested escape bypasses.
const MAX_PERCENT_DECODE_PASSES: usize = 8;

/// Known placeholder substrings that must never be treated as a real pinned key.
const PUBKEY_PLACEHOLDER_MARKERS: &[&str] = &[
    "placeholder",
    "todo",
    "tbd",
    "changeme",
    "replace_me",
    "replaceme",
    "unconfigured",
    "your_pubkey",
    "<pubkey>",
    "dummy",
];

/// A single SemVer 2.0.0 pre-release identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreReleaseId {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PreReleaseId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence
            // than non-numeric identifiers.
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreReleaseId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PreReleaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Numeric(n) => write!(f, "{n}"),
            Self::AlphaNumeric(s) => f.write_str(s),
        }
    }
}

/// Strict SemVer 2.0.0 version representation (`major.minor.patch[-prerelease]`).
///
/// Build metadata (`+...`) is syntax-validated during parsing and ignored for
/// precedence and equality per SemVer 2.0.0 §10.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre_release: Vec<PreReleaseId>,
}

impl SemVer {
    /// Parses a strict SemVer 2.0.0 string (`major.minor.patch[-prerelease][+build]`).
    /// Rejects whitespace, leading `v`, missing components, leading zeros in numeric
    /// identifiers, and invalid characters.
    pub fn parse(input: &str) -> Result<Self> {
        if input.is_empty()
            || input
                .bytes()
                .any(|b| b.is_ascii_whitespace() || !b.is_ascii())
        {
            return Err(WhixpiError::InvalidInput(
                "version must be a strict ASCII SemVer string without whitespace".to_string(),
            ));
        }

        let (without_build, build_opt) = match input.split_once('+') {
            Some((left, build)) => (left, Some(build)),
            None => (input, None),
        };

        if let Some(build) = build_opt {
            validate_build_metadata(build)?;
        }

        let (core, pre_opt) = match without_build.split_once('-') {
            Some((left, pre)) => (left, Some(pre)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major_str = parts.next().ok_or_else(|| {
            WhixpiError::InvalidInput("SemVer missing major component".to_string())
        })?;
        let minor_str = parts.next().ok_or_else(|| {
            WhixpiError::InvalidInput("SemVer missing minor component".to_string())
        })?;
        let patch_str = parts.next().ok_or_else(|| {
            WhixpiError::InvalidInput("SemVer missing patch component".to_string())
        })?;
        if parts.next().is_some() {
            return Err(WhixpiError::InvalidInput(
                "SemVer core must contain exactly major.minor.patch".to_string(),
            ));
        }

        let major = parse_strict_numeric_id(major_str, "major")?;
        let minor = parse_strict_numeric_id(minor_str, "minor")?;
        let patch = parse_strict_numeric_id(patch_str, "patch")?;

        let pre_release = match pre_opt {
            Some(pre) => parse_pre_release(pre)?,
            None => Vec::new(),
        };

        Ok(Self {
            major,
            minor,
            patch,
            pre_release,
        })
    }

    /// Returns `true` if this version carries pre-release identifiers (e.g. `1.0.0-rc.1`).
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        !self.pre_release.is_empty()
    }
}

impl FromStr for SemVer {
    type Err = WhixpiError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre_release.is_empty() {
            f.write_str("-")?;
            for (idx, id) in self.pre_release.iter().enumerate() {
                if idx > 0 {
                    f.write_str(".")?;
                }
                write!(f, "{id}")?;
            }
        }
        Ok(())
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(
                || match (self.pre_release.is_empty(), other.pre_release.is_empty()) {
                    (true, true) => Ordering::Equal,
                    // SemVer 2.0.0 §11.3: a normal version has higher precedence than a pre-release.
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => {
                        for (a, b) in self.pre_release.iter().zip(other.pre_release.iter()) {
                            let ord = a.cmp(b);
                            if ord != Ordering::Equal {
                                return ord;
                            }
                        }
                        // SemVer 2.0.0 §11.4.4: larger set of pre-release fields has higher precedence.
                        self.pre_release.len().cmp(&other.pre_release.len())
                    }
                },
            )
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Downloadable release artifact declared inside a signed [`ReleaseManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseAsset {
    pub platform: String,
    pub url: String,
    pub sha256: String,
    pub bytes: u64,
}

/// Signed GitHub Releases update manifest verified by Minisign (Ed25519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    pub schema_version: String,
    pub version: String,
    pub published_at: String,
    pub release_url: String,
    pub notes_tr: String,
    pub notes_en: String,
    pub assets: Vec<ReleaseAsset>,
}

/// Pure SemVer update policy decision with `ALLOW_DOWNGRADES = false` enforced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateDecision {
    /// Candidate version is strictly newer than current (`candidate > current`).
    UpdateAvailable { current: SemVer, candidate: SemVer },
    /// Candidate version is equal to current (`candidate == current`).
    UpToDate { current: SemVer, candidate: SemVer },
    /// Candidate version is older than current (`candidate < current`).
    /// Unconditionally rejected because `ALLOW_DOWNGRADES` is `false`.
    DowngradeRejected { current: SemVer, candidate: SemVer },
}

/// Fail-closed outcome of [`verify_signed_release_manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckOutcome {
    /// No valid pinned Minisign release public key is configured; fail-closed.
    PubkeyNotPinned,
    /// Cryptographic signature, schema, URLs, SHA-256 digests, and SemVer verified;
    /// a strictly newer release is available.
    UpdateAvailable {
        decision: UpdateDecision,
        manifest: ReleaseManifest,
    },
    /// Signed manifest verified, and the installed version already matches the release.
    UpToDate {
        decision: UpdateDecision,
        manifest: ReleaseManifest,
    },
    /// Signed manifest verified, but candidate version is older than installed.
    /// Manifest is intentionally withheld to prevent accidental downgrade application.
    DowngradeRejected {
        decision: UpdateDecision,
        current: SemVer,
        candidate: SemVer,
    },
}

impl UpdateCheckOutcome {
    /// Returns the verified manifest ONLY when a strictly newer update is approved.
    #[must_use]
    pub const fn approved_manifest(&self) -> Option<&ReleaseManifest> {
        match self {
            Self::UpdateAvailable { manifest, .. } => Some(manifest),
            Self::PubkeyNotPinned | Self::UpToDate { .. } | Self::DowngradeRejected { .. } => None,
        }
    }
}

/// Returns `true` if `pubkey` is a non-empty, non-placeholder, syntactically valid
/// Minisign public key. Returns `false` (fail-closed) for empty strings, placeholders,
/// malformed keys, or zeroed key material.
#[must_use]
pub fn is_release_pubkey_pinned(pubkey: &str) -> bool {
    let trimmed = pubkey.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if PUBKEY_PLACEHOLDER_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return false;
    }

    let lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let key_b64 = match lines.as_slice() {
        [key] => *key,
        [comment, key] if comment.starts_with("untrusted comment:") => *key,
        _ => return false,
    };

    // Reject trivially all-zero base64 key material (24+ consecutive 'A' = 18+ zero bytes).
    if key_b64.contains("AAAAAAAAAAAAAAAAAAAAAAAA") {
        return false;
    }

    PublicKey::from_base64(key_b64).is_ok()
}

/// Evaluates whether `candidate` may update `current`.
///
/// Always enforces `ALLOW_DOWNGRADES = false`: only `candidate > current` yields
/// [`UpdateDecision::UpdateAvailable`].
#[must_use]
pub fn evaluate_update_decision(current: &SemVer, candidate: &SemVer) -> UpdateDecision {
    const {
        assert!(!ALLOW_DOWNGRADES);
    }
    match candidate.cmp(current) {
        Ordering::Greater => UpdateDecision::UpdateAvailable {
            current: current.clone(),
            candidate: candidate.clone(),
        },
        Ordering::Equal => UpdateDecision::UpToDate {
            current: current.clone(),
            candidate: candidate.clone(),
        },
        Ordering::Less => UpdateDecision::DowngradeRejected {
            current: current.clone(),
            candidate: candidate.clone(),
        },
    }
}

/// Validates a release or asset URL against the strict official GitHub Releases
/// allowlist (`https://github.com/orcnt/WHIXPI/releases/`).
pub fn verify_release_url(url: &str) -> Result<()> {
    verify_release_url_with_prefixes(url, &[OFFICIAL_RELEASE_URL_PREFIX])
}

/// Validates a release or asset URL against an explicit list of HTTPS URL prefixes.
///
/// Even when custom prefixes are injected (for tests or controlled mirrors), every
/// prefix and candidate URL is strictly enforced against:
/// - HTTPS-only scheme,
/// - No embedded userinfo (`user:pass@`),
/// - No IPv4/IPv6 literals, `localhost`, `.localhost`, trailing dots, or `..` in host,
/// - No backslashes, control characters, query strings, fragments, traversal segments,
///   empty path segments, or single/nested percent-encoded escapes (`%2e`, `%252e`, `%2f`, `%5c`, `%00`),
/// - Exact path prefix boundary (`prefix` must end with `'/'`, and candidate must have a
///   non-empty relative release path beneath it).
pub fn verify_release_url_with_prefixes(url: &str, allowed_prefixes: &[&str]) -> Result<()> {
    if allowed_prefixes.is_empty() {
        return Err(WhixpiError::SecurityViolation(
            "release URL allowlist is empty (fail-closed)".to_string(),
        ));
    }

    let candidate = parse_and_verify_release_url(url, "release", false)?;
    let cand_host = candidate
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| WhixpiError::SecurityViolation("release URL missing host".to_string()))?;
    let cand_port = candidate.port_or_known_default();
    let cand_path = candidate.path();

    for &prefix_raw in allowed_prefixes {
        let prefix = parse_and_verify_release_url(prefix_raw, "release allowlist prefix", true)?;
        let pref_host = prefix
            .host_str()
            .map(str::to_ascii_lowercase)
            .ok_or_else(|| {
                WhixpiError::SecurityViolation("release allowlist prefix missing host".to_string())
            })?;
        let pref_port = prefix.port_or_known_default();
        let pref_path = prefix.path();

        if cand_host == pref_host
            && cand_port == pref_port
            && cand_path.starts_with(pref_path)
            && cand_path.len() > pref_path.len()
        {
            return Ok(());
        }
    }

    Err(WhixpiError::SecurityViolation(format!(
        "release URL '{url}' is not within the allowlisted release prefixes"
    )))
}

/// Fail-closed verification pipeline for a Minisign-signed GitHub Releases manifest.
///
/// Strict execution order:
/// 1. Check [`is_release_pubkey_pinned`] -> returns `Ok(UpdateCheckOutcome::PubkeyNotPinned)` if unset/invalid.
/// 2. Enforce [`MAX_MANIFEST_BYTES`] (256 KiB) and signature size cap BEFORE crypto/JSON.
/// 3. Parse `current_version` with strict [`SemVer::parse`].
/// 4. Cryptographically verify `manifest_bytes` with [`verify_minisign_bytes`] (Ed25519, pre-hashed) BEFORE parsing JSON.
/// 5. Deserialize JSON strictly with `#[serde(deny_unknown_fields)]`.
/// 6. Validate schema version, metadata, `release_url`, every asset (`platform`, `url`, `sha256`, `bytes`), and candidate `SemVer`.
/// 7. Compare versions with `ALLOW_DOWNGRADES = false`.
pub fn verify_signed_release_manifest(
    current_version: &str,
    manifest_bytes: &[u8],
    signature_text: &str,
    pinned_pubkey: &str,
) -> Result<UpdateCheckOutcome> {
    verify_signed_release_manifest_with_url_validator(
        current_version,
        manifest_bytes,
        signature_text,
        pinned_pubkey,
        verify_release_url,
    )
}

/// Variant of [`verify_signed_release_manifest`] accepting a custom URL allowlist validator
/// (e.g. [`verify_release_url_with_prefixes`] in tests).
pub fn verify_signed_release_manifest_with_url_validator<F>(
    current_version: &str,
    manifest_bytes: &[u8],
    signature_text: &str,
    pinned_pubkey: &str,
    validate_url: F,
) -> Result<UpdateCheckOutcome>
where
    F: Fn(&str) -> Result<()>,
{
    // 1. Fail-closed if no valid release public key is pinned.
    if !is_release_pubkey_pinned(pinned_pubkey) {
        return Ok(UpdateCheckOutcome::PubkeyNotPinned);
    }

    // 2. Enforce strict size caps before any cryptographic or parsing work.
    if manifest_bytes.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "release manifest payload is empty".to_string(),
        ));
    }
    if manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(WhixpiError::SecurityViolation(format!(
            "release manifest exceeds maximum allowed size of {MAX_MANIFEST_BYTES} bytes"
        )));
    }
    if signature_text.trim().is_empty() {
        return Err(WhixpiError::SignatureVerification(
            "release manifest signature is empty".to_string(),
        ));
    }
    if signature_text.len() > MAX_SIGNATURE_BYTES {
        return Err(WhixpiError::SecurityViolation(format!(
            "release manifest signature exceeds maximum allowed size of {MAX_SIGNATURE_BYTES} bytes"
        )));
    }

    // 3. Validate local installed version strictly.
    let current = SemVer::parse(current_version)?;

    // 4. Cryptographically verify signature BEFORE parsing untrusted JSON.
    verify_minisign_bytes(pinned_pubkey, signature_text, manifest_bytes)?;

    // 5. Parse authenticated JSON strictly (`deny_unknown_fields`).
    let manifest: ReleaseManifest = serde_json::from_slice(manifest_bytes).map_err(|err| {
        WhixpiError::Serialization(format!("invalid release manifest JSON: {err}"))
    })?;

    // 6. Validate manifest schema, metadata, URLs, SHA-256 digests, and candidate SemVer.
    if manifest.schema_version != RELEASE_MANIFEST_SCHEMA_VERSION {
        return Err(WhixpiError::InvalidInput(format!(
            "unsupported release manifest schema_version '{}' (expected '{RELEASE_MANIFEST_SCHEMA_VERSION}')",
            manifest.schema_version
        )));
    }

    let candidate = SemVer::parse(&manifest.version)?;
    validate_published_at(&manifest.published_at)?;
    validate_release_notes(&manifest.notes_tr, "notes_tr")?;
    validate_release_notes(&manifest.notes_en, "notes_en")?;
    validate_url(&manifest.release_url)?;
    validate_assets(&manifest.assets, &validate_url)?;

    // 7. Enforce anti-downgrade SemVer policy (`ALLOW_DOWNGRADES = false`).
    let decision = evaluate_update_decision(&current, &candidate);
    match &decision {
        UpdateDecision::UpdateAvailable { .. } => {
            Ok(UpdateCheckOutcome::UpdateAvailable { decision, manifest })
        }
        UpdateDecision::UpToDate { .. } => Ok(UpdateCheckOutcome::UpToDate { decision, manifest }),
        UpdateDecision::DowngradeRejected { current, candidate } => {
            Ok(UpdateCheckOutcome::DowngradeRejected {
                current: current.clone(),
                candidate: candidate.clone(),
                decision,
            })
        }
    }
}

fn validate_published_at(published_at: &str) -> Result<()> {
    let trimmed = published_at.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed != published_at
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(WhixpiError::InvalidInput(
            "release manifest published_at must be a clean non-empty timestamp".to_string(),
        ));
    }
    Ok(())
}

fn validate_release_notes(notes: &str, field_name: &str) -> Result<()> {
    if notes.bytes().any(|b| b == 0) {
        return Err(WhixpiError::SecurityViolation(format!(
            "release manifest {field_name} contains forbidden NUL byte"
        )));
    }
    Ok(())
}

fn validate_assets<F>(assets: &[ReleaseAsset], validate_url: &F) -> Result<()>
where
    F: Fn(&str) -> Result<()>,
{
    if assets.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "release manifest must contain at least one asset".to_string(),
        ));
    }
    if assets.len() > MAX_RELEASE_ASSETS {
        return Err(WhixpiError::SecurityViolation(format!(
            "release manifest exceeds maximum allowed asset count ({MAX_RELEASE_ASSETS})"
        )));
    }

    let mut seen_platforms = HashSet::with_capacity(assets.len());
    for asset in assets {
        validate_platform_id(&asset.platform)?;
        if !seen_platforms.insert(asset.platform.as_str()) {
            return Err(WhixpiError::InvalidInput(format!(
                "duplicate platform '{}' in release manifest assets",
                asset.platform
            )));
        }
        validate_url(&asset.url)?;
        if !is_valid_sha256_hex(&asset.sha256) {
            return Err(WhixpiError::InvalidInput(format!(
                "invalid SHA-256 hex digest for asset '{}'",
                asset.platform
            )));
        }
        if asset.bytes == 0 || asset.bytes > MAX_ASSET_BYTES {
            return Err(WhixpiError::InvalidInput(format!(
                "invalid byte size {} for asset '{}'",
                asset.bytes, asset.platform
            )));
        }
    }

    Ok(())
}

fn validate_platform_id(platform: &str) -> Result<()> {
    if platform.is_empty() || platform.len() > 64 {
        return Err(WhixpiError::InvalidInput(
            "asset platform identifier must be 1..=64 characters".to_string(),
        ));
    }
    let valid_chars = platform
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
    let starts_or_ends_punct = platform.starts_with(['-', '_']) || platform.ends_with(['-', '_']);
    if !valid_chars || starts_or_ends_punct {
        return Err(WhixpiError::InvalidInput(format!(
            "asset platform '{platform}' contains invalid characters"
        )));
    }
    Ok(())
}

fn parse_strict_numeric_id(raw: &str, label: &str) -> Result<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(WhixpiError::InvalidInput(format!(
            "SemVer {label} component '{raw}' must be digits only"
        )));
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return Err(WhixpiError::InvalidInput(format!(
            "SemVer {label} component '{raw}' must not have leading zeros"
        )));
    }
    raw.parse::<u64>().map_err(|_| {
        WhixpiError::InvalidInput(format!("SemVer {label} component '{raw}' overflows u64"))
    })
}

fn parse_pre_release(pre: &str) -> Result<Vec<PreReleaseId>> {
    if pre.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "SemVer pre-release section cannot be empty".to_string(),
        ));
    }
    let mut ids = Vec::new();
    for seg in pre.split('.') {
        if seg.is_empty() {
            return Err(WhixpiError::InvalidInput(
                "SemVer pre-release identifier cannot be empty".to_string(),
            ));
        }
        if !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(WhixpiError::InvalidInput(format!(
                "SemVer pre-release identifier '{seg}' contains invalid characters"
            )));
        }
        if seg.bytes().all(|b| b.is_ascii_digit()) {
            let num = parse_strict_numeric_id(seg, "pre-release")?;
            ids.push(PreReleaseId::Numeric(num));
        } else {
            ids.push(PreReleaseId::AlphaNumeric(seg.to_string()));
        }
    }
    Ok(ids)
}

fn validate_build_metadata(build: &str) -> Result<()> {
    if build.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "SemVer build metadata cannot be empty".to_string(),
        ));
    }
    for seg in build.split('.') {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(WhixpiError::InvalidInput(format!(
                "SemVer build metadata identifier '{seg}' is invalid"
            )));
        }
    }
    Ok(())
}

fn parse_and_verify_release_url(
    raw: &str,
    context: &str,
    require_trailing_slash: bool,
) -> Result<Url> {
    if raw.is_empty() || raw.trim() != raw {
        return Err(WhixpiError::SecurityViolation(format!(
            "{context} URL must not be empty or contain surrounding whitespace"
        )));
    }
    if raw
        .bytes()
        .any(|b| b == b'\\' || b < 0x20 || b == 0x7F || matches!(b, b'?' | b'#'))
    {
        return Err(WhixpiError::SecurityViolation(format!(
            "forbidden character (backslash, control, query, or fragment) in {context} URL"
        )));
    }

    let Some((_, after_scheme)) = raw.split_once("://") else {
        return Err(WhixpiError::SecurityViolation(format!(
            "malformed {context} URL"
        )));
    };

    let after_scheme_lower = after_scheme.to_ascii_lowercase();
    if has_forbidden_percent_escape(&after_scheme_lower) {
        return Err(WhixpiError::SecurityViolation(format!(
            "forbidden percent-encoding or traversal escape in {context} URL"
        )));
    }

    let raw_path = after_scheme
        .find('/')
        .map_or("", |idx| &after_scheme[idx..]);
    if raw_path.is_empty() {
        return Err(WhixpiError::SecurityViolation(format!(
            "{context} URL missing path"
        )));
    }
    if require_trailing_slash && !raw_path.ends_with('/') {
        return Err(WhixpiError::SecurityViolation(format!(
            "{context} URL must end with '/'"
        )));
    }

    let trimmed_for_segments = raw_path
        .strip_prefix('/')
        .unwrap_or(raw_path)
        .strip_suffix('/')
        .unwrap_or(raw_path.strip_prefix('/').unwrap_or(raw_path));
    if trimmed_for_segments.is_empty() {
        return Err(WhixpiError::SecurityViolation(format!(
            "{context} URL path cannot be root-only"
        )));
    }
    for seg in trimmed_for_segments.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(WhixpiError::SecurityViolation(format!(
                "path traversal or empty segment in {context} URL"
            )));
        }
        let seg_lower = seg.to_ascii_lowercase();
        if seg_lower.contains("%2e") || seg_lower.contains("%2f") || seg_lower.contains("%5c") {
            return Err(WhixpiError::SecurityViolation(format!(
                "encoded dot or slash in {context} URL path"
            )));
        }
    }

    let parsed = Url::parse(raw)
        .map_err(|_| WhixpiError::SecurityViolation(format!("malformed {context} URL")))?;

    if parsed.scheme() != "https" {
        return Err(WhixpiError::SecurityViolation(format!(
            "{context} URL must use HTTPS"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(WhixpiError::SecurityViolation(format!(
            "embedded credentials in {context} URL are forbidden"
        )));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(WhixpiError::SecurityViolation(format!(
            "query or fragment in {context} URL is forbidden"
        )));
    }

    match parsed.host() {
        Some(Host::Domain(domain)) => {
            let host_lower = domain.to_ascii_lowercase();
            if host_lower.is_empty()
                || host_lower == "localhost"
                || host_lower.ends_with(".localhost")
                || host_lower.ends_with('.')
                || host_lower.starts_with('.')
                || host_lower.contains("..")
            {
                return Err(WhixpiError::SecurityViolation(format!(
                    "{context} URL host '{host_lower}' is forbidden"
                )));
            }
        }
        Some(Host::Ipv4(_) | Host::Ipv6(_)) | None => {
            return Err(WhixpiError::SecurityViolation(format!(
                "{context} URL must use a valid non-IP domain host"
            )));
        }
    }

    if parsed.port().is_some_and(|p| p != 443) {
        return Err(WhixpiError::SecurityViolation(format!(
            "non-standard HTTPS port in {context} URL is forbidden"
        )));
    }

    Ok(parsed)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Iteratively percent-decodes `input_lower` up to [`MAX_PERCENT_DECODE_PASSES`] passes
/// to catch double/nested/fragmented encodings (`%252e`, `%25%32%65`, `%%32%65`, `%252f`, `%255c`, `%2500`).
fn has_forbidden_percent_escape(input_lower: &str) -> bool {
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
                if matches!(decoded, b'/' | b'\\' | b'?' | b'#')
                    || decoded < 0x20
                    || decoded == 0x7F
                    || (pass >= 1 && decoded == b'.')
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
        if next
            .split(|&b| b == b'/')
            .any(|seg| seg == b".." || seg == b".")
        {
            return true;
        }
        current = next;
    }

    // Reject excessively deep nested percent-encoding chains.
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    // Deterministic TEST-ONLY Ed25519/Minisign keypairs (NEVER used for real releases).
    const TEST_PUBKEY_A: &str = "RWShssPU5fYHGM7C2yWPoGABbvGozOq/XKCbo12dBLDOyffkw5QHTx2h";
    const TEST_PUBKEY_A_TWO_LINE: &str = "untrusted comment: minisign test public key A\nRWShssPU5fYHGM7C2yWPoGABbvGozOq/XKCbo12dBLDOyffkw5QHTx2h";
    const TEST_PUBKEY_B: &str = "RWSId2ZVRDMiEVhsQOqdwBHfPHnexB0HB/PW8xYRZftZxybKAFhGHW9r";

    const MANIFEST_0_2_0: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_0_2_0: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGNue3/oQkvjsTg/4TurqLiD0fnv4SCYt5swwsl5vtrQgrwdGCsNZCwllxcQhqS0LKgERwcnmXOUCEiTEFAy5xw4=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nkSZYmSb45VaSMuX3RGsgJCf+geGOs5OU3WlcI/cui08tm84A/Y/MAFf9NUb+bCkjUYEV8kioKPxJ2dV2i5nUAw==";
    const SIG_0_2_0_LEGACY: &str = "untrusted comment: signature from test-only minisign key\nRWShssPU5fYHGJR55UYQsHCPdboEHuBh7sutlhWmO7nwV/hgJOdAy31mQNMObRYPVsd0sMRvry+yQ98QHzdG6PQ3VhxB4ZfuyQM=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nr37mLD+6IMO8KcWbkw/1BTffOtm7tMTEBIoencibhawX8XrR03BzxgIL3CPgbO8qUmCTgxNFWHuq086kXlrIDQ==";

    const MANIFEST_1_0_0: &[u8] = br#"{"schema_version":"1.0","version":"1.0.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v1.0.0/WHIXPI-portable.zip","sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","bytes":12331008}]}"#;
    const SIG_1_0_0: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGJ+oIdmH81LoASZ4k9CUrSkf9OALHIx8axQpK0TF4IDo0YOTgKGxE+3ZoS4tTvN9xZdOL7nIemk1Yq/7sRJudgU=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\n0nb4AIkUZlw0p7SqUm/OYpoHPa1RBRtzYOTc2dOG//8LHv9VbD5MlQhMJsViWk/KvDupjZXeZ7Rwk6EJryCUBQ==";

    const MANIFEST_0_0_9: &[u8] = br#"{"schema_version":"1.0","version":"0.0.9","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.0.9","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.0.9/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_0_0_9: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGJ+qWibepWS1/BUVSx/+v6VYK3bIaAl7++Y5ClBMpW8jzjQ+HblwyMfm4ZvaO0NIouzLELjMjz4N/HZMRjfUlAQ=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\n/MU9Ks8AA5udxHRtypG+lvrXxeSBApmqL1w4TKCK99xJLWCiGUQAhYGgzpbFKBYQy2yBjip4bfxTxqYEoexjDw==";

    const MANIFEST_0_1_0: &[u8] = br#"{"schema_version":"1.0","version":"0.1.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.1.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.1.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_0_1_0: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGBVTJ526+20mEwH9iQyee85HhBtxP6YdD+5W9yyJffZ7GXlkOzKOkhf0FzM0qlA+j6ETLQlqUIu1x2vVw9Ue8wA=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\niVcM1cx3i8ZaN1w1kYC6YRbZcMp+KqExJMs6w2ijmiO11vi8Y76ejBgB4hZ3A7Hncqe7uGpf3xfBl/vAkdEABQ==";

    const MANIFEST_1_0_0_RC1: &[u8] = br#"{"schema_version":"1.0","version":"1.0.0-rc1","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0-rc1","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v1.0.0-rc1/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_1_0_0_RC1: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGH/L7L5G+dVwLrwhoSLMVmoNtfjyaqJxQmMN6xuBr7nuZq/4ZcML0U24xXMFWou91Y3zu0gCiGhATn7LCzweZg4=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\n4zRc09iPw90Sg04JfZp/xPtuMC+rlfZYqhVLuUJot1atL12kfSiG1fZesNC4OPawu6bpMX4L7jKyMO0i5kVqAg==";

    const MANIFEST_1_0_0_RC_1: &[u8] = br#"{"schema_version":"1.0","version":"1.0.0-rc.1","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0-rc.1","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v1.0.0-rc.1/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_1_0_0_RC_1: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGJhNU6b5XeL9MCkgDkNmdy9foYodOZef/Jb0Pl+zdRC2QoqjoOgy2BzOW1agFHkRxicX/AcRBA49C3wkEmW/TAo=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nhGzGjv95rV+vVwfx/d+B/oAgPEoTMlvzX40wfL7ogn8Ymk64MmiCoMujTm9Ed7UpcMsm6/iXnfaSivzlimQ0Dw==";

    const MANIFEST_HTTP_ASSET: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"http://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_HTTP_ASSET: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGEsAJ90Hqhn8vI1mqN/bUZ7vc+maO0g8tGfk7/Bz2E+ziI3IEV19ZY7pBE9XIX7HCMASx7bAoBGt1hpV3P/YNw8=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\naKbhrAasc4WDROtQLYwh5zkKXHro6u2r6yx/fCv4xXVzRBiv1puVwrLtwuqLgFrJl+6s0IZk5iK2tKChV9S0DA==";

    const MANIFEST_EVIL_HOST: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://evil.example.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_EVIL_HOST: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGAB5DAX7Di2LpFPYWNzRt9PbZef9aGKyNcM57Mc9pCXmSu+mw6wsxRj8ZM70FlsA4BYGQPoD5yyJQe4nxd2W6Qo=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nGjH/DUn/s2PxnQGURLmBTTfzOu3O7sPu+Ho1lO+/j89UDzF++r7hJjKlIzRGRDMY+ATlBcfiAYq37BjICDu9AQ==";

    const MANIFEST_UNKNOWN_FIELD: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}],"injected_field":true}"#;
    const SIG_UNKNOWN_FIELD: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGMfGNwGfnOQDLEJptfOnQGUtDwH/A8l6OB6gByz5OnKwgVjv6IBhEAXKPdKz5EAmE/BKPgaeJwRyZ0P69S1sTw0=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\noGg54HEYNmz9+sYOm+BqUGIiRAniN6ari9P+CIDOJpTz0TAk0a76jDnBCxcKStO8bOH79hPIHiZmApYhrHV0CA==";

    const MANIFEST_BAD_SHA256: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"not-a-valid-sha256","bytes":12331008}]}"#;
    const SIG_BAD_SHA256: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGI4B6/3uTxULyY77AJZ9I18hiEoVaTG+W3qDnO0Xrl1zqwAQwoNMeRowNed4tFDNjIjd+Jnv4fGanyVm9mdvKQQ=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\n63Q+IalMxmQtlqZVSEOnafBfLVXU54ut6LU7aiPotuTVXdmHfjKLdZqXRU5GRKKGJFAOM+mqoFCgv09+L5c5AQ==";

    const MANIFEST_BAD_SCHEMA: &[u8] = br#"{"schema_version":"99.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_BAD_SCHEMA: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGMRN25Zl7vB7MrKxeluqOKoIfOV43wmLYzyCuYI9HSSoxwgpu2LhSIh2MW6aStEA5iXcwN3i98Pan3dltrhYZwU=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nsqqw44SgtOjNLCIWwdpWlfjtIEINkfKwTQaHy2uhFqQk293WLSexCsWw3Wne3QSFm3ddUHlMZTNfl0ffqNzmCQ==";

    const MANIFEST_ZERO_BYTES: &[u8] = br#"{"schema_version":"1.0","version":"0.2.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://github.com/orcnt/WHIXPI/releases/tag/v0.2.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/WHIXPI-portable.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":0}]}"#;
    const SIG_ZERO_BYTES: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGNpu+20jd7fWsDKQAUH5/ZkRS+oQ0CjVyCbuqxSFO7tN9Mci8cau/bkPolnSOavPvA/gUw5Rwgw5ms+1+DCCYwI=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nXyKBQCaryTbNCs+Z7j9CNucZDcbCMY5TKIgTR0T2fg4lU0Jo41j2i+MjOvFV8TxPSpVX0IXbCmzdPE8/+p+wBQ==";

    const MANIFEST_CUSTOM_MIRROR: &[u8] = br#"{"schema_version":"1.0","version":"0.3.0","published_at":"2026-12-29T10:00:00Z","release_url":"https://releases.whixpi.example/official/v0.3.0","notes_tr":"Yeni surum iyilestirmeleri.","notes_en":"New release improvements.","assets":[{"platform":"windows-x86_64-portable","url":"https://releases.whixpi.example/official/v0.3.0/WHIXPI.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":12331008}]}"#;
    const SIG_CUSTOM_MIRROR: &str = "untrusted comment: signature from test-only minisign key\nRUShssPU5fYHGBpON+SQScP6GfsspyhxjPBq8R0c/QXwFTNmh4NiHUQdatmXQ2kWjSdSgGYRyAh4I6JlKlJoMt+7jZnd0x8r4Qg=\ntrusted comment: timestamp:1767000000\tfile:manifest.json\thashed\nJJ/DE39InJUcaUfcdmT4jf4B8vV/JWY+vx+aiEA/IQkV+x9v3zsWv5oCOotn/ENzDkc0+7S5LObkNICrS5/DDQ==";

    // 1. Valid Ed25519/Minisign signed manifest approves strictly newer upgrade.
    #[test]
    fn valid_signed_manifest_approves_upgrade_with_single_and_two_line_pubkey() -> TestResult {
        let outcome =
            verify_signed_release_manifest("0.1.0", MANIFEST_0_2_0, SIG_0_2_0, TEST_PUBKEY_A)?;
        assert!(matches!(
            &outcome,
            UpdateCheckOutcome::UpdateAvailable {
                decision: UpdateDecision::UpdateAvailable { .. },
                manifest,
            } if manifest.version == "0.2.0" && manifest.assets.len() == 1
        ));
        let approved = outcome
            .approved_manifest()
            .ok_or("expected approved manifest for valid upgrade")?;
        assert_eq!(approved.schema_version, RELEASE_MANIFEST_SCHEMA_VERSION);
        assert_eq!(approved.assets[0].platform, "windows-x86_64-portable");

        // Standard two-line minisign.pub format also succeeds.
        let outcome2 = verify_signed_release_manifest(
            "0.2.0",
            MANIFEST_1_0_0,
            SIG_1_0_0,
            TEST_PUBKEY_A_TWO_LINE,
        )?;
        assert!(matches!(
            outcome2,
            UpdateCheckOutcome::UpdateAvailable { .. }
        ));
        assert!(outcome2.approved_manifest().is_some());
        Ok(())
    }

    // 2. Fail-closed when PINNED_RELEASE_PUBKEY is empty, placeholder, or invalid.
    #[test]
    fn unpinned_or_placeholder_pubkey_fails_closed() -> TestResult {
        assert!(!is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY));
        for bad_key in [
            "",
            "   \n\t  ",
            "TODO_INSERT_RELEASE_PUBKEY",
            "PLACEHOLDER_KEY",
            "CHANGEME",
            "untrusted comment: placeholder\nRWShssPU5fYHGM7C2yWPoGABbvGozOq/XKCbo12dBLDOyffkw5QHTx2h",
            "RWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "not-valid-base64!!!",
            "line1\nline2\nline3",
        ] {
            assert!(
                !is_release_pubkey_pinned(bad_key),
                "expected unpinned for `{bad_key}`"
            );
            let outcome =
                verify_signed_release_manifest("0.1.0", MANIFEST_0_2_0, SIG_0_2_0, bad_key)?;
            assert_eq!(outcome, UpdateCheckOutcome::PubkeyNotPinned);
            assert!(outcome.approved_manifest().is_none());
        }
        assert!(is_release_pubkey_pinned(TEST_PUBKEY_A));
        assert!(is_release_pubkey_pinned(TEST_PUBKEY_A_TWO_LINE));
        Ok(())
    }

    // 3. Corrupted signature is rejected with SignatureVerification.
    #[test]
    fn corrupted_signature_is_rejected() {
        let corrupted = SIG_0_2_0.replacen("RUShss", "RUShst", 1);
        let res =
            verify_signed_release_manifest("0.1.0", MANIFEST_0_2_0, &corrupted, TEST_PUBKEY_A);
        assert!(matches!(res, Err(WhixpiError::SignatureVerification(_))));

        let empty_sig = verify_signed_release_manifest("0.1.0", MANIFEST_0_2_0, "", TEST_PUBKEY_A);
        assert!(matches!(
            empty_sig,
            Err(WhixpiError::SignatureVerification(_))
        ));
    }

    // 4. Wrong public key (key B against key A's signature) is rejected.
    #[test]
    fn wrong_pubkey_is_rejected() {
        let res = verify_signed_release_manifest("0.1.0", MANIFEST_0_2_0, SIG_0_2_0, TEST_PUBKEY_B);
        assert!(matches!(res, Err(WhixpiError::SignatureVerification(_))));
    }

    // 5. Single-byte tampering in manifest payload is rejected before JSON parsing.
    #[test]
    fn one_byte_tampered_manifest_is_rejected() -> TestResult {
        let mut tampered = MANIFEST_0_2_0.to_vec();
        let pos = tampered
            .iter()
            .position(|&b| b == b'2')
            .ok_or("expected version digit in manifest")?;
        tampered[pos] = b'3';

        let res = verify_signed_release_manifest("0.1.0", &tampered, SIG_0_2_0, TEST_PUBKEY_A);
        assert!(matches!(res, Err(WhixpiError::SignatureVerification(_))));

        // Even completely invalid JSON with a bad signature must fail on signature FIRST,
        // proving untrusted JSON is never parsed before cryptographic authentication.
        let res_garbage = verify_signed_release_manifest(
            "0.1.0",
            b"{not valid json at all",
            SIG_0_2_0,
            TEST_PUBKEY_A,
        );
        assert!(matches!(
            res_garbage,
            Err(WhixpiError::SignatureVerification(_))
        ));
        Ok(())
    }

    // 6. Legacy non-prehashed Ed25519 signature is rejected (allow_legacy = false).
    #[test]
    fn legacy_non_prehashed_signature_is_rejected() {
        let res = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_0_2_0,
            SIG_0_2_0_LEGACY,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res, Err(WhixpiError::SignatureVerification(_))));
    }

    // 7. Downgrade (0.1.0 -> 0.0.9) is rejected fail-closed (`allow_downgrades = false`).
    #[test]
    fn downgrade_0_1_0_to_0_0_9_is_rejected() -> TestResult {
        const {
            assert!(!ALLOW_DOWNGRADES);
        }
        let outcome =
            verify_signed_release_manifest("0.1.0", MANIFEST_0_0_9, SIG_0_0_9, TEST_PUBKEY_A)?;
        assert!(matches!(
            outcome,
            UpdateCheckOutcome::DowngradeRejected {
                decision: UpdateDecision::DowngradeRejected { .. },
                ref current,
                ref candidate,
            } if *current == SemVer::parse("0.1.0")? && *candidate == SemVer::parse("0.0.9")?
        ));
        assert!(outcome.approved_manifest().is_none());
        Ok(())
    }

    // 8. Equal version (0.1.0 -> 0.1.0) returns UpToDate and does not approve update.
    #[test]
    fn equal_version_returns_up_to_date() -> TestResult {
        let outcome =
            verify_signed_release_manifest("0.1.0", MANIFEST_0_1_0, SIG_0_1_0, TEST_PUBKEY_A)?;
        assert!(matches!(
            outcome,
            UpdateCheckOutcome::UpToDate {
                decision: UpdateDecision::UpToDate { .. },
                ..
            }
        ));
        assert!(outcome.approved_manifest().is_none());
        Ok(())
    }

    // 9. Pre-release downgrade (1.0.0 -> 1.0.0-rc1 and 1.0.0 -> 1.0.0-rc.1) is rejected;
    //    pre-release -> stable upgrade (1.0.0-rc.1 -> 1.0.0) is approved.
    #[test]
    fn prerelease_downgrade_rejected_and_stable_upgrade_approved() -> TestResult {
        let down_rc1 = verify_signed_release_manifest(
            "1.0.0",
            MANIFEST_1_0_0_RC1,
            SIG_1_0_0_RC1,
            TEST_PUBKEY_A,
        )?;
        assert!(matches!(
            down_rc1,
            UpdateCheckOutcome::DowngradeRejected { .. }
        ));
        assert!(down_rc1.approved_manifest().is_none());

        let down_rc_dot_1 = verify_signed_release_manifest(
            "1.0.0",
            MANIFEST_1_0_0_RC_1,
            SIG_1_0_0_RC_1,
            TEST_PUBKEY_A,
        )?;
        assert!(matches!(
            down_rc_dot_1,
            UpdateCheckOutcome::DowngradeRejected { .. }
        ));
        assert!(down_rc_dot_1.approved_manifest().is_none());

        // Upgrading from 1.0.0-rc.1 to stable 1.0.0 succeeds.
        let up_stable =
            verify_signed_release_manifest("1.0.0-rc.1", MANIFEST_1_0_0, SIG_1_0_0, TEST_PUBKEY_A)?;
        assert!(matches!(
            up_stable,
            UpdateCheckOutcome::UpdateAvailable { .. }
        ));
        assert!(up_stable.approved_manifest().is_some());
        Ok(())
    }

    // 10. Oversized manifest (> 256 KiB) is rejected before signature verification.
    #[test]
    fn manifest_exceeding_256kib_is_rejected() {
        let oversized = vec![b' '; MAX_MANIFEST_BYTES + 1];
        let res = verify_signed_release_manifest("0.1.0", &oversized, SIG_0_2_0, TEST_PUBKEY_A);
        assert!(matches!(res, Err(WhixpiError::SecurityViolation(_))));

        // Exact 256 KiB boundary passes size check and reaches signature verification.
        let exact_limit = vec![b' '; MAX_MANIFEST_BYTES];
        let res_exact =
            verify_signed_release_manifest("0.1.0", &exact_limit, SIG_0_2_0, TEST_PUBKEY_A);
        assert!(matches!(
            res_exact,
            Err(WhixpiError::SignatureVerification(_))
        ));

        // Empty manifest is rejected as InvalidInput.
        let res_empty = verify_signed_release_manifest("0.1.0", b"", SIG_0_2_0, TEST_PUBKEY_A);
        assert!(matches!(res_empty, Err(WhixpiError::InvalidInput(_))));
    }

    // 11. Signed manifests with HTTP downgrade or non-allowlisted host URLs are rejected.
    #[test]
    fn signed_manifest_with_http_or_evil_host_url_is_rejected() {
        let res_http = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_HTTP_ASSET,
            SIG_HTTP_ASSET,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res_http, Err(WhixpiError::SecurityViolation(_))));

        let res_evil = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_EVIL_HOST,
            SIG_EVIL_HOST,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res_evil, Err(WhixpiError::SecurityViolation(_))));
    }

    // 12. Comprehensive release URL allowlist attacks (HTTP, IP, localhost, userinfo,
    //     traversal, double-encoding, prefix confusion, query/fragment, ports).
    #[test]
    fn release_url_allowlist_blocks_all_adversarial_urls() -> TestResult {
        verify_release_url("https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0")?;
        verify_release_url(
            "https://github.com/orcnt/WHIXPI/releases/download/v1.0.0/WHIXPI-portable.zip",
        )?;

        let bad_urls = [
            "http://github.com/orcnt/WHIXPI/releases/tag/v1.0.0",
            "ftp://github.com/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://127.0.0.1/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://[::1]/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://localhost/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://sub.localhost/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://user:pass@github.com/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://github.com@evil.com/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://github.com.evil.com/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://github.com./orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://github.com:8443/orcnt/WHIXPI/releases/tag/v1.0.0",
            "https://github.com/orcnt/WHIXPI/releases/",
            "https://github.com/orcnt/WHIXPI/releases-evil/tag/v1.0.0",
            "https://github.com/attacker/WHIXPI/releases/tag/v1.0.0",
            "https://github.com/orcnt/WHIXPI/releases/tag/../../attacker/repo",
            "https://github.com/orcnt/WHIXPI/releases/tag/./v1.0.0",
            "https://github.com/orcnt/WHIXPI/releases//tag/v1.0.0",
            "https://github.com/orcnt/WHIXPI/releases/tag/%2e%2e/evil",
            "https://github.com/orcnt/WHIXPI/releases/tag/%252e%252e/evil",
            "https://github.com/orcnt/WHIXPI/releases/tag/%25%32%65/evil",
            "https://github.com/orcnt/WHIXPI/releases/tag/%%32%65/evil",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1%2f0",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1%252f0",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1%5c0",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1\\0",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1%00.zip",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0?redirect=evil",
            "https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0#frag",
            " https://github.com/orcnt/WHIXPI/releases/tag/v1.0.0",
        ];

        for bad in bad_urls {
            assert!(
                matches!(
                    verify_release_url(bad),
                    Err(WhixpiError::SecurityViolation(_))
                ),
                "expected SecurityViolation for `{bad}`"
            );
        }
        Ok(())
    }

    // 13. Signed manifest with unknown JSON field is rejected (`#[serde(deny_unknown_fields)]`).
    #[test]
    fn unknown_json_field_is_rejected() {
        let res = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_UNKNOWN_FIELD,
            SIG_UNKNOWN_FIELD,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res, Err(WhixpiError::Serialization(_))));

        // Unknown field inside nested ReleaseAsset is also rejected by serde.
        let nested_unknown = r#"{"platform":"windows-x86_64","url":"https://github.com/orcnt/WHIXPI/releases/download/v0.2.0/a.zip","sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":100,"sneaky":1}"#;
        assert!(serde_json::from_str::<ReleaseAsset>(nested_unknown).is_err());
    }

    // 14. Signed manifest with invalid SHA-256 hex digest is rejected.
    #[test]
    fn invalid_asset_sha256_is_rejected() {
        let res = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_BAD_SHA256,
            SIG_BAD_SHA256,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res, Err(WhixpiError::InvalidInput(_))));
    }

    // 15. Signed manifest with unsupported schema_version or 0-byte asset is rejected.
    #[test]
    fn unsupported_schema_and_zero_byte_asset_are_rejected() {
        let res_schema = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_BAD_SCHEMA,
            SIG_BAD_SCHEMA,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res_schema, Err(WhixpiError::InvalidInput(_))));

        let res_zero = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_ZERO_BYTES,
            SIG_ZERO_BYTES,
            TEST_PUBKEY_A,
        );
        assert!(matches!(res_zero, Err(WhixpiError::InvalidInput(_))));
    }

    // 16. Injectable allowlist validator permits controlled mirror in tests while still rejecting
    //     insecure custom prefixes (HTTP, IP, localhost, missing trailing slash).
    #[test]
    fn injectable_url_allowlist_works_and_rejects_insecure_prefixes() -> TestResult {
        // Default official allowlist rejects the custom mirror.
        let res_default = verify_signed_release_manifest(
            "0.1.0",
            MANIFEST_CUSTOM_MIRROR,
            SIG_CUSTOM_MIRROR,
            TEST_PUBKEY_A,
        );
        assert!(matches!(
            res_default,
            Err(WhixpiError::SecurityViolation(_))
        ));

        // Explicit HTTPS mirror prefix succeeds.
        let outcome = verify_signed_release_manifest_with_url_validator(
            "0.1.0",
            MANIFEST_CUSTOM_MIRROR,
            SIG_CUSTOM_MIRROR,
            TEST_PUBKEY_A,
            |u| verify_release_url_with_prefixes(u, &["https://releases.whixpi.example/official/"]),
        )?;
        assert!(matches!(
            outcome,
            UpdateCheckOutcome::UpdateAvailable { .. }
        ));

        // Insecure injected prefixes are rejected fail-closed.
        for bad_prefix in [
            "http://releases.whixpi.example/official/",
            "https://127.0.0.1/official/",
            "https://localhost/official/",
            "https://releases.whixpi.example/official",
        ] {
            let res = verify_release_url_with_prefixes(
                "https://releases.whixpi.example/official/v0.3.0",
                &[bad_prefix],
            );
            assert!(
                matches!(res, Err(WhixpiError::SecurityViolation(_))),
                "expected rejection for insecure prefix `{bad_prefix}`"
            );
        }
        Ok(())
    }

    // 17. Strict SemVer parsing and SemVer 2.0.0 precedence ordering invariants.
    #[test]
    fn semver_parsing_and_precedence_rules() -> TestResult {
        let ordered = [
            "0.0.9",
            "0.1.0",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0-rc.2",
            "1.0.0-rc.10",
            "1.0.0-rc1",
            "1.0.0",
            "1.0.1",
            "1.1.0",
            "2.0.0",
        ];

        let parsed: Vec<SemVer> = ordered
            .iter()
            .map(|s| SemVer::parse(s))
            .collect::<Result<Vec<_>>>()?;

        for window in parsed.windows(2) {
            assert!(
                window[0] < window[1],
                "expected {} < {}",
                window[0],
                window[1]
            );
            assert!(matches!(
                evaluate_update_decision(&window[0], &window[1]),
                UpdateDecision::UpdateAvailable { .. }
            ));
            assert!(matches!(
                evaluate_update_decision(&window[1], &window[0]),
                UpdateDecision::DowngradeRejected { .. }
            ));
            assert!(matches!(
                evaluate_update_decision(&window[0], &window[0]),
                UpdateDecision::UpToDate { .. }
            ));
        }

        // Build metadata is accepted and ignored in precedence.
        assert_eq!(
            SemVer::parse("1.0.0+build.1")?,
            SemVer::parse("1.0.0+build.2")?
        );
        assert_eq!(SemVer::parse("1.0.0-rc.1")?.to_string(), "1.0.0-rc.1");
        assert!(SemVer::parse("1.0.0-rc.1")?.is_prerelease());
        assert!(!SemVer::parse("1.0.0")?.is_prerelease());

        // Malformed SemVer strings are strictly rejected.
        for bad in [
            "",
            "v1.0.0",
            "1.0",
            "1.0.0.0",
            "01.0.0",
            "1.02.0",
            "1.0.03",
            "1.0.0-01",
            "1.0.0-",
            "1.0.0+",
            "1.0.0-rc..1",
            " 1.0.0",
            "1.0.0 ",
            "1.0.0-rc_1",
        ] {
            assert!(
                SemVer::parse(bad).is_err(),
                "expected SemVer parse error for `{bad}`"
            );
        }
        Ok(())
    }

    // 18. Upstream minisign-verify official test vector cross-check via verify_minisign_bytes.
    #[test]
    fn official_minisign_verify_prehashed_vector_passes_and_rejects_tamper() -> TestResult {
        let pk = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        let sig = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";
        assert!(is_release_pubkey_pinned(pk));
        verify_minisign_bytes(pk, sig, b"test")?;
        assert!(matches!(
            verify_minisign_bytes(pk, sig, b"Test"),
            Err(WhixpiError::SignatureVerification(_))
        ));
        Ok(())
    }
}
