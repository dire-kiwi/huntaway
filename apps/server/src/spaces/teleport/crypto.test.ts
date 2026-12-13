import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { Cipher, Digest, Kdf, SecureRandom } from "effect/crypto"
import { decryptValue, deriveKey, V10_PASSWORD, versionOf } from "./chromiumCrypto.ts"

const crypto = Layer.mergeAll(Kdf.layerWebCrypto, Cipher.layerWebCrypto, Digest.layerWebCrypto).pipe(Layer.provideMerge(SecureRandom.layerWebCrypto))
const IV = new Uint8Array(16).fill(0x20)
const enc = (s: string) => new TextEncoder().encode(s)
const dec = (b: Uint8Array | null) => new TextDecoder().decode(b ?? new Uint8Array())
const v10 = (body: Uint8Array) => Uint8Array.from([0x76, 0x31, 0x30, ...body])

describe("chromium cookie crypto", () => {
  it.effect("decrypts v10 values with and without Chrome 130+ host digest, and rejects short bodies", () =>
    Effect.gen(function* () {
      const [kdf, cipher, digest] = [yield* Kdf.Kdf, yield* Cipher.Cipher, yield* Digest.Digest]
      const key = yield* deriveKey(kdf, V10_PASSWORD)

      const plainEnc = v10(yield* cipher.encrypt(key, enc("session=abc123"), { iv: IV }))
      assert.strictEqual(versionOf(plainEnc), "v10")
      assert.strictEqual(dec(yield* decryptValue(cipher, digest, key, "github.com", plainEnc, false)), "session=abc123")
      assert.isNull(yield* decryptValue(cipher, digest, key, "github.com", plainEnc, true))

      const sum = yield* digest.digest(Digest.sha256, enc("github.com"))
      const v24Enc = v10(yield* cipher.encrypt(key, Uint8Array.from([...sum, ...enc("v")]), { iv: IV }))
      assert.strictEqual(dec(yield* decryptValue(cipher, digest, key, "github.com", v24Enc, true)), "v")

      assert.isNull(yield* decryptValue(cipher, digest, key, "x.com", Uint8Array.from([0x76, 0x31, 0x30, 1, 2, 3]), false))
    }).pipe(Effect.provide(crypto)),
  )
})
