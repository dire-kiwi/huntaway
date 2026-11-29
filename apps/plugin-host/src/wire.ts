import { Cause, Context, Deferred, Effect, Exit, FiberSet, Layer, Option, Queue, Ref, Schema, Stream } from "effect"
import type { Sink } from "effect"
import { PluginError, PluginErrorReason } from "@huntaway/plugin"

// HE-141, R7.13: the plugin host's line to the Rust server that started it (docs/plan/rust/01-crates.md, Plugins). One
// JSON message a line, both ways: the server's on stdin, ours on stdout (the log goes to stderr). Either side asks
// with `{ id, method, params }` and is answered `{ id, ok }` or `{ id, err: { reason, message, defect? } }` (`defect`:
// it died, not a `PluginError`), under its own
// numbering: a message with a `method` is a question, one without the answer to one of the reader's own.
//
// The server asks for the plugins' parts (`start`, `page`, `call`, `tool`, `instructions`, `offer`, `route`:
// Plugins.ts); the plugins ask the server for the board's services (`PluginHost`: `boardUrl`, `profiles`, `task`,
// `sendToTask`, `emit`, `importRows`…: start.ts), which `Board.ask` sends.

const Failure = Schema.Struct({ reason: PluginErrorReason, message: Schema.String })

const Message = Schema.Struct({
  id: Schema.Int,
  method: Schema.optionalKey(Schema.String),
  params: Schema.optionalKey(Schema.Unknown),
  ok: Schema.optionalKey(Schema.Unknown),
  err: Schema.optionalKey(Failure),
})

const decodeMessage = Schema.decodeUnknownEffect(Schema.fromJsonString(Message))
const encodeJson = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))

/** What the server asks of us: a method's answer as JSON, or why it failed. */
export type Handle = (method: string, params: unknown) => Effect.Effect<unknown, PluginError>

/** A failure that isn't a plugin's own, in a line: a defect's first line, as the TS server lists a plugin's. */
export const firstLine = (cause: Cause.Cause<unknown>): string => Cause.pretty(cause).split("\n")[0] ?? "it failed"

export class Board extends Context.Service<
  Board,
  {
    /** Asks the server for one of the board's services, decoding its answer with `schema`; its refusals as `PluginError`s. */
    readonly ask: <S extends Schema.Top & { readonly DecodingServices: never }>(
      method: string,
      params: unknown,
      schema: S,
    ) => Effect.Effect<S["Type"], PluginError>
    /** Starts answering the server's questions with `handle`, then reads stdin until it ends. */
    readonly serve: (handle: Handle) => Effect.Effect<void>
  }
>()("huntaway-plugin-host/wire/Board") {
  /** Over `input` (the server's messages: our stdin) and `output` (ours: our stdout). */
  static readonly layer = (input: Stream.Stream<Uint8Array, Error>, output: Sink.Sink<void, string, never, Error>) =>
    Layer.effect(
      Board,
      Effect.gen(function* () {
        const out = yield* Queue.unbounded<string>()
        yield* Stream.fromQueue(out).pipe(
          Stream.map((line) => `${line}\n`),
          Stream.run(output),
          Effect.catch((e) => Effect.logError(`the plugin host can't write to the server: ${e.message}`)),
          Effect.forkScoped,
        )
        const pending = yield* Ref.make<ReadonlyMap<number, Deferred.Deferred<unknown, PluginError>>>(new Map())
        const next = yield* Ref.make(0)
        const fibers = yield* FiberSet.make()

        const send = (message: unknown) => Effect.flatMap(Effect.orDie(encodeJson(message)), (line) => Queue.offer(out, line))

        const answer = (id: number, handle: Handle, method: string, params: unknown) =>
          Effect.gen(function* () {
            const exit = yield* Effect.exit(handle(method, params))
            if (Exit.isSuccess(exit)) return yield* send({ id, ok: exit.value === undefined ? null : exit.value })
            const failure = Cause.findErrorOption(exit.cause)
            if (Option.isSome(failure)) return yield* send({ id, err: { reason: failure.value.reason, message: failure.value.message } })
            yield* Effect.logError(`${method} failed`, exit.cause)
            return yield* send({ id, err: { reason: "failed", message: firstLine(exit.cause), defect: true } })
          })

        const settle = (id: number, ok: unknown, err: typeof Failure.Type | undefined) =>
          Effect.gen(function* () {
            const waiting = (yield* Ref.get(pending)).get(id)
            if (waiting === undefined) return
            yield* Ref.update(pending, (all) => new Map([...all].filter(([k]) => k !== id)))
            yield* err === undefined ? Deferred.succeed(waiting, ok) : Deferred.fail(waiting, new PluginError(err))
          })

        const read = (handle: Handle) => (line: string) =>
          line.trim() === ""
            ? Effect.void
            : decodeMessage(line).pipe(
                Effect.flatMap((m) =>
                  m.method === undefined ? settle(m.id, m.ok ?? null, m.err) : FiberSet.run(fibers, answer(m.id, handle, m.method, m.params ?? null)),
                ),
                Effect.catch((e) => Effect.logError(`the plugin host can't read the server's message: ${e.message}`)),
                Effect.asVoid,
              )

        return Board.of({
          ask: (method, params, schema) =>
            Effect.gen(function* () {
              const id = yield* Ref.getAndUpdate(next, (n) => n + 1)
              const waiting = yield* Deferred.make<unknown, PluginError>()
              yield* Ref.update(pending, (all) => new Map(all).set(id, waiting))
              yield* send({ id, method, params })
              const value = yield* Deferred.await(waiting)
              return yield* Schema.decodeUnknownEffect(schema)(value).pipe(
                Effect.mapError((e) => PluginError.failed(`the board's answer to ${method} doesn't decode: ${e.message}`)),
              )
            }),
          serve: (handle) =>
            input.pipe(
              Stream.decodeText,
              Stream.splitLines,
              Stream.runForEach(read(handle)),
              Effect.catch((e) => Effect.logError(`the plugin host can't read stdin: ${e.message}`)),
            ),
        })
      }),
    )
}
