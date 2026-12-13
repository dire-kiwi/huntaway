import { Effect, Result, Schema } from "effect"
import type { CryptoError } from "effect/crypto"
import { Aead, Kdf, KeyAgreement, KeyFormat, Signature } from "effect/crypto"
import { Base64Url } from "effect/encoding"

export interface Crypto {
  readonly agreement: KeyAgreement.KeyAgreement["Service"]
  readonly kdf: Kdf.Kdf["Service"]
  readonly aead: Aead.Aead["Service"]
  readonly signature: Signature.Signature["Service"]
}

export class PushCryptoFailed extends Schema.TaggedError<PushCryptoFailed, { readonly brand: unique symbol }>()("PushCryptoFailed", {
  reason: Schema.String,
}) {}

const orFail =
  (reason: string) =>
  <A, E, R>(eff: Effect.Effect<A, E, R>): Effect.Effect<A, PushCryptoFailed, R> =>
    Effect.mapError(eff, () => new PushCryptoFailed({ reason }))

export const b64 = (bytes: Uint8Array): string => Base64Url.encode(bytes)

export const unb64 = (text: string): Uint8Array | null => {
  const s = text.replace(/=+$/, "")
  return /^[A-Za-z0-9_-]*$/.test(s) && s.length % 4 !== 1 ? Result.getOrNull(Base64Url.decode(s)) : null
}

const utf8 = new TextEncoder()
const concat = (...parts: ReadonlyArray<Uint8Array>): Uint8Array => {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0))
  let at = 0
  for (const p of parts) {
    out.set(p, at)
    at += p.length
  }
  return out
}

export const VapidJwk = Schema.Struct({ d: Schema.String, x: Schema.String, y: Schema.String })
export type VapidJwk = typeof VapidJwk.Type
export const VapidJson = Schema.fromJsonString(VapidJwk)

export interface Vapid {
  readonly key: Signature.PrivateKey<Signature.Ecdsa<"P-256">>
  readonly publicKey: Uint8Array
}

export const vapidFrom = (jwk: VapidJwk): Effect.Effect<Vapid, PushCryptoFailed> =>
  Effect.gen(function* () {
    const x = unb64(jwk.x)
    const y = unb64(jwk.y)
    if (x === null || y === null || x.length !== 32 || y.length !== 32) return yield* new PushCryptoFailed({ reason: "the VAPID key isn't a P-256 key" })
    const key = yield* KeyFormat.decodePrivate(KeyFormat.jwk, Signature.ecdsaP256, { kty: "EC", crv: "P-256", ...jwk }).pipe(
      orFail("the VAPID key isn't a P-256 key"),
    )
    return { key, publicKey: concat(Uint8Array.of(4), x, y) }
  })

export const newVapid = (c: Crypto): Effect.Effect<VapidJwk, PushCryptoFailed> =>
  Effect.gen(function* () {
    const pair = yield* c.signature.generateKeyPair(Signature.ecdsaP256).pipe(orFail("couldn't make a VAPID key"))
    const jwk = yield* KeyFormat.encode(KeyFormat.jwk, pair.privateKey).pipe(orFail("couldn't keep the VAPID key"))
    if (jwk.d === undefined || jwk.x === undefined || jwk.y === undefined) return yield* new PushCryptoFailed({ reason: "couldn't keep the VAPID key" })
    return { d: jwk.d, x: jwk.x, y: jwk.y }
  })

export const RECORD_SIZE = 4096

export const contentKeys = (
  c: Crypto,
  secret: Uint8Array,
  auth: Uint8Array,
  uaPublic: Uint8Array,
  asPublic: Uint8Array,
  salt: Uint8Array,
): Effect.Effect<{ readonly cek: Uint8Array; readonly nonce: Uint8Array }, CryptoError.CryptoError> =>
  Effect.gen(function* () {
    const ikm = yield* c.kdf.derive(Kdf.hkdfSha256, secret, { salt: auth, info: concat(utf8.encode("WebPush: info\0"), uaPublic, asPublic), length: 32 })
    const cek = yield* c.kdf.derive(Kdf.hkdfSha256, ikm, { salt, info: utf8.encode("Content-Encoding: aes128gcm\0"), length: 16 })
    const nonce = yield* c.kdf.derive(Kdf.hkdfSha256, ikm, { salt, info: utf8.encode("Content-Encoding: nonce\0"), length: 12 })
    return { cek, nonce }
  })

export interface SenderKey {
  readonly privateKey: KeyAgreement.PrivateKey<KeyAgreement.Ecdh<"P-256">>
  readonly publicKey: Uint8Array
}

export const encryptWith = (
  c: Crypto,
  as: SenderKey,
  salt: Uint8Array,
  uaPublic: Uint8Array,
  auth: Uint8Array,
  plaintext: Uint8Array,
): Effect.Effect<Uint8Array, PushCryptoFailed> =>
  Effect.gen(function* () {
    if (plaintext.length + 17 > RECORD_SIZE - 86) return yield* new PushCryptoFailed({ reason: "the message is too long to push" })
    const peer = yield* KeyAgreement.publicKey(KeyAgreement.ecdhP256, uaPublic).pipe(orFail("the subscription's key isn't a P-256 public key"))
    const secret = yield* c.agreement.deriveSharedSecret(as.privateKey, peer).pipe(orFail("the subscription's key isn't a P-256 public key"))
    const { cek, nonce } = yield* contentKeys(c, secret, auth, uaPublic, as.publicKey, salt).pipe(orFail("couldn't derive the message's key"))
    const key = yield* Aead.key(Aead.aes128Gcm, cek).pipe(orFail("couldn't derive the message's key"))
    const sealed = yield* c.aead.encrypt(key, concat(plaintext, Uint8Array.of(2)), { nonce }).pipe(orFail("couldn't encrypt the message"))
    const rs = new Uint8Array(4)
    new DataView(rs.buffer).setUint32(0, RECORD_SIZE)
    return concat(salt, rs, Uint8Array.of(as.publicKey.length), as.publicKey, sealed)
  })

export const encrypt = (
  c: Crypto,
  salt: Uint8Array,
  uaPublic: Uint8Array,
  auth: Uint8Array,
  plaintext: Uint8Array,
): Effect.Effect<Uint8Array, PushCryptoFailed> =>
  Effect.gen(function* () {
    const pair = yield* c.agreement.generateKeyPair(KeyAgreement.ecdhP256).pipe(orFail("couldn't make the message's key"))
    const publicKey = yield* KeyAgreement.toBytes(pair.publicKey).pipe(orFail("couldn't make the message's key"))
    return yield* encryptWith(c, { privateKey: pair.privateKey, publicKey }, salt, uaPublic, auth, plaintext)
  })

export const isPublicKey = (c: Crypto, bytes: Uint8Array): Effect.Effect<boolean> =>
  bytes.length !== 65
    ? Effect.succeed(false)
    : Effect.gen(function* () {
        const pair = yield* c.agreement.generateKeyPair(KeyAgreement.ecdhP256)
        yield* c.agreement.deriveSharedSecret(pair.privateKey, yield* KeyAgreement.publicKey(KeyAgreement.ecdhP256, bytes))
        return true
      }).pipe(Effect.orElseSucceed(() => false))

const ClaimsJson = Schema.fromJsonString(Schema.Struct({ aud: Schema.String, exp: Schema.Int, sub: Schema.String }))
const HEADER = b64(utf8.encode('{"typ":"JWT","alg":"ES256"}'))

export const authorization = (c: Crypto, vapid: Vapid, endpoint: string, sub: string, now: number): Effect.Effect<string, PushCryptoFailed> =>
  Effect.gen(function* () {
    const url = URL.parse(endpoint)
    if (url === null) return yield* new PushCryptoFailed({ reason: "the endpoint isn't a URL" })
    const claims = yield* Schema.encodeEffect(ClaimsJson)({ aud: url.origin, exp: now + 12 * 3600, sub }).pipe(orFail("couldn't write the VAPID claims"))
    const signed = `${HEADER}.${b64(utf8.encode(claims))}`
    const sig = yield* c.signature.sign(vapid.key, utf8.encode(signed)).pipe(orFail("couldn't sign the push"))
    return `vapid t=${signed}.${b64(sig)}, k=${b64(vapid.publicKey)}`
  })
