import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Schema } from "effect"
import { Aead, Kdf, KeyAgreement, KeyFormat, SecureRandom, Signature } from "effect/crypto"
import { createECDH, createPublicKey, verify } from "node:crypto"
import { decryptPush } from "@huntaway/testing"
import { authorization, b64, encrypt, encryptWith, isPublicKey, newVapid, unb64, vapidFrom } from "./crypto.ts"
import type { Crypto } from "./crypto.ts"

const CryptoLive = Layer.mergeAll(KeyAgreement.layerWebCrypto, Kdf.layerWebCrypto, Aead.layerWebCrypto, Signature.layerWebCrypto).pipe(
  Layer.provideMerge(SecureRandom.layerWebCrypto),
)
const services: Effect.Effect<Crypto, never, KeyAgreement.KeyAgreement | Kdf.Kdf | Aead.Aead | Signature.Signature> = Effect.all(
  { agreement: KeyAgreement.KeyAgreement, kdf: Kdf.Kdf, aead: Aead.Aead, signature: Signature.Signature },
  { concurrency: "unbounded" },
)
const bytes = (s: string) => unb64(s) ?? assert.fail(`not base64url: ${s}`)
const enc = (s: string) => new TextEncoder().encode(s)
const json = (s: string) => Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(Buffer.from(s, "base64url").toString())
const jwk = (pub: Uint8Array) => ({ kty: "EC", crv: "P-256", x: b64(pub.subarray(1, 33)), y: b64(pub.subarray(33, 65)) })

describe("push crypto", () => {
  it.effect("encrypts per RFC 8291, randomizes keys/salts, validates inputs, and signs VAPID tokens", () =>
    Effect.gen(function* () {
      const [c, random] = [yield* services, yield* SecureRandom.SecureRandom]
      const asPublic = bytes("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8")
      const privateKey = yield* KeyFormat.decodePrivate(KeyFormat.jwk, KeyAgreement.ecdhP256, {
        ...jwk(asPublic),
        d: "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw",
      })
      const rfcAuth = bytes("BTBZMqHH6r4Tts7J_aSIgg")
      const rfcUa = bytes("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4")
      const body = yield* encryptWith(
        c,
        { privateKey, publicKey: asPublic },
        bytes("DGv6ra1nlYgDCS1FRnbzlw"),
        rfcUa,
        rfcAuth,
        enc("When I grow up, I want to be a watermelon"),
      )
      assert.strictEqual(
        b64(body),
        "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95" +
          "bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
      )
      const uaKey = createECDH("prime256v1")
      uaKey.setPrivateKey(bytes("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"))
      assert.strictEqual(decryptPush(uaKey, rfcAuth, body), "When I grow up, I want to be a watermelon")

      const ua = createECDH("prime256v1")
      ua.generateKeys()
      const auth = new Uint8Array(16).fill(7)
      const [a, b] = [
        yield* encrypt(c, yield* random.randomBytes(16), ua.getPublicKey(), auth, enc("hello")),
        yield* encrypt(c, yield* random.randomBytes(16), ua.getPublicKey(), auth, enc("hello")),
      ]
      assert.notStrictEqual(b64(a.subarray(0, 86)), b64(b.subarray(0, 86)))
      assert.deepStrictEqual([decryptPush(ua, auth, a), decryptPush(ua, auth, b)], ["hello", "hello"])
      const [salt, badKey] = [yield* random.randomBytes(16), new Uint8Array(65).fill(4)]
      assert.strictEqual(
        (yield* Effect.flip(encrypt(c, salt, ua.getPublicKey(), auth, new Uint8Array(4000).fill(120)))).reason,
        "the message is too long to push",
      )
      assert.strictEqual((yield* Effect.flip(encrypt(c, salt, badKey, auth, enc("hello")))).reason, "the subscription's key isn't a P-256 public key")
      assert.deepStrictEqual(
        [yield* isPublicKey(c, ua.getPublicKey()), yield* isPublicKey(c, badKey), yield* isPublicKey(c, ua.getPublicKey().subarray(1))],
        [true, false, false],
      )

      const vapid = yield* vapidFrom(yield* newVapid(c))
      assert.strictEqual(vapid.publicKey.length, 65)
      const header = yield* authorization(c, vapid, "https://fcm.googleapis.com/fcm/send/abc:def", "mailto:me@example.com", 1_000_000)
      assert.isTrue(header.startsWith("vapid t="))
      const [t = "", k = ""] = header.slice("vapid t=".length).split(", k=")
      assert.strictEqual(k, b64(vapid.publicKey))
      const [h = "", claims = "", sig = ""] = t.split(".")
      assert.deepStrictEqual(yield* json(h), { typ: "JWT", alg: "ES256" })
      assert.deepStrictEqual(yield* json(claims), { aud: "https://fcm.googleapis.com", exp: 1_000_000 + 12 * 3600, sub: "mailto:me@example.com" })
      const key = createPublicKey({ key: jwk(bytes(k)), format: "jwk" })
      assert.isTrue(verify("sha256", Buffer.from(`${h}.${claims}`), { key, dsaEncoding: "ieee-p1363" }, bytes(sig)))
      assert.isFalse(verify("sha256", Buffer.from("something else"), { key, dsaEncoding: "ieee-p1363" }, bytes(sig)))
      assert.strictEqual((yield* Effect.flip(authorization(c, vapid, "not a url", "x", 0))).reason, "the endpoint isn't a URL")
    }).pipe(Effect.provide(CryptoLive)),
  )
})
