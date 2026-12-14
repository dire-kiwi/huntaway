import { Effect, Option, Queue, Schema } from "effect"
import type { Scope } from "effect"
import { createDecipheriv, createECDH, hkdfSync, randomBytes } from "node:crypto"
import type { ECDH } from "node:crypto"
import type { IncomingHttpHeaders } from "node:http"
import { scopedHttpServer } from "./helpers.ts"

export interface Got {
  readonly path: string
  readonly headers: IncomingHttpHeaders
  readonly body: Uint8Array
}

export interface FakePushService {
  readonly endpoint: (name: string) => string
  readonly next: Effect.Effect<Got>
  readonly waiting: Effect.Effect<ReadonlyArray<Got>>
  readonly answer: (status: number) => Effect.Effect<void>
}

export const fakePushService: Effect.Effect<FakePushService, never, Scope.Scope> = Effect.gen(function* () {
  const queue = yield* Queue.unbounded<Got>()
  const current = { code: 201 }
  const port = yield* scopedHttpServer((req, res, body) => {
    Queue.offerUnsafe(queue, { path: req.url ?? "/", headers: req.headers, body: new Uint8Array(body) })
    res.writeHead(current.code).end()
  })
  return {
    endpoint: (name) => `http://127.0.0.1:${port}/push/${name}`,
    next: Queue.take(queue),
    waiting: Queue.clear(queue),
    answer: (code) =>
      Effect.sync(() => {
        current.code = code
      }),
  }
})

export const PushMessage = Schema.Struct({
  title: Schema.String,
  body: Schema.String,
  url: Schema.String,
  tag: Schema.String,
  task_id: Schema.optional(Schema.String),
  event: Schema.optional(Schema.String),
  request_id: Schema.optional(Schema.String),
})
export type PushMessage = typeof PushMessage.Type

const decodeMessage = Schema.decodeUnknownOption(Schema.fromJsonString(PushMessage))

export interface PushDeviceKeys {
  readonly keys: { readonly p256dh: string; readonly auth: string }
  readonly decrypt: (body: Uint8Array) => string
  readonly read: (body: Uint8Array) => PushMessage
}

export const decryptPush = (ua: ECDH, auth: Uint8Array, body: Uint8Array): string => {
  const buf = Buffer.from(body)
  const salt = buf.subarray(0, 16)
  if (buf.readUInt32BE(16) !== 4096) throw new Error("not one 4096-byte record")
  const idlen = buf[20] ?? 0
  const asPublic = buf.subarray(21, 21 + idlen)
  const sealed = buf.subarray(21 + idlen)
  const ikm = Buffer.from(
    hkdfSync("sha256", ua.computeSecret(asPublic), auth, Buffer.concat([Buffer.from("WebPush: info\0"), ua.getPublicKey(), asPublic]), 32),
  )
  const cek = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: aes128gcm\0"), 16))
  const nonce = Buffer.from(hkdfSync("sha256", ikm, salt, Buffer.from("Content-Encoding: nonce\0"), 12))
  const d = createDecipheriv("aes-128-gcm", cek, nonce)
  d.setAuthTag(sealed.subarray(-16))
  const plain = Buffer.concat([d.update(sealed.subarray(0, -16)), d.final()])
  let end = plain.length
  while (end > 0 && plain[end - 1] === 0) end--
  if (plain[end - 1] !== 2) throw new Error("no last record's delimiter")
  return plain.subarray(0, end - 1).toString()
}

export const pushDevice = (): PushDeviceKeys => {
  const ua = createECDH("prime256v1")
  ua.generateKeys()
  const auth = randomBytes(16)
  const decrypt = (body: Uint8Array) => decryptPush(ua, auth, body)
  return {
    keys: { p256dh: Buffer.from(ua.getPublicKey()).toString("base64url"), auth: Buffer.from(auth).toString("base64url") },
    decrypt,
    read: (body) => Option.getOrThrowWith(decodeMessage(decrypt(body)), () => new Error("a push that isn't a message")),
  }
}
