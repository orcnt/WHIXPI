pub mod crypto;
pub mod download;
pub mod paths;
pub mod updater;

pub use crypto::{
    compute_sha256_file, constant_time_eq_bytes, verify_minisign_bytes, verify_sha256_file,
};
pub use download::{
    ALLOWED_DOWNLOAD_EXTENSIONS, ALLOWED_DOWNLOAD_HOSTS, FORBIDDEN_DOWNLOAD_EXTENSIONS,
    is_valid_commit_sha40, is_valid_sha256_hex, verify_download_url, verify_redirect_url,
};
pub use paths::{AllowedRootsGuard, is_reserved_windows_name, sanitize_output_stem};
pub use updater::{
    ALLOW_DOWNGRADES, MAX_MANIFEST_BYTES, OFFICIAL_RELEASE_URL_PREFIX, PINNED_RELEASE_PUBKEY,
    PreReleaseId, RELEASE_MANIFEST_SCHEMA_VERSION, ReleaseAsset, ReleaseManifest, SemVer,
    UpdateCheckOutcome, UpdateDecision, evaluate_update_decision, is_release_pubkey_pinned,
    verify_release_url, verify_release_url_with_prefixes, verify_signed_release_manifest,
    verify_signed_release_manifest_with_url_validator,
};
