//! Decrypting a Chromium cookie value on Linux (teleport/chromiumCrypto.ts), after Cua's `chromium_crypto`: the value's
//! 3-byte prefix names the key — `v10` is the fixed `peanuts` password, `v11` the libsecret Safe Storage secret (read by
//! the caller through `secret-tool`), `v20` is app-bound and can't be read by anything but Chrome's own service, so it
//! is skipped. Both `v10` and `v11` derive a 128-bit AES-CBC key: PBKDF2-HMAC-SHA1 over the secret with the fixed
//! `saltysalt` salt and one round, then AES-128-CBC with a fixed IV of 16 spaces and PKCS#7 padding. Chrome 130+ puts
//! the SHA-256 of the row's host_key in front of the plaintext, which is stripped here.

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use sha2::{Digest, Sha256};

const SALT: &[u8] = b"saltysalt";
const IV: [u8; 16] = [0x20; 16];

/// The fixed `v10` password on Linux.
pub const V10_PASSWORD: &[u8] = b"peanuts";

/// The `Cookies` database version (its `meta` row) from which Chrome puts the host_key's SHA-256 in front of each value.
pub const DIGEST_VERSION: i64 = 24;

/// A 128-bit AES-CBC key.
pub type Key = [u8; 16];

/// `secret-tool`'s arguments for a browser's Safe Storage secret: each Chromium-family browser keeps its own, by name.
pub fn secret_tool_args(application: &str) -> [String; 3] {
    ["lookup".into(), "application".into(), application.into()]
}

/// A 128-bit AES-CBC key from a Safe Storage secret.
pub fn derive_key(secret: &[u8]) -> Key {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(secret, SALT, 1, &mut key);
    key
}

/// The 3-byte version prefix of an encrypted value (`v10`, `v11`, `v20`), or None when it has none.
pub fn version_of(encrypted: &[u8]) -> Option<&str> {
    let p = encrypted.get(..3)?;
    (p[0] == b'v' && p[1].is_ascii_digit() && p[2].is_ascii_digit())
        .then(|| std::str::from_utf8(p).ok())
        .flatten()
}

/// Decrypts a `v10`/`v11` cookie value with `key`, strips the host_key digest Chrome 130+ prepends, and returns the
/// plaintext. None when it won't decrypt, or (`require_digest`, a database of [`DIGEST_VERSION`] or later) when the
/// digest isn't there: a wrong key can pass the padding check about one time in 256, and its garbage must not be sent.
pub fn decrypt_value(
    key: &Key,
    host_key: &str,
    encrypted: &[u8],
    require_digest: bool,
) -> Option<Vec<u8>> {
    let body = encrypted.get(3..)?;
    if body.is_empty() || !body.len().is_multiple_of(16) {
        return None;
    }
    let value = cbc::Decryptor::<aes::Aes128>::new(key.into(), &IV.into())
        .decrypt_padded_vec_mut::<Pkcs7>(body)
        .ok()?;
    let sum = Sha256::digest(host_key.as_bytes());
    if value.len() >= 32 && value[..32] == sum[..] {
        return Some(value[32..].to_vec());
    }
    (!require_digest).then_some(value)
}

#[cfg(test)]
mod tests {
    use aes::cipher::BlockEncryptMut;

    use super::*;

    fn encrypt(key: &Key, plain: &[u8]) -> Vec<u8> {
        let mut out = b"v10".to_vec();
        out.extend(
            cbc::Encryptor::<aes::Aes128>::new(key.into(), &IV.into())
                .encrypt_padded_vec_mut::<Pkcs7>(plain),
        );
        out
    }

    #[test]
    fn decrypts_a_v10_value_encrypted_with_the_derived_key() {
        let key = derive_key(V10_PASSWORD);
        let encrypted = encrypt(&key, b"session=abc123");
        assert_eq!(version_of(&encrypted), Some("v10"));
        assert_eq!(
            decrypt_value(&key, "github.com", &encrypted, false).as_deref(),
            Some(&b"session=abc123"[..])
        );
        // A database of version 24 or later has the digest on every value: one without it isn't trusted.
        assert_eq!(decrypt_value(&key, "github.com", &encrypted, true), None);
    }

    #[test]
    fn strips_the_host_key_sha256_prefix_chrome_130_prepends() {
        let key = derive_key(V10_PASSWORD);
        let mut plain = Sha256::digest(b"github.com").to_vec();
        plain.push(b'v');
        let encrypted = encrypt(&key, &plain);
        assert_eq!(
            decrypt_value(&key, "github.com", &encrypted, true).as_deref(),
            Some(&b"v"[..])
        );
    }

    #[test]
    fn none_for_a_short_or_misaligned_body() {
        let key = derive_key(V10_PASSWORD);
        assert_eq!(
            decrypt_value(&key, "x.com", &[0x76, 0x31, 0x30, 1, 2, 3], false),
            None
        );
        assert_eq!(version_of(b"ab"), None);
        assert_eq!(version_of(b"xyz1"), None);
    }

    #[test]
    fn the_v10_key_is_chromiums() {
        // Chromium's well-known Linux v10 key: PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1, 16).
        let hex: String = derive_key(V10_PASSWORD)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(hex, "fd621fe5a2b402539dfa147ca9272778");
    }
}
