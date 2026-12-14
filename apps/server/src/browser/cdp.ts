import { Deferred, Duration, Effect, Option, Predicate, PubSub, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { toJson } from "../platform/columns.ts"

export class CdpError extends Schema.TaggedError<CdpError, { readonly brand: unique symbol }>()("CdpError", { reason: Schema.String }) {}
export type CdpResult = Readonly<Record<string, unknown>>
export type CdpEvent = { readonly method: string; readonly params: CdpResult; readonly sessionId: string | undefined }
export type Cdp = {
  readonly send: (method: string, params?: CdpResult, sessionId?: string, timeout?: Duration.Input) => Effect.Effect<CdpResult, CdpError>
  readonly subscribe: Effect.Effect<PubSub.Subscription<CdpEvent>, never, Scope.Scope>
  readonly closed: Effect.Effect<string>
  readonly status: Effect.Effect<string | null>
}
export type CdpPage = {
  readonly send: (method: string, params?: CdpResult, timeout?: Duration.Input) => Effect.Effect<CdpResult, CdpError>
  readonly subscribe: Effect.Effect<PubSub.Subscription<CdpEvent>, never, Scope.Scope>
  readonly sessionId: string | undefined
}

const Json = Schema.fromJsonString(Schema.Unknown)
const parse = Schema.decodeUnknownOption(Json)
const encodePretty = Schema.encodeOption(Schema.fromJsonString(Schema.Unknown, { space: 2 }))
const encodeCompact = Schema.encodeOption(Json)

export const jsonText = (v: unknown, pretty = false): string => Option.getOrElse((pretty ? encodePretty : encodeCompact)(v), () => String(v))
export const isRecord = (v: unknown): v is CdpResult => Predicate.isObject(v) && !Array.isArray(v)
export const str = (r: CdpResult | undefined, key: string): string => (typeof r?.[key] === "string" ? r[key] : "")
export const num = (r: CdpResult | undefined, key: string, fallback = 0): number =>
  typeof r?.[key] === "number" && Number.isFinite(r[key]) ? r[key] : fallback

export const makeCdp = Effect.fnUntraced(function* <E>(
  write: (message: string) => Effect.Effect<void>,
  messages: Stream.Stream<string, E>,
  ended: Effect.Effect<string> = Effect.succeed("the browser closed"),
): Effect.fn.Return<Cdp, never, Scope.Scope> {
  const pending = new Map<number, Deferred.Deferred<CdpResult, CdpError>>()
  let nextId = 1
  let whyClosed: string | null = null
  const gone = yield* Deferred.make<string>()
  const events = yield* PubSub.unbounded<CdpEvent>()

  const close = (why: string) =>
    Effect.gen(function* () {
      if (whyClosed !== null) return
      whyClosed = why
      const all = [...pending.values()]
      pending.clear()
      for (const p of all) yield* Deferred.fail(p, new CdpError({ reason: why }))
      yield* Deferred.succeed(gone, why)
    })

  const onMessage = Effect.fnUntraced(function* (text: string) {
    const v = Option.getOrUndefined(parse(text))
    if (!isRecord(v)) return
    const sessionId = typeof v["sessionId"] === "string" ? v["sessionId"] : undefined
    const id = v["id"]
    if (typeof id !== "number") {
      if (typeof v["method"] === "string") yield* PubSub.publish(events, { method: v["method"], params: isRecord(v["params"]) ? v["params"] : {}, sessionId })
      return
    }
    const p = pending.get(id)
    if (p === undefined) return
    pending.delete(id)
    if (isRecord(v["error"])) yield* Deferred.fail(p, new CdpError({ reason: str(v["error"], "message") || "the browser refused the command" }))
    else yield* Deferred.succeed(p, isRecord(v["result"]) ? v["result"] : {})
  })

  yield* messages.pipe(Stream.runForEach(onMessage), Effect.ignore, Effect.andThen(Effect.flatMap(ended, close)), Effect.forkScoped)
  yield* Effect.addFinalizer(() => close("the browser was closed"))

  const send: Cdp["send"] = (method, params = {}, sessionId, timeout = "30 seconds") =>
    Effect.gen(function* () {
      if (whyClosed !== null) return yield* new CdpError({ reason: whyClosed })
      const done = yield* Deferred.make<CdpResult, CdpError>()
      const id = nextId++
      pending.set(id, done)
      yield* write(yield* toJson(sessionId === undefined ? { id, method, params } : { id, method, params, sessionId }))
      return yield* Deferred.await(done).pipe(
        Effect.timeoutOrElse({
          duration: timeout,
          orElse: () => {
            pending.delete(id)
            return Effect.fail(new CdpError({ reason: `the browser didn't answer ${method} within ${Math.round(Duration.toSeconds(timeout))}s` }))
          },
        }),
      )
    })

  return { send, subscribe: PubSub.subscribe(events), closed: Deferred.await(gone), status: Effect.sync(() => whyClosed) }
})

export const pageOf = (cdp: Cdp, sessionId: string | undefined): CdpPage => ({
  send: (method, params, timeout) => cdp.send(method, params, sessionId, timeout),
  subscribe: cdp.subscribe,
  sessionId,
})

export const nextEvent = (page: CdpPage, sub: PubSub.Subscription<CdpEvent>, match: (e: CdpEvent) => boolean, timeout: Duration.Input) =>
  PubSub.take(sub).pipe(Effect.repeat({ until: (e) => e.sessionId === page.sessionId && match(e) }), Effect.timeoutOption(timeout))
