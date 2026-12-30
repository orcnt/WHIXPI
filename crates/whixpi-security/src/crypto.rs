use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};
use whixpi_core::{Result, WhixpiError};

use crate::download::is_valid_sha256_hex;

const HASH_BUF_SIZE: usize = 64 * 1024;

/// Compares two byte slices without early exit on first differing byte.
#[must_use]
pub fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Streams a file through SHA-256 and returns the lowercase 64-char hex digest.
pub fn compute_sha256_file(path: &Path) -> Result<String> {
    let digest = compute_sha256_digest(path)?;
    Ok(hex::encode(digest))
}

/// Streams `path` through SHA-256 and verifies it against `expected_hex` in constant time.
/// Returns the lowercase computed digest on success, or `WhixpiError::ModelHashMismatch`
/// on mismatch (without exposing the full local path).
pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<String> {
    let expected_trimmed = expected_hex.trim();
    if !is_valid_sha256_hex(expected_trimmed) {
        return Err(WhixpiError::InvalidInput(
            "expected SHA-256 must be a 64-character hex string".to_string(),
        ));
    }
    let expected_lower = expected_trimmed.to_ascii_lowercase();
    let expected_bytes = hex::decode(&expected_lower).map_err(|_| {
        WhixpiError::InvalidInput("expected SHA-256 hex decoding failed".to_string())
    })?;

    let actual_bytes = compute_sha256_digest(path)?;
    let actual_hex = hex::encode(actual_bytes);

    if constant_time_eq_bytes(&actual_bytes, &expected_bytes) {
        Ok(actual_hex)
    } else {
        let model_id = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown".to_string());
        Err(WhixpiError::ModelHashMismatch {
            model_id,
            expected: expected_lower,
            actual: actual_hex,
        })
    }
}

/// Verifies a Minisign / Ed25519 signature (`minisign-verify 0.3.2`) over `payload`.
/// Accepts either a raw base64 public key line or a standard two-line Minisign `.pub` block.
pub fn verify_minisign_bytes(public_key: &str, signature_text: &str, payload: &[u8]) -> Result<()> {
    let key_b64 = extract_minisign_pubkey_base64(public_key)?;
    let pk = PublicKey::from_base64(key_b64)
        .map_err(|e| WhixpiError::SignatureVerification(format!("invalid public key: {e}")))?;
    let sig = Signature::decode(signature_text.trim())
        .map_err(|e| WhixpiError::SignatureVerification(format!("invalid signature: {e}")))?;
    pk.verify(payload, &sig, false)
        .map_err(|e| WhixpiError::SignatureVerification(format!("signature mismatch: {e}")))
}

fn extract_minisign_pubkey_base64(public_key: &str) -> Result<&str> {
    let lines: Vec<&str> = public_key
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    match lines.as_slice() {
        [key] => Ok(key),
        [comment, key] if comment.starts_with("untrusted comment:") => Ok(key),
        _ => Err(WhixpiError::SignatureVerification(
            "invalid public key format".to_string(),
        )),
    }
}

fn compute_sha256_digest(path: &Path) -> Result<[u8; 32]> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(HASH_BUF_SIZE, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_BUF_SIZE];

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    let result = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    Ok(out)
}
