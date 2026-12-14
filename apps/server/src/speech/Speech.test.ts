import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, FileSystem, Layer, Ref } from "effect"
import { Digest } from "effect/crypto"
import { Base64 } from "effect/encoding"
import { HttpClient, HttpClientResponse } from "effect/http"
import { TestPlatform } from "@huntaway/testing"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { modelUrl, type CatalogModel } from "./catalog.ts"
import { Speech } from "./Speech.ts"
import { SpeechEngine, SpeechEngineFailed } from "./SpeechEngine.ts"

const BYTES = new TextEncoder().encode("a speech model, in GGUF")
const AUDIO = Base64.encode(new Uint8Array(16_000))
const base = { size: BYTES.byteLength, languages: ["en"], recommended: false } as const
const model = (id: string, sha256: string, revision = "r1"): CatalogModel => ({
  ...base,
  id: `test/${id}`,
  revision,
  name: id,
  description: id,
  filename: `${id}.gguf`,
  sha256,
})

const served = new Map<string, Uint8Array>()
const gate = Ref.makeUnsafe<Deferred.Deferred<void> | null>(null)
const heard = Ref.makeUnsafe<ReadonlyArray<string>>([])

const fakeHttp = HttpClient.make((request, url) =>
  Effect.gen(function* () {
    const wait = yield* Ref.get(gate)
    if (wait !== null) yield* Deferred.await(wait)
    const b = served.get(url.toString())
    return HttpClientResponse.fromWeb(request, b === undefined ? new Response("not found", { status: 404 }) : new Response(b.slice()))
  }),
)

const testSpeech = (catalog: ReadonlyArray<CatalogModel>, unsupported: string | null = null) =>
  Layer.effect(Speech, Speech.make(catalog)).pipe(
    Layer.provideMerge(
      Layer.effect(
        SpeechEngine,
        Effect.gen(function* () {
          const [fs, digest] = [yield* FileSystem.FileSystem, yield* Digest.Digest]
          return SpeechEngine.of({
            unsupported,
            sha256: (p) =>
              fs.readFile(p).pipe(
                Effect.flatMap((b) => digest.digestHex(Digest.sha256, b)),
                Effect.mapError((e) => new SpeechEngineFailed({ reason: e.message })),
              ),
            transcribe: (f) =>
              Effect.as(
                Ref.update(heard, (h) => [...h, f]),
                `  heard with ${f.slice(f.lastIndexOf("/") + 1)}  `,
              ),
          })
        }),
      ),
    ),
    Layer.provideMerge(SettingsRepo.layer),
    Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, fakeHttp)),
    Layer.provideMerge(TestPlatform()),
  )
const shaOf = Effect.flatMap(Digest.Digest, (d) => d.digestHex(Digest.sha256, BYTES)).pipe(Effect.provide(Digest.layerWebCrypto))
const serve = (sha: string, ...names: ReadonlyArray<string>) =>
  names.map((n) => {
    const m = model(n, sha)
    served.set(modelUrl(m), BYTES)
    return m
  })

describe("dictation", () => {
  it.effect("downloads, verifies, selects, removes, transcribes, cancels, and validates errors", () =>
    Effect.flatMap(shaOf, (sha) => {
      const bad = model("bad", "0".repeat(64))
      const missing = model("missing", "0".repeat(64), "gone")
      served.set(modelUrl(bad), BYTES)
      const main = Effect.gen(function* () {
        const speech = yield* Speech
        const before = yield* speech.status
        const bModels = before.models.map((m) => [m.id, m.installed])
        assert.deepStrictEqual(bModels, [
          ["test/small", false],
          ["test/large", false],
        ])
        assert.deepStrictEqual([before.active, (yield* Effect.flip(speech.transcribe(AUDIO)))._tag], [null, "Unavailable"])
        assert.strictEqual((yield* speech.download("test/large")).downloading?.model, "test/large")
        yield* speech.settled
        const after = yield* speech.status
        assert.deepStrictEqual([after.downloading, after.failed, after.active], [null, null, "test/large"])
        assert.deepStrictEqual(
          after.models.map((m) => m.installed),
          [false, true],
        )
        const dir = `${(yield* ServerConfig).dataDir}/speech/models`
        assert.deepStrictEqual(yield* (yield* FileSystem.FileSystem).readDirectory(dir), ["large.gguf"])
        assert.deepStrictEqual(yield* speech.transcribe(AUDIO), { text: "heard with large.gguf" })
        assert.deepStrictEqual(yield* Ref.get(heard), [`${dir}/large.gguf`])
        yield* speech.download("test/small")
        yield* speech.settled
        const actives = [(yield* speech.status).active, (yield* speech.select("test/large")).active, (yield* speech.remove("test/large")).active]
        assert.deepStrictEqual(actives, ["test/small", "test/large", "test/small"])
        assert.strictEqual((yield* Effect.flip(speech.select("test/large")))._tag, "NotFound")
        assert.strictEqual((yield* Effect.flip(speech.download("test/none")))._tag, "NotFound")
      }).pipe(Effect.provide(testSpeech(serve(sha, "small", "large"))))

      const badCheck = Effect.gen(function* () {
        const speech = yield* Speech
        yield* speech.download(bad.id)
        yield* speech.settled
        const s = yield* speech.status
        assert.deepStrictEqual([s.failed?.model, s.active], [bad.id, null])
        assert.include(s.failed?.reason, "SHA-256")
        assert.deepStrictEqual(yield* (yield* FileSystem.FileSystem).readDirectory(`${(yield* ServerConfig).dataDir}/speech/models`), [])
        yield* speech.download(missing.id)
        yield* speech.settled
        assert.include((yield* speech.status).failed?.reason, "HTTP 404")
      }).pipe(Effect.provide(testSpeech([bad, missing])))

      const cancel = Effect.gen(function* () {
        yield* Ref.set(gate, yield* Deferred.make<void>())
        const speech = yield* Speech
        yield* speech.download("test/a")
        assert.strictEqual((yield* Effect.flip(speech.download("test/b")))._tag, "Conflict")
        const c = yield* speech.cancel
        assert.deepStrictEqual([c.downloading, c.failed, c.models.every((m) => !m.installed)], [null, null, true])
      }).pipe(Effect.provide(testSpeech(serve(sha, "a", "b"))), Effect.ensuring(Ref.set(gate, null)))

      const unsupported = Effect.gen(function* () {
        const speech = yield* Speech
        assert.strictEqual((yield* Effect.flip(speech.transcribe(AUDIO)))._tag, "Unavailable")
        assert.strictEqual((yield* speech.status).unsupported, "no build here")
        assert.strictEqual((yield* Effect.flip(speech.download("test/x")))._tag, "Unavailable")
      }).pipe(Effect.provide(testSpeech([model("x", "0".repeat(64))], "no build here")))

      const badPcm = Effect.gen(function* () {
        const speech = yield* Speech
        assert.strictEqual((yield* Effect.flip(speech.transcribe(Base64.encode(new Uint8Array(3)))))._tag, "Invalid")
        assert.strictEqual((yield* Effect.flip(speech.transcribe("not base64!")))._tag, "Invalid")
      }).pipe(Effect.provide(testSpeech([])))

      return Effect.all([main, badCheck, cancel, unsupported, badPcm], { concurrency: 1, discard: true })
    }),
  )
})
