import { Deferred, Effect, Fiber, Option, Predicate, Queue, Ref, Schema, Stream } from "effect"
import type { Cause, Scope } from "effect"
import { ChildProcessSpawner } from "effect/process"
import type { ChildProcess } from "effect/process"
import { toJson } from "../platform/columns.ts"
import { field, strField } from "./codex/items.ts"

const encoder = new TextEncoder()

const decodeJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))
export const parseJson = (text: string): unknown => Option.getOrUndefined(decodeJson(text))
export const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)
export const expandHome = (path: string, home: string): string => (path === "~" ? home : path.startsWith("~/") ? `${home}${path.slice(1)}` : path)

export const exitReason = (handle: ChildProcessSpawner.ChildProcessHandle): Effect.Effect<string> =>
  handle.exitCode.pipe(
    Effect.map((code) => `exit status: ${Number(code)}`),
    Effect.catch((e) =>
      Effect.succeed(/signal: '([A-Z0-9]+)'/u.exec(e.message)?.[1] ?? null).pipe(Effect.map((s) => (s === null ? e.message : `signal: ${s}`))),
    ),
  )

export const startStdioRpc = <E>(options: {
  readonly makeCommand: (stdin: { readonly stream: Stream.Stream<Uint8Array>; readonly endOnDone: true }) => ChildProcess.Command
  readonly onSpawnError: (message: string) => E
  readonly onLine: (line: string) => Effect.Effect<void>
  readonly onStdoutEnd: Effect.Effect<void>
  readonly onExit?: (status: string) => Effect.Effect<void>
  readonly onStderrLine?: (line: string) => Effect.Effect<void>
  readonly finalize: (ctx: {
    readonly endWrites: Effect.Effect<void>
    readonly exited: Effect.Effect<string>
    readonly interruptReader: Effect.Effect<void>
  }) => Effect.Effect<void>
}): Effect.Effect<
  {
    readonly handle: ChildProcessSpawner.ChildProcessHandle
    readonly gone: Ref.Ref<boolean>
    readonly nextId: Ref.Ref<number>
    readonly write: (value: unknown) => Effect.Effect<boolean>
    readonly exited: Effect.Effect<string>
  },
  E,
  Scope.Scope | ChildProcessSpawner.ChildProcessSpawner
> =>
  Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const writes = yield* Queue.unbounded<Uint8Array, Cause.Done>()
    const nextId = yield* Ref.make(1)
    const gone = yield* Ref.make(false)
    const exit = yield* Deferred.make<string>()
    const handle = yield* spawner
      .spawn(options.makeCommand({ stream: Stream.fromQueue(writes), endOnDone: true }))
      .pipe(Effect.mapError((e) => options.onSpawnError(e.message)))
    const reader = yield* handle.stdout.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.runForEach(options.onLine),
      Effect.ignore,
      Effect.ensuring(Effect.andThen(Ref.set(gone, true), options.onStdoutEnd)),
      Effect.forkScoped,
    )
    if (options.onStderrLine !== undefined) {
      yield* handle.stderr.pipe(Stream.decodeText(), Stream.splitLines, Stream.runForEach(options.onStderrLine), Effect.ignore, Effect.forkScoped)
    }
    yield* exitReason(handle).pipe(
      Effect.flatMap((s) => Effect.andThen(options.onExit?.(s) ?? Effect.void, Deferred.succeed(exit, s))),
      Effect.forkScoped,
    )
    yield* Effect.addFinalizer(() =>
      options.finalize({
        endWrites: Effect.asVoid(Queue.end(writes)),
        exited: Deferred.await(exit),
        interruptReader: Fiber.interrupt(reader),
      }),
    )
    const write = (value: unknown) =>
      Effect.gen(function* () {
        if (yield* Ref.get(gone)) return false
        const text = yield* toJson(value)
        yield* Queue.offer(writes, encoder.encode(`${text}\n`))
        return true
      })
    return { handle, gone, nextId, write, exited: Deferred.await(exit) }
  })

export type AdapterInput =
  | { readonly type: "user"; readonly id: string; readonly text: string }
  | { readonly type: "interrupt" }
  | { readonly type: "response"; readonly id: unknown; readonly result?: unknown; readonly error?: unknown }

const userText = (content: unknown): string =>
  typeof content === "string"
    ? content
    : Array.isArray(content)
      ? content.flatMap((b: unknown) => (typeof strField(b, "text") === "string" ? [strField(b, "text") ?? ""] : [])).join("\n\n")
      : ""

export const inputOf = (line: string): AdapterInput | null => {
  const v = parseJson(line)
  if (!isRecord(v)) return null
  if (v["type"] === "user") return { type: "user", id: strField(v, "uuid") ?? "", text: userText(field(v["message"], "content")) }
  if (v["type"] === "control_request" && strField(v["request"], "subtype") === "interrupt") return { type: "interrupt" }
  if (v["type"] === "codex_response" && "id" in v) {
    return {
      type: "response",
      id: v["id"],
      ...(v["result"] === undefined ? {} : { result: v["result"] }),
      ...(v["error"] === undefined ? {} : { error: v["error"] }),
    }
  }
  return null
}

export const readAdapterInput = <E>(
  stdin: Stream.Stream<Uint8Array, unknown>,
  streaming: boolean,
  onMissingPrompt: () => E,
): Effect.Effect<{ readonly prompt: string; readonly inputs: Queue.Queue<AdapterInput | null, Cause.Done> }, E, Scope.Scope> =>
  Effect.gen(function* () {
    const inputs = yield* Queue.unbounded<AdapterInput | null, Cause.Done>()
    if (!streaming) {
      const prompt = yield* stdin.pipe(
        Stream.decodeText(),
        Stream.mkString,
        Effect.orElseSucceed(() => ""),
      )
      return { prompt, inputs }
    }
    yield* stdin.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.runForEach((line) => {
        const input = inputOf(line)
        return input === null ? Effect.void : Queue.offer(inputs, input)
      }),
      Effect.ignore,
      Effect.andThen(Queue.offer(inputs, null)),
      Effect.forkScoped,
    )
    const first = yield* Queue.take(inputs).pipe(Effect.orElseSucceed(() => null))
    if (first?.type !== "user") return yield* Effect.fail(onMissingPrompt())
    return { prompt: first.text, inputs }
  })

export const forwardUntilNull = <A, E>(
  next: Effect.Effect<A | null>,
  target: Queue.Queue<E, Cause.Done>,
  wrap: (v: A | null) => NoInfer<E>,
): Effect.Effect<void, never, Scope.Scope> =>
  Effect.asVoid(
    Effect.forkScoped(
      Effect.gen(function* () {
        while (true) {
          const v = yield* next
          yield* Queue.offer(target, wrap(v))
          if (v === null) return
        }
      }),
    ),
  )

export const replayUserMessage = (id: string, text: string) => ({ type: "user", isReplay: true, uuid: id, message: { role: "user", content: text } })
