//! Web push's own cryptography: messages sealed for one browser (RFC 8291), and requests signed as this board's (VAPID).

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

use crate::platform::json;

const RECORD: u32 = 4096;

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn unb64(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}
pub fn public_key(bytes: &[u8]) -> Option<PublicKey> {
    (bytes.len() == 65).then(|| PublicKey::from_sec1_bytes(bytes).ok()).flatten()
}
fn point(key: &PublicKey) -> Vec<u8> {
    key.to_encoded_point(false).as_bytes().to_vec()
}
pub fn new_secret() -> SecretKey {
    SecretKey::random(&mut p256::elliptic_curve::rand_core::OsRng)
}

/// The key the board signs its pushes with, as it is kept.
#[derive(Serialize, Deserialize)]
struct Jwk {
    d: String,
    x: String,
    y: String,
}
pub struct Vapid {
    key: SigningKey,
    pub public: Vec<u8>,
}
impl Vapid {
    pub fn new_text() -> String {
        let key = new_secret();
        let public = point(&key.public_key());
        json!(Jwk { d: b64(&key.to_bytes()), x: b64(&public[1..33]), y: b64(&public[33..]) }).to_string()
    }
    pub fn read(text: &str) -> Option<Self> {
        let jwk: Jwk = json::from_str(text).ok()?;
        let key = SecretKey::from_slice(&unb64(&jwk.d)?).ok()?;
        let public = point(&key.public_key());
        let is_its_own = unb64(&jwk.x)? == public[1..33] && unb64(&jwk.y)? == public[33..];
        is_its_own.then(|| Self { key: key.into(), public })
    }
    /// What says to a push service that a request is this board's.
    pub fn authorization(&self, endpoint: &str, subject: &str, now: i64) -> Result<String, String> {
        let url = reqwest::Url::parse(endpoint).map_err(|_| "the endpoint isn't a URL")?;
        let claims = json!({"aud": url.origin().ascii_serialization(), "exp": now + 12 * 3600, "sub": subject}).to_string();
        let signed = format!("{}.{}", b64(br#"{"typ":"JWT","alg":"ES256"}"#), b64(claims.as_bytes()));
        let signature: Signature = self.key.sign(signed.as_bytes());
        Ok(format!("vapid t={signed}.{}, k={}", b64(&signature.to_bytes()), b64(&self.public)))
    }
}

fn derived<const N: usize>(salt: &[u8], secret: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(Some(salt), secret).expand(info, &mut out).expect("a length that can be derived");
    out
}
/// The key and nonce of a message, by the secret its two ends have in common.
fn content_keys(shared: &[u8], auth: &[u8], theirs: &[u8], ours: &[u8], salt: &[u8]) -> ([u8; 16], [u8; 12]) {
    let secret: [u8; 32] = derived(auth, shared, &[b"WebPush: info\0", theirs, ours].concat());
    (derived(salt, &secret, b"Content-Encoding: aes128gcm\0"), derived(salt, &secret, b"Content-Encoding: nonce\0"))
}
fn shared(ours: &SecretKey, theirs: &PublicKey) -> Vec<u8> {
    p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine()).raw_secret_bytes().to_vec()
}
pub fn encrypt(ours: &SecretKey, salt: [u8; 16], theirs: &[u8], auth: &[u8], text: &[u8]) -> Result<Vec<u8>, String> {
    if text.len() + 17 > RECORD as usize - 86 {
        return Err("the message is too long to push".into());
    }
    let peer = public_key(theirs).ok_or("the subscription's key isn't a P-256 public key")?;
    let own = point(&ours.public_key());
    let (key, nonce) = content_keys(&shared(ours, &peer), auth, theirs, &own, &salt);
    let sealed = Aes128Gcm::new(&key.into()).encrypt(Nonce::from_slice(&nonce), [text, &[2]].concat().as_slice());
    let sealed = sealed.map_err(|_| "couldn't encrypt the message")?;
    Ok([&salt[..], &RECORD.to_be_bytes(), &[u8::try_from(own.len()).unwrap_or_default()], &own, &sealed].concat())
}

/// What a browser with that key reads of a message.
#[cfg(test)]
pub fn decrypt(own: &SecretKey, auth: &[u8], body: &[u8]) -> String {
    let (salt, theirs, sealed) = (&body[..16], &body[21..86], &body[86..]);
    let (key, nonce) = content_keys(&shared(own, &public_key(theirs).unwrap()), auth, &point(&own.public_key()), theirs, salt);
    let mut plain = Aes128Gcm::new(&key.into()).decrypt(Nonce::from_slice(&nonce), sealed).unwrap();
    assert_eq!(plain.pop(), Some(2));
    String::from_utf8(plain).unwrap()
}
#[cfg(test)]
pub fn keys_of(own: &SecretKey, auth: &[u8]) -> crate::contract::types::PushKeys {
    crate::contract::types::PushKeys { p256dh: b64(&point(&own.public_key())), auth: b64(auth) }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_rfcs_own_example() {
        let bytes = |s: &str| unb64(s).unwrap();
        let ours = SecretKey::from_slice(&bytes("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let theirs = SecretKey::from_slice(&bytes("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94")).unwrap();
        let (auth, salt) = (bytes("BTBZMqHH6r4Tts7J_aSIgg"), bytes("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap());
        let said = "When I grow up, I want to be a watermelon";
        let body = encrypt(&ours, salt, &point(&theirs.public_key()), &auth, said.as_bytes()).unwrap();
        let wanted = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";
        assert_eq!(b64(&body), wanted);
        assert_eq!(decrypt(&theirs, &auth, &body), said);
        assert_eq!(encrypt(&ours, salt, &point(&theirs.public_key()), &auth, &[0; 4000]).unwrap_err(), "the message is too long to push");
        assert_eq!(encrypt(&ours, salt, &[4; 65], &auth, b"x").unwrap_err(), "the subscription's key isn't a P-256 public key");
    }

    #[test]
    fn a_request_is_signed_as_the_boards() {
        let vapid = Vapid::read(&Vapid::new_text()).unwrap();
        let header = vapid.authorization("https://fcm.googleapis.com/fcm/send/abc:def", "mailto:me@example.com", 1_000_000).unwrap();
        let (token, key) = header.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
        assert_eq!(unb64(key).unwrap(), vapid.public);
        let (signed, signature) = token.rsplit_once('.').unwrap();
        let signature = Signature::from_slice(&unb64(signature).unwrap()).unwrap();
        VerifyingKey::from_sec1_bytes(&vapid.public).unwrap().verify(signed.as_bytes(), &signature).unwrap();
        let claims: Value = serde_json::from_slice(&unb64(signed.split_once('.').unwrap().1).unwrap()).unwrap();
        assert_eq!(claims, json!({"aud": "https://fcm.googleapis.com", "exp": 1_000_000 + 12 * 3600, "sub": "mailto:me@example.com"}));
        assert!(vapid.authorization("not a url", "x", 0).is_err() && Vapid::read("{}").is_none());
    }
}
