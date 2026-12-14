import { Context, Deferred, Effect, Exit, FiberHandle, Layer, Option, Queue, Schema, Scope, Semaphore, Stream } from "effect"
import type { Cause, PlatformError } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { WorkerAnswer, type WorkerRequest } from "./workerProtocol.ts"

export class SpeechEngineFailed extends Schema.TaggedError<SpeechEngineFailed, { readonly brand: unique symbol }>()("SpeechEngineFailed", {
  reason: Schema.String,
}) {}

const SUPPORTED = new Set(["linux-x64", "linux-arm64", "mac-arm64", "mac-x64", "win32-x64"])
const encoder = new TextEncoder()
const encodeRequest = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))
const decodeAnswer = Schema.decodeUnknownOption(Schema.fromJsonString(WorkerAnswer))
const fail = (reason: string) => new SpeechEngineFailed({ reason })
const workerFile = () => decodeURIComponent(new URL(`../speech-worker.${import.meta.url.endsWith(".js") ? "js" : "ts"}`, import.meta.url).pathname)
type ReqBody = WorkerRequest extends infer R ? (R extends unknown ? Omit<R, "id"> : never) : never

export class SpeechEngine extends Context.Service<SpeechEngine>()("huntaway-server/speech/SpeechEngine", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const layerScope = yield* Effect.scope
    const lock = yield* Semaphore.make(1)
    const idle = yield* FiberHandle.make<void, never>()
    let nextId = 0

    const start = Effect.gen(function* () {
      const scope = yield* Scope.fork(layerScope)
      const writes = yield* Queue.unbounded<Uint8Array, Cause.Done>()
      const answers = yield* Queue.unbounded<string>()
      const exited = yield* Deferred.make<string>()
      let errText = ""
      const handle = yield* spawner
        .spawn(
          ChildProcess.make(config.nodeBin, ["--disable-warning=ExperimentalWarning", workerFile()], {
            extendEnv: true,
            killSignal: "SIGKILL",
            stdin: { stream: Stream.fromQueue(writes), endOnDone: true },
            stdout: "pipe",
            stderr: "pipe",
          }),
        )
        .pipe(
          Scope.provide(scope),
          Effect.mapError((e: PlatformError.PlatformError) => fail(`the speech engine couldn't start: ${e.message}`)),
        )
      yield* handle.stdout.pipe(
        Stream.decodeText(),
        Stream.splitLines,
        Stream.runForEach((l) => Queue.offer(answers, l)),
        Effect.ignore,
        Effect.forkIn(scope),
      )
      yield* handle.stderr.pipe(
        Stream.decodeText(),
        Stream.runForEach((c) => Effect.sync(() => void (errText = (errText + c).slice(-2000)))),
        Effect.ignore,
        Effect.forkIn(scope),
      )
      yield* handle.exitCode.pipe(
        Effect.map((code) => `exited (${Number(code)})`),
        Effect.catch((e) => Effect.succeed(`stopped (${e.message})`)),
        Effect.flatMap((why) => Deferred.succeed(exited, why)),
        Effect.forkIn(scope),
      )
      yield* Scope.addFinalizer(scope, Queue.end(writes))

      const ask = (request: WorkerRequest) =>
        Effect.gen(function* () {
          yield* Queue.offer(writes, encoder.encode(`${yield* encodeRequest(request).pipe(Effect.orDie)}\n`))
          const gone = Deferred.await(exited).pipe(
            Effect.flatMap((why) => {
              const last = errText.trim().split("\n").slice(-2).join(" / ")
              return Effect.fail(fail(`the speech engine ${why}${last === "" ? "" : `: ${last}`}`))
            }),
          )
          while (true) {
            const answer = Option.getOrUndefined(decodeAnswer(yield* Effect.raceFirst(Queue.take(answers), gone)))
            if (answer === undefined || answer.id !== request.id) continue
            return answer.ok ? answer.text : yield* fail(answer.error)
          }
        })
      return { ask, gone: Deferred.isDone(exited), scope }
    })

    let current: Effect.Success<typeof start> | null = null
    const stopLater = FiberHandle.run(
      idle,
      Effect.andThen(
        Effect.sleep("10 minutes"),
        lock.withPermit(
          Effect.gen(function* () {
            const w = current
            current = null
            if (w !== null) yield* Scope.close(w.scope, Exit.void)
          }),
        ),
      ),
    )

    const ask = (request: ReqBody) =>
      lock
        .withPermit(
          Effect.gen(function* () {
            yield* FiberHandle.clear(idle)
            if (current === null || (yield* current.gone)) {
              if (current !== null) yield* Scope.close(current.scope, Exit.void)
              current = yield* start
            }
            const w = current
            const stop = Effect.andThen(
              Effect.sync(() => void (current = null)),
              Scope.close(w.scope, Exit.void),
            )
            return yield* w.ask({ ...request, id: nextId++ }).pipe(
              Effect.timeoutOrElse({ duration: "5 minutes", orElse: () => Effect.andThen(stop, Effect.fail(fail("the speech engine took too long"))) }),
              Effect.onInterrupt(() => stop),
            )
          }),
        )
        .pipe(Effect.ensuring(stopLater))

    return {
      unsupported: SUPPORTED.has(config.platform) ? null : `transcribe.cpp has no build for ${config.platform}`,
      transcribe: (model: string, audio: string): Effect.Effect<string, SpeechEngineFailed> => ask({ kind: "transcribe", model, audio }),
      sha256: (path: string): Effect.Effect<string, SpeechEngineFailed> => ask({ kind: "sha256", path }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
