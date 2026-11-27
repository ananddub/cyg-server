//! HS256 JSON Web Token verification for matchmaking requests.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;
use serde_json::{Map, Value};
use thiserror::Error;

/// Longest token accepted.
const MAX_TOKEN_LEN: usize = 8 * 1024;
/// Tolerated clock difference with the issuer, in seconds.
const LEEWAY_SECS: u64 = 5;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("malformed token")]
    Malformed,
    #[error("unsupported token algorithm")]
    Algorithm,
    #[error("bad token signature")]
    Signature,
    #[error("token expired or not yet valid")]
    Expired,
}

fn decode_object(part: &str) -> Result<Map<String, Value>, AuthError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| AuthError::Malformed)?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(AuthError::Malformed),
    }
}

/// Verify an HS256 token and return its claims. `exp` is mandatory.
pub fn verify_hs256(
    token: &str,
    secret: &[u8],
    now_unix: u64,
) -> Result<Map<String, Value>, AuthError> {
    if token.len() > MAX_TOKEN_LEN {
        return Err(AuthError::Malformed);
    }
    let (signed, signature) = token.rsplit_once('.').ok_or(AuthError::Malformed)?;
    let (header, payload) = signed.split_once('.').ok_or(AuthError::Malformed)?;
    // The algorithm is fixed by the server; the header may not choose it.
    if decode_object(header)?.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Err(AuthError::Algorithm);
    }
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| AuthError::Malformed)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    hmac::verify(&key, signed.as_bytes(), &signature).map_err(|_| AuthError::Signature)?;

    let claims = decode_object(payload)?;
    let seconds = |name: &str| claims.get(name).and_then(Value::as_f64);
    let now = now_unix as f64;
    let leeway = LEEWAY_SECS as f64;
    match seconds("exp") {
        Some(exp) if now < exp + leeway => {}
        _ => return Err(AuthError::Expired),
    }
    if seconds("nbf").is_some_and(|nbf| now + leeway < nbf) {
        return Err(AuthError::Expired);
    }
    Ok(claims)
}
