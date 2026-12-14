import { Context, Effect, FiberHandle, FileSystem, Layer, Stream } from "effect"
import { Base64 } from "effect/encoding"
import { HttpClient, HttpClientRequest } from "effect/http"
import { Conflict, Invalid, NotFound, Unavailable } from "@huntaway/contracts"
import type { SpeechDownload, SpeechStatus } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { SettingsRepo } from "../settings/SettingsRepo.ts"
import { pcmProblem } from "./audio.ts"
import { CATALOG, modelUrl, type CatalogModel } from "./catalog.ts"
import { SpeechEngine } from "./SpeechEngine.ts"

const SETTING = "speech_model"
const unavailable = (reason: string) => new Unavailable({ what: "dictation", reason })
const findIn = (catalog: ReadonlyArray<CatalogModel>, id: string) => {
  const m = catalog.find((c) => c.id === id)
  return m === undefined ? Effect.fail(new NotFound({ what: "speech model", id })) : Effect.succeed(m)
}

const makeSpeech = (catalog: ReadonlyArray<CatalogModel>) =>
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const client = yield* HttpClient.HttpClient
    const settings = yield* SettingsRepo
    const engine = yield* SpeechEngine
    const dir = `${config.dataDir}/speech/models`
    let downloading: SpeechDownload | null = null
    let failed: { readonly model: string; readonly reason: string } | null = null
    const fiber = yield* FiberHandle.make<void, never>()

    const fileOf = (m: CatalogModel) => `${dir}/${m.filename}`
    const isInstalled = (m: CatalogModel) => fs.exists(fileOf(m)).pipe(Effect.orElseSucceed(() => false))
    const active = Effect.gen(function* () {
      const chosen = yield* settings.get(SETTING)
      const installed = yield* Effect.filter(catalog, isInstalled, { concurrency: 1 })
      return installed.find((m) => m.id === chosen) ?? installed[0] ?? null
    })

    const status: Effect.Effect<SpeechStatus> = Effect.gen(function* () {
      const models = yield* Effect.forEach(
        catalog,
        (m) =>
          Effect.map(isInstalled(m), (installed) => ({
            id: m.id,
            name: m.name,
            description: m.description,
            size: m.size,
            languages: m.languages,
            recommended: m.recommended,
            installed,
          })),
        { concurrency: 1 },
      )
      return { unsupported: engine.unsupported, models, active: (yield* active)?.id ?? null, downloading, failed }
    })

    const fetchModel = (m: CatalogModel) => {
      const part = `${fileOf(m)}.part`
      return Effect.gen(function* () {
        const res = yield* client.execute(HttpClientRequest.get(modelUrl(m))).pipe(Effect.mapError((e) => `downloading it: ${e.message}`))
        if (res.status < 200 || res.status >= 300) return yield* Effect.fail(`downloading it: HTTP ${res.status}`)
        let received = 0
        yield* res.stream.pipe(
          Stream.mapError((e) => `downloading it: ${e.message}`),
          Stream.tap((chunk) => {
            received += chunk.byteLength
            if (received > m.size) return Effect.fail(`the download is bigger than the model's ${m.size} bytes`)
            downloading = { model: m.id, phase: "downloading", received, total: m.size }
            return Effect.void
          }),
          Stream.run(fs.sink(part)),
          Effect.mapError((e) => (typeof e === "string" ? e : `saving it: ${e.message}`)),
        )
        if (received !== m.size) return yield* Effect.fail(`downloaded ${received} bytes of it, not ${m.size}`)
        downloading = { model: m.id, phase: "verifying", received, total: m.size }
        const sum = yield* engine.sha256(part).pipe(Effect.mapError((e) => `checking it: ${e.reason}`))
        if (sum !== m.sha256) return yield* Effect.fail(`its SHA-256 is ${sum}, not ${m.sha256}`)
        yield* fs.rename(part, fileOf(m)).pipe(Effect.mapError((e) => `putting it in place: ${e.message}`))
        return yield* settings.set(SETTING, m.id)
      }).pipe(
        Effect.catch((reason) => {
          failed = { model: m.id, reason }
          return Effect.logWarning(`downloading the speech model ${m.id} failed: ${reason}`)
        }),
        Effect.ensuring(
          Effect.andThen(
            fs.remove(part, { force: true }).pipe(Effect.ignore),
            Effect.sync(() => void (downloading = null)),
          ),
        ),
      )
    }

    const download = Effect.fn("Speech.download")(function* (id: string) {
      const m = yield* findIn(catalog, id)
      if (engine.unsupported !== null) return yield* unavailable(engine.unsupported)
      if (yield* isInstalled(m)) {
        yield* settings.set(SETTING, m.id)
        return yield* status
      }
      if (downloading !== null) return yield* new Conflict({ reason: "already_running", detail: `${downloading.model} is downloading` })
      downloading = { model: m.id, phase: "downloading", received: 0, total: m.size }
      yield* fs.makeDirectory(dir, { recursive: true }).pipe(
        Effect.mapError((e) => unavailable(`making ${dir}: ${e.message}`)),
        Effect.tapError(() => Effect.sync(() => void (downloading = null))),
      )
      failed = null
      yield* FiberHandle.run(fiber, fetchModel(m))
      return yield* status
    })

    const cancel = Effect.andThen(FiberHandle.clear(fiber), status).pipe(Effect.withSpan("Speech.cancel"))
    const remove = Effect.fn("Speech.remove")(function* (id: string) {
      yield* fs.remove(fileOf(yield* findIn(catalog, id)), { force: true }).pipe(Effect.ignore)
      return yield* status
    })
    const select = Effect.fn("Speech.select")(function* (id: string) {
      const m = yield* findIn(catalog, id)
      if (!(yield* isInstalled(m))) return yield* new NotFound({ what: "installed speech model", id })
      yield* settings.set(SETTING, m.id)
      return yield* status
    })
    const transcribe = Effect.fn("Speech.transcribe")(function* (audio: string) {
      if (engine.unsupported !== null) return yield* unavailable(engine.unsupported)
      const bytes = Base64.decode(audio)
      if (bytes._tag === "Failure") return yield* new Invalid({ field: "audio", reason: "the audio isn't base64" })
      const problem = pcmProblem(bytes.success)
      if (problem !== null) return yield* new Invalid({ field: "audio", reason: problem })
      const m = yield* active
      if (m === null) return yield* unavailable("no speech model is installed: download one in Settings → Voice input")
      return { text: (yield* engine.transcribe(fileOf(m), audio).pipe(Effect.mapError((e) => unavailable(e.reason)))).trim() }
    })

    return { status, download, cancel, remove, select, transcribe, settled: FiberHandle.awaitEmpty(fiber) }
  })

export class Speech extends Context.Service<Speech, Effect.Success<ReturnType<typeof makeSpeech>>>()("huntaway-server/speech/Speech") {
  static readonly make = makeSpeech
  static readonly layer = Layer.effect(Speech, makeSpeech(CATALOG))
}
