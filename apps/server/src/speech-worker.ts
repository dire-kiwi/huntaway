import * as NodeRuntime from "@effect/platform-node/NodeRuntime"
import { Effect, Option, Ref, Schema, Stream } from "effect"
import { Base64 } from "effect/encoding"
import { createHash } from "node:crypto"
import { createReadStream, writeSync } from "node:fs"
import type { TranscribeModel } from "transcribe-cpp"
import { joinTexts, pcmToFloat, splitAtPauses } from "./speech/audio.ts"
import { WorkerAnswer, WorkerRequest } from "./speech/workerProtocol.ts"

const PIECE = 16_000 * 30
const encodeAnswer = Schema.encodeEffect(Schema.fromJsonString(WorkerAnswer))
const decodeRequest = Schema.decodeUnknownEffect(Schema.fromJsonString(WorkerRequest))
const writeLine = (value: WorkerAnswer) =>
  Effect.flatMap(encodeAnswer(value).pipe(Effect.orDie), (line) =>
    Effect.sync(() => {
      const bytes = new TextEncoder().encode(`${line}\n`)
      for (let at = 0; at < bytes.length;) at += writeSync(1, bytes, at)
    }),
  )
const reason = (e: unknown) => (e instanceof Error ? e.message : String(e))

NodeRuntime.runMain(
  Effect.gen(function* () {
    const engine = yield* Effect.tryPromise({ try: () => import("transcribe-cpp"), catch: reason }).pipe(Effect.option)
    const loaded = yield* Ref.make<{ readonly path: string; readonly model: TranscribeModel } | null>(null)

    const modelAt = (path: string) =>
      Effect.gen(function* () {
        if (Option.isNone(engine)) return yield* Effect.fail("transcribe.cpp has no build for this platform")
        const current = yield* Ref.get(loaded)
        if (current?.path === path) return current.model
        if (current !== null) current.model.dispose()
        yield* Ref.set(loaded, null)
        const { TranscribeModel } = engine.value
        const model = yield* Effect.tryPromise({ try: () => TranscribeModel.load(path), catch: reason }).pipe(
          Effect.catch(() => Effect.tryPromise({ try: () => TranscribeModel.load(path, { backend: "cpu" }), catch: reason })),
        )
        yield* Ref.set(loaded, { path, model })
        return model
      })

    const sha256 = (path: string) =>
      Effect.gen(function* () {
        const hash = createHash("sha256")
        yield* Stream.fromAsyncIterable(createReadStream(path), reason).pipe(Stream.runForEach((chunk) => Effect.sync(() => hash.update(chunk))))
        return hash.digest("hex")
      })

    const transcribe = (request: Extract<WorkerRequest, { readonly kind: "transcribe" }>) =>
      Effect.gen(function* () {
        const model = yield* modelAt(request.model)
        const pcm = pcmToFloat(yield* Effect.fromResult(Base64.decode(request.audio)).pipe(Effect.mapError(() => "the audio isn't base64")))
        const max = model.capabilities.maxAudioMs > 0 ? Math.min(PIECE, (model.capabilities.maxAudioMs * 16) / 2) : PIECE
        const pieces = model.supports("long_form") && model.capabilities.maxAudioMs === 0 ? [pcm] : splitAtPauses(pcm, max)
        const texts = yield* Effect.forEach(pieces, (piece) => Effect.tryPromise({ try: () => model.transcribe(piece), catch: reason }), { concurrency: 1 })
        return joinTexts(texts.map((r) => r.text))
      })

    yield* Stream.fromAsyncIterable(process.stdin, reason).pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.filter((line) => line.trim() !== ""),
      Stream.runForEach((line) =>
        decodeRequest(line).pipe(
          Effect.matchEffect({
            onFailure: () => writeLine({ id: -1, ok: false, error: "the request isn't one" }),
            onSuccess: (request) =>
              (request.kind === "sha256" ? sha256(request.path) : transcribe(request)).pipe(
                Effect.match({
                  onFailure: (error): WorkerAnswer => ({ id: request.id, ok: false, error }),
                  onSuccess: (text): WorkerAnswer => ({ id: request.id, ok: true, text }),
                }),
                Effect.flatMap(writeLine),
              ),
          }),
        ),
      ),
    )
    return yield* Effect.sync(() => process.exit(0))
  }),
)
