//! Web Push's cryptography (apps/server/src/push/crypto.ts): encrypting a message for a subscription (RFC 8291,
//! `aes128gcm` of RFC 8188) and signing a push with the board's VAPID key (RFC 8292), on RustCrypto's `p256`, `hkdf`
//! and `aes-gcm` where the TypeScript has WebCrypto. The words of every failure are the TypeScript's: a device's
//! `last_error` shows them.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use hkdf::Hkdf;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

/// URL-safe base64 without padding, as `Base64Url.encode` writes it.
pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Decoding as `Base64Url.decode`: no padding needed, trailing bits allowed.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

/// URL-safe base64, padding allowed (browsers send none, some libraries add it); None for anything else.
pub fn unb64(text: &str) -> Option<Vec<u8>> {
    let s = text.trim_end_matches('=');
    if !s
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        || s.len() % 4 == 1
    {
        return None;
    }
    LENIENT.decode(s).ok()
}

/// The board's VAPID key as kept (the `vapid_key` secret): a P-256 JWK's private scalar and public point, base64url,
/// written in this order (`{"d":…,"x":…,"y":…}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VapidJwk {
    pub d: String,
    pub x: String,
    pub y: String,
}

/// The board's VAPID key: pushes are signed with it, and browsers subscribe with its public point.
#[derive(Clone)]
pub struct Vapid {
    pub key: SigningKey,
    /// The public key as browsers take it (`applicationServerKey`): an uncompressed point, 65 bytes.
    pub public_key: Vec<u8>,
}

const NOT_P256: &str = "the VAPID key isn't a P-256 key";

/// The key from its JWK: the point must be on the curve and the scalar a key.
pub fn vapid_from(jwk: &VapidJwk) -> Result<Vapid, String> {
    let (Some(x), Some(y), Some(d)) = (unb64(&jwk.x), unb64(&jwk.y), unb64(&jwk.d)) else {
        return Err(NOT_P256.into());
    };
    if x.len() != 32 || y.len() != 32 {
        return Err(NOT_P256.into());
    }
    let mut point = vec![4u8];
    point.extend_from_slice(&x);
    point.extend_from_slice(&y);
    let public = PublicKey::from_sec1_bytes(&point).map_err(|_| NOT_P256.to_string())?;
    let secret = SecretKey::from_slice(&d).map_err(|_| NOT_P256.to_string())?;
    // WebCrypto refuses a JWK whose `d` isn't the point's.
    if secret.public_key() != public {
        return Err(NOT_P256.into());
    }
    Ok(Vapid {
        key: SigningKey::from(secret),
        public_key: point,
    })
}

/// A new VAPID key's JWK.
pub fn new_vapid() -> VapidJwk {
    let secret = SecretKey::random(&mut OsRng);
    let point = secret.public_key().to_encoded_point(false);
    VapidJwk {
        d: b64(&secret.to_bytes()),
        x: b64(point.x().expect("an uncompressed point has x")),
        y: b64(point.y().expect("an uncompressed point has y")),
    }
}

/// The size of the one record a push message is (RFC 8188's `rs`), which is at most 4096.
pub const RECORD_SIZE: u32 = 4096;

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) {
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, out)
        .expect("HKDF-SHA256 gives up to 8 KB");
}

/// The content encryption key and nonce of a message with `salt`, for the subscription's key and auth secret (RFC
/// 8291 3.3, 3.4).
pub fn content_keys(
    secret: &[u8],
    auth: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    salt: &[u8],
) -> ([u8; 16], [u8; 12]) {
    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(ua_public);
    info.extend_from_slice(as_public);
    let mut ikm = [0u8; 32];
    hkdf(auth, secret, &info, &mut ikm);
    let mut cek = [0u8; 16];
    hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", &mut cek);
    let mut nonce = [0u8; 12];
    hkdf(salt, &ikm, b"Content-Encoding: nonce\0", &mut nonce);
    (cek, nonce)
}

/// Whether `bytes` is a P-256 public key (an uncompressed point on the curve), as a subscription's `p256dh` must be.
pub fn is_public_key(bytes: &[u8]) -> bool {
    bytes.len() == 65 && bytes[0] == 4 && PublicKey::from_sec1_bytes(bytes).is_ok()
}

/// `plaintext` encrypted with sender key `sender` and `salt` for a subscription's public key (`p256dh`, an
/// uncompressed point) and auth secret: the body of the push request (`Content-Encoding: aes128gcm`).
pub fn encrypt_with(
    sender: &SecretKey,
    salt: &[u8],
    ua_public: &[u8],
    auth: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    // One record, the last: the text and its padding delimiter (2), and no padding.
    if plaintext.len() + 1 + 16 > RECORD_SIZE as usize - 86 {
        return Err("the message is too long to push".into());
    }
    let not_key = || "the subscription's key isn't a P-256 public key".to_string();
    if !is_public_key(ua_public) {
        return Err(not_key());
    }
    let peer = PublicKey::from_sec1_bytes(ua_public).map_err(|_| not_key())?;
    let shared = p256::ecdh::diffie_hellman(sender.to_nonzero_scalar(), peer.as_affine());
    let as_public = sender.public_key().to_encoded_point(false);
    let as_public = as_public.as_bytes();
    let (cek, nonce) = content_keys(shared.raw_secret_bytes(), auth, ua_public, as_public, salt);
    let cipher =
        Aes128Gcm::new_from_slice(&cek).map_err(|_| "couldn't derive the message's key")?;
    let mut record = plaintext.to_vec();
    record.push(2);
    let sealed = cipher
        .encrypt(Nonce::from_slice(&nonce), record.as_slice())
        .map_err(|_| "couldn't encrypt the message")?;
    // salt, record size, the sender's public key as the key id, then the record.
    let mut out = Vec::with_capacity(salt.len() + 5 + as_public.len() + sealed.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(as_public.len() as u8);
    out.extend_from_slice(as_public);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// `encrypt_with` a new sender key: each message gets its own (and its own salt, from the caller).
pub fn encrypt(
    salt: &[u8],
    ua_public: &[u8],
    auth: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    encrypt_with(
        &SecretKey::random(&mut OsRng),
        salt,
        ua_public,
        auth,
        plaintext,
    )
}

/// `n` random bytes.
pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    OsRng.fill_bytes(&mut out);
    out
}

#[derive(Serialize)]
struct Claims<'a> {
    aud: &'a str,
    exp: i64,
    sub: &'a str,
}

/// `{"typ":"JWT","alg":"ES256"}`, base64url.
const HEADER: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJFUzI1NiJ9";

/// The `Authorization` header for a push to `endpoint`: a token signed with the board's key, for the push service's
/// origin, valid for 12 hours from `now` (a Unix time in seconds), naming `sub` (who runs the board) for push services
/// to contact.
pub fn authorization(vapid: &Vapid, endpoint: &str, sub: &str, now: i64) -> Result<String, String> {
    let url = url::Url::parse(endpoint).map_err(|_| "the endpoint isn't a URL")?;
    let origin = url.origin().ascii_serialization();
    let claims = serde_json::to_string(&Claims {
        aud: &origin,
        exp: now + 12 * 3600,
        sub,
    })
    .map_err(|_| "couldn't write the VAPID claims")?;
    let signed = format!("{HEADER}.{}", b64(claims.as_bytes()));
    // ES256: ECDSA's raw `r‖s`.
    let sig: Signature = vapid.key.sign(signed.as_bytes());
    Ok(format!(
        "vapid t={signed}.{}, k={}",
        b64(&sig.to_bytes()),
        b64(&vapid.public_key)
    ))
}

/// A push body decrypted with a device's key and auth secret (packages/testing's `decryptPush`): for tests, and for
/// the parity check's recording endpoint.
pub fn decrypt(device: &SecretKey, auth: &[u8], body: &[u8]) -> Result<Vec<u8>, String> {
    if body.len() < 21 {
        return Err("too short".into());
    }
    let salt = &body[..16];
    let id_len = body[20] as usize;
    let as_public = body.get(21..21 + id_len).ok_or("too short")?;
    let sealed = &body[21 + id_len..];
    let peer = PublicKey::from_sec1_bytes(as_public).map_err(|_| "not a key")?;
    let shared = p256::ecdh::diffie_hellman(device.to_nonzero_scalar(), peer.as_affine());
    let ua_public = device.public_key().to_encoded_point(false);
    let (cek, nonce) = content_keys(
        shared.raw_secret_bytes(),
        auth,
        ua_public.as_bytes(),
        as_public,
        salt,
    );
    let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|_| "key")?;
    let mut plain = cipher
        .decrypt(Nonce::from_slice(&nonce), sealed)
        .map_err(|_| "doesn't decrypt")?;
    // The padding delimiter of the last record, and any padding after it.
    while plain.last() == Some(&0) {
        plain.pop();
    }
    if plain.pop() != Some(2) {
        return Err("no last record's delimiter".into());
    }
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;

    fn bytes(s: &str) -> Vec<u8> {
        unb64(s).unwrap_or_else(|| panic!("not base64url: {s}"))
    }

    fn json(s: &str) -> serde_json::Value {
        serde_json::from_slice(&bytes(s)).unwrap()
    }

    #[test]
    fn encrypts_as_rfc_8291s_example_does_and_the_user_agents_key_reads_it() {
        // RFC 8291, section 5 and appendix A.
        let sender =
            SecretKey::from_slice(&bytes("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        assert_eq!(
            b64(sender.public_key().to_encoded_point(false).as_bytes()),
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
        );
        let salt = bytes("DGv6ra1nlYgDCS1FRnbzlw");
        let ua_public = bytes(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        );
        let auth = bytes("BTBZMqHH6r4Tts7J_aSIgg");
        let body = encrypt_with(
            &sender,
            &salt,
            &ua_public,
            &auth,
            b"When I grow up, I want to be a watermelon",
        )
        .unwrap();
        assert_eq!(
            b64(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
        let ua =
            SecretKey::from_slice(&bytes("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94")).unwrap();
        assert_eq!(
            decrypt(&ua, &auth, &body).unwrap(),
            b"When I grow up, I want to be a watermelon"
        );
    }

    #[test]
    fn gives_each_message_its_own_key_and_salt_and_refuses_one_too_long_or_a_key_that_isnt_one() {
        let ua = SecretKey::random(&mut OsRng);
        let ua_public = ua.public_key().to_encoded_point(false).as_bytes().to_vec();
        let auth = [7u8; 16];
        let a = encrypt(&random_bytes(16), &ua_public, &auth, b"hello").unwrap();
        let b = encrypt(&random_bytes(16), &ua_public, &auth, b"hello").unwrap();
        assert_ne!(b64(&a[..86]), b64(&b[..86]));
        assert_eq!(decrypt(&ua, &auth, &a).unwrap(), b"hello");
        assert_eq!(decrypt(&ua, &auth, &b).unwrap(), b"hello");
        let salt = random_bytes(16);
        assert_eq!(
            encrypt(&salt, &ua_public, &auth, &[120u8; 4000]).unwrap_err(),
            "the message is too long to push"
        );
        assert_eq!(
            encrypt(&salt, &[4u8; 65], &auth, b"hello").unwrap_err(),
            "the subscription's key isn't a P-256 public key"
        );
        assert!(is_public_key(&ua_public));
        assert!(!is_public_key(&[4u8; 65]));
        assert!(!is_public_key(&ua_public[1..]));
    }

    #[test]
    fn signs_a_token_for_the_push_services_origin_valid_for_12_hours() {
        let vapid = vapid_from(&new_vapid()).unwrap();
        assert_eq!(vapid.public_key.len(), 65);
        let header = authorization(
            &vapid,
            "https://fcm.googleapis.com/fcm/send/abc:def",
            "mailto:me@example.com",
            1_000_000,
        )
        .unwrap();
        let rest = header.strip_prefix("vapid t=").unwrap();
        let (t, k) = rest.split_once(", k=").unwrap();
        assert_eq!(k, b64(&vapid.public_key));
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(
            json(parts[0]),
            serde_json::json!({"typ": "JWT", "alg": "ES256"})
        );
        assert_eq!(
            json(parts[1]),
            serde_json::json!({"aud": "https://fcm.googleapis.com", "exp": 1_000_000 + 12 * 3600, "sub": "mailto:me@example.com"})
        );
        let key = VerifyingKey::from_sec1_bytes(&bytes(k)).unwrap();
        let sig = Signature::from_slice(&bytes(parts[2])).unwrap();
        assert!(
            key.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
                .is_ok()
        );
        assert!(key.verify(b"something else", &sig).is_err());
        assert_eq!(
            authorization(&vapid, "not a url", "x", 0).unwrap_err(),
            "the endpoint isn't a URL"
        );
    }

    #[test]
    fn reads_base64url_as_effect_does() {
        assert_eq!(unb64("AQ=="), Some(vec![1]));
        assert_eq!(unb64("AQ"), Some(vec![1]));
        assert_eq!(unb64("A"), None);
        assert_eq!(unb64("a+b"), None);
        assert_eq!(HEADER, b64(br#"{"typ":"JWT","alg":"ES256"}"#));
        let jwk = new_vapid();
        let mut other = new_vapid();
        other.d = jwk.d.clone();
        assert_eq!(vapid_from(&other).err().as_deref(), Some(NOT_P256));
    }
}
