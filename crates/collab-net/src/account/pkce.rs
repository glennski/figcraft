//! PKCE (RFC 7636) with the S256 method, and the `state` that ties a callback to its request.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

fn random(bytes: usize) -> Result<String, String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| format!("no secure random numbers: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// A code verifier: 256 random bits, 43 characters.
pub fn verifier() -> Result<String, String> {
    random(32)
}

/// The `state` of one authorization request: 128 random bits.
pub fn state() -> Result<String, String> {
    random(16)
}

/// The S256 challenge of `verifier`: `BASE64URL(SHA256(verifier))`.
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()))
}
