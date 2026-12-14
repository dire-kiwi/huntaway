import { Deferred, Effect, Queue, Ref, Schema } from "effect"
import type { Cause, Scope } from "effect"
import { ChildProcess } from "effect/process"
import type { ChildProcessSpawner } from "effect/process"
import { isRecord, parseJson, startStdioRpc } from "../adapterSupport.ts"

export class AppServerError extends Schema.TaggedError<AppServerError, { readonly brand: unique symbol }>()("AppServerError", {
  method: Schema.String,
  reason: Schema.String,
}) {}

export type Incoming = Readonly<Record<string, unknown>>

export interface AppServerOptions {
  readonly program: string
  readonly overrides?: ReadonlyArray<string> | undefined
  readonly cwd: string
  readonly env?: Readonly<Record<string, string | undefined>> | undefined
  readonly stderr?: "inherit" | "ignore" | undefined
}

export interface AppServer {
  readonly request: (method: string, params: unknown) => Effect.Effect<unknown, AppServerError>
  readonly notify: (method: string, params?: unknown) => Effect.Effect<void>
  readonly initialize: (version: string) => Effect.Effect<unknown, AppServerError>
  readonly next: Effect.Effect<Incoming | null>
  readonly respond: (id: unknown, result: unknown) => Effect.Effect<void>
  readonly respondError: (id: unknown, message: string) => Effect.Effect<void>
  readonly exitStatus: Effect.Effect<string | null>
  readonly exited: Effect.Effect<string>
}

export const errorText = (e: AppServerError): string => (e.method === "" ? e.reason : `${e.method}: ${e.reason}`)

export const appServer = Effect.fnUntraced(function* (
  options: AppServerOptions,
): Effect.fn.Return<AppServer, AppServerError, Scope.Scope | ChildProcessSpawner.ChildProcessSpawner> {
  const incoming = yield* Queue.unbounded<Incoming, Cause.Done>()
  const pending = yield* Ref.make<ReadonlyMap<number, { readonly method: string; readonly done: Deferred.Deferred<unknown, AppServerError> }>>(new Map())
  const status = yield* Ref.make<string | null>(null)
  const args = [...(options.overrides ?? []).flatMap((o) => ["-c", o]), "app-server"]

  const ended = Effect.gen(function* () {
    const waiting = yield* Ref.getAndSet(pending, new Map())
    for (const p of waiting.values()) {
      yield* Deferred.fail(p.done, new AppServerError({ method: "", reason: `codex app-server exited during ${p.method}` }))
    }
    yield* Queue.end(incoming)
  })

  const onLine = Effect.fnUntraced(function* (line: string) {
    const v = parseJson(line)
    if (!isRecord(v)) return
    if ("method" in v) {
      yield* Queue.offer(incoming, v)
      return
    }
    const id = v["id"]
    if (typeof id !== "number" || !Number.isInteger(id)) return
    const p = (yield* Ref.get(pending)).get(id)
    if (p === undefined) return
    yield* Ref.update(pending, (m) => new Map([...m].filter(([k]) => k !== id)))
    const error = v["error"]
    if (error !== undefined) {
      const message = isRecord(error) && typeof error["message"] === "string" ? error["message"] : "request failed"
      yield* Deferred.fail(p.done, new AppServerError({ method: p.method, reason: message }))
    } else yield* Deferred.succeed(p.done, v["result"] ?? null)
  })

  const proc = yield* startStdioRpc({
    makeCommand: (stdin) =>
      ChildProcess.make(options.program, args, {
        cwd: options.cwd,
        env: options.env ?? {},
        extendEnv: true,
        detached: false,
        killSignal: "SIGKILL",
        stdin,
        stdout: "pipe",
        stderr: options.stderr ?? "inherit",
      }),
    onSpawnError: (message) => new AppServerError({ method: "", reason: `failed to start ${options.program} app-server: ${message}` }),
    onLine,
    onStdoutEnd: ended,
    onExit: (s) => Ref.set(status, s),
    finalize: ({ endWrites, interruptReader }) => Effect.andThen(endWrites, interruptReader),
  })

  const request = (method: string, params: unknown) =>
    Effect.gen(function* () {
      const done = yield* Deferred.make<unknown, AppServerError>()
      const id = yield* Ref.getAndUpdate(proc.nextId, (n) => n + 1)
      if (yield* Ref.get(proc.gone)) return yield* new AppServerError({ method: "", reason: "codex app-server exited" })
      yield* Ref.update(pending, (m) => new Map([...m, [id, { method, done }]]))
      yield* proc.write({ id, method, params: params ?? null })
      return yield* Deferred.await(done)
    })

  const notify = (method: string, params?: unknown) => Effect.asVoid(proc.write(params === undefined ? { method } : { method, params }))

  return {
    request,
    notify,
    initialize: (version) =>
      Effect.gen(function* () {
        const r = yield* request("initialize", { clientInfo: { name: "huntaway", title: "Huntaway", version }, capabilities: { experimentalApi: true } })
        yield* notify("initialized")
        return r
      }),
    next: Queue.take(incoming).pipe(Effect.orElseSucceed(() => null)),
    respond: (id, result) => Effect.asVoid(proc.write({ id: id ?? null, result })),
    respondError: (id, message) => Effect.asVoid(proc.write({ id: id ?? null, error: { code: -32601, message } })),
    exitStatus: Ref.get(status),
    exited: proc.exited,
  }
})
