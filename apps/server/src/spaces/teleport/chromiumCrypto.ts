import { Effect } from "effect"
import { Cipher, Digest, Kdf } from "effect/crypto"

const SALT = new TextEncoder().encode("saltysalt")
const IV = new Uint8Array(16).fill(0x20)
const PBKDF2 = Kdf.pbkdf2({ hash: Digest.sha1, iterations: 1 })
export const V10_PASSWORD = new TextEncoder().encode("peanuts")
export const DIGEST_VERSION = 24
export const secretToolArgs = (application: string): ReadonlyArray<string> => ["lookup", "application", application]

export const deriveKey = (kdf: Kdf.Kdf["Service"], secret: Uint8Array): Effect.Effect<Cipher.Key> =>
  kdf.derive(PBKDF2, secret, { salt: SALT, length: 16 }).pipe(
    Effect.flatMap((bytes) => Cipher.key(Cipher.aes128Cbc, bytes)),
    Effect.orDie,
  )

export const versionOf = (encrypted: Uint8Array): string | null => {
  if (encrypted.length < 3) return null
  const p = new TextDecoder().decode(encrypted.subarray(0, 3))
  return /^v\d\d$/u.test(p) ? p : null
}

export const decryptValue = (
  cipher: Cipher.Cipher["Service"],
  digest: Digest.Digest["Service"],
  key: Cipher.Key,
  hostKey: string,
  encrypted: Uint8Array,
  requireDigest: boolean,
): Effect.Effect<Uint8Array | null> =>
  Effect.gen(function* () {
    const body = encrypted.subarray(3)
    if (body.length === 0 || body.length % 16 !== 0) return null
    const plain = yield* cipher.decrypt(key, body, { iv: IV }).pipe(Effect.option)
    if (plain._tag === "None") return null
    const sum = yield* digest.digest(Digest.sha256, new TextEncoder().encode(hostKey))
    if (plain.value.length >= 32 && sum.every((b, i) => b === plain.value[i])) return plain.value.subarray(32)
    return requireDigest ? null : plain.value
  })
