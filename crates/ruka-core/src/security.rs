//! Salted PBKDF2-HMAC-SHA256 App Lock hashing and constant-time verification
//! built strictly on Rune's native `rune-rand` and `rune-sha` crates.
//!
//! Plaintext passcodes are never persisted or logged.

use rune_sha::{HmacSha256, constant_time_eq, hex_lower};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Default PBKDF2 iteration count balancing strong resistance and fast unlock (~15–40 ms).
pub const DEFAULT_LOCK_ITERATIONS: u32 = 100_000;
/// Minimum required passcode length.
pub const MIN_PASSCODE_LEN: usize = 4;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;

/// Errors returned when setting up or validating App Lock passcodes.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SecurityError {
    #[error("passcode must be at least {MIN_PASSCODE_LEN} characters")]
    PasscodeTooShort,
    #[error("system random number generator failed")]
    EntropyUnavailable,
}

/// Persisted App Lock verifier (salt + PBKDF2-HMAC-SHA256 digest; never plaintext).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppLockConfig {
    pub salt_hex: String,
    pub hash_hex: String,
    pub iterations: u32,
}

/// Derive a 32-byte PBKDF2-HMAC-SHA256 digest (RFC 2898, single block `INT(1)`).
fn pbkdf2_hmac_sha256_32(passcode: &[u8], salt: &[u8], iterations: u32) -> [u8; HASH_LEN] {
    let iters = iterations.max(1);
    let mut prf = HmacSha256::new(passcode);
    prf.update(salt);
    prf.update(1u32.to_be_bytes());
    let mut u = prf.finalize();
    let mut dk = u;
    for _ in 1..iters {
        let mut step = HmacSha256::new(passcode);
        step.update(u);
        u = step.finalize();
        for (out, &byte) in dk.iter_mut().zip(u.iter()) {
            *out ^= byte;
        }
    }
    dk
}

fn decode_hex(raw: &str) -> Option<Vec<u8>> {
    if !raw.is_ascii() || !raw.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for i in (0..raw.len()).step_by(2) {
        out.push(u8::from_str_radix(&raw[i..i + 2], 16).ok()?);
    }
    Some(out)
}

/// Hash a new App Lock passcode with a fresh 128-bit OS CSPRNG salt.
pub fn hash_passcode(passcode: &str) -> Result<AppLockConfig, SecurityError> {
    if passcode.chars().count() < MIN_PASSCODE_LEN {
        return Err(SecurityError::PasscodeTooShort);
    }
    let mut salt = [0u8; SALT_LEN];
    rune_rand::fill_os_random(&mut salt).map_err(|_| SecurityError::EntropyUnavailable)?;
    let hash = pbkdf2_hmac_sha256_32(passcode.as_bytes(), &salt, DEFAULT_LOCK_ITERATIONS);
    Ok(AppLockConfig {
        salt_hex: hex_lower(&salt),
        hash_hex: hex_lower(&hash),
        iterations: DEFAULT_LOCK_ITERATIONS,
    })
}

/// Verify a candidate passcode against `config` using constant-time byte comparison.
pub fn verify_passcode(passcode: &str, config: &AppLockConfig) -> bool {
    let Some(salt) = decode_hex(&config.salt_hex) else {
        return false;
    };
    let Some(expected) = decode_hex(&config.hash_hex) else {
        return false;
    };
    if salt.len() != SALT_LEN || expected.len() != HASH_LEN || config.iterations == 0 {
        return false;
    }
    let derived = pbkdf2_hmac_sha256_32(passcode.as_bytes(), &salt, config.iterations);
    constant_time_eq(&derived, &expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_lock_round_trip_rejects_wrong_and_short_passcodes() {
        assert_eq!(hash_passcode("123"), Err(SecurityError::PasscodeTooShort));
        let cfg1 = hash_passcode("ruka-secret").expect("hash");
        let cfg2 = hash_passcode("ruka-secret").expect("hash 2");
        assert_ne!(cfg1.salt_hex, cfg2.salt_hex, "salts must be unique");
        assert!(verify_passcode("ruka-secret", &cfg1));
        assert!(!verify_passcode("wrong-pass", &cfg1));
        assert!(!verify_passcode("", &cfg1));
    }
}
