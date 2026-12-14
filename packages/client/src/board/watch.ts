import { Cause, Duration, Effect, Exit, Option, Predicate, Queue, Schema, Stream, SubscriptionRef } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { type HostId, PROTOCOL, type Unavailable } from "@huntaway/contracts"
import { HostClient } from "../session/HostClient.ts"
import { HostSession, setOffline, setState } from "../session/HostSession.ts"
import { hostRuntime } from "../session/sessions.ts"
import { applyBoardEvent, emptyHostBoard, type HostBoard, type HostTask } from "./hostBoard.ts"

export type LiveTaskChange = (prev: HostTask | undefined, next: HostTask) => void
const listeners = new Set<LiveTaskChange>()

export function onLiveTaskChange(f: LiveTaskChange): () => void {
  listeners.add(f)
  return () => {
    listeners.delete(f)
  }
}

class NeedsUpdate extends Schema.TaggedError<NeedsUpdate, { readonly brand: unique symbol }>()("NeedsUpdate", { protocol: Schema.Int }) {}

const FIRST_BACKOFF = Duration.seconds(1)
const MOST_BACKOFF = Duration.seconds(30)

const ending = (cause: Cause.Cause<unknown>): "interrupted" | "unauthorized" | { readonly protocol: number } | { readonly error: string } => {
  if (Cause.hasInterruptsOnly(cause)) return "interrupted"
  const error = Option.getOrUndefined(Cause.findErrorOption(cause))
  if (Predicate.isTagged(error, "NeedsUpdate") && Predicate.hasProperty(error, "protocol") && typeof error.protocol === "number")
    return { protocol: error.protocol }
  if (Predicate.isTagged(error, "Unauthorized")) return "unauthorized"
  return { error: error instanceof Error ? error.message : Cause.pretty(cause) }
}

export const watchBoard = (host: HostId, initial: HostBoard | undefined): Stream.Stream<HostBoard, never, HostClient | HostSession> =>
  Stream.callback<HostBoard, never, HostClient | HostSession>(
    (queue) =>
      Effect.gen(function* () {
        const client = yield* HostClient
        const session = yield* HostSession
        let board = initial ?? emptyHostBoard(host)
        let loaded = initial !== undefined
        let fresh = false
        let liveFrom = Number.POSITIVE_INFINITY
        const greet = Effect.fn("watchBoard.greet")(function* () {
          const info = yield* client("host.info", undefined)
          if (info.protocol !== PROTOCOL) return yield* new NeedsUpdate({ protocol: info.protocol })
          return yield* SubscriptionRef.set(session.view, { state: { _tag: "live" }, info })
        })
        const apply = Effect.fn("watchBoard.apply")(function* (message: Parameters<typeof applyBoardEvent>[1]) {
          if (message.type === "hello") {
            liveFrom = message.seq
            yield* greet()
          }
          if (message.type === "resync") fresh = true
          if (message.type === "snapshot") loaded = true
          const next = applyBoardEvent(board, message)
          if (next !== board || message.type === "snapshot") {
            const prev = board
            board = next
            if (loaded) yield* Queue.offer(queue, board)
            if ((message.type === "task" || message.type === "task_patch") && loaded && message.seq > liveFrom) {
              const id = message.type === "task" ? message.task.id : message.id
              const was = prev.tasks.get(id)
              const now = next.tasks.get(id)
              if (now !== undefined && now !== was) for (const f of listeners) f(was, now)
            }
          }
        })
        yield* Effect.yieldNow
        let backoff = FIRST_BACKOFF
        while (true) {
          let going = false
          const resume = loaded && !fresh ? { boot: board.boot, seq: board.seq } : undefined
          fresh = false
          const exit = yield* client("board.watch", { ...(resume === undefined ? {} : { since: resume }), compact: true, deltas: true }).pipe(
            Stream.runForEach((message) => {
              if (message.type !== "hello" || (resume !== undefined && message.boot === resume.boot && message.seq === resume.seq)) going = true
              return apply(message)
            }),
            Effect.exit,
          )
          if (Exit.isFailure(exit)) {
            const why = ending(exit.cause)
            if (why === "interrupted") return yield* Effect.interrupt
            if (why === "unauthorized") return yield* setState(session, { _tag: "unauthorized" })
            if ("protocol" in why) return yield* setState(session, { _tag: "needs_update", protocol: why.protocol })
            yield* setOffline(session, why.error)
          }
          yield* session.connected.await
          if (going) backoff = FIRST_BACKOFF
          else {
            yield* Effect.sleep(backoff)
            backoff = Duration.min(Duration.times(backoff, 2), MOST_BACKOFF)
          }
        }
      }),
    { bufferSize: 1, strategy: "sliding" },
  )

export const hostBoardAtom: (host: HostId) => Atom.Atom<AsyncResult.AsyncResult<HostBoard, Unavailable | Cause.NoSuchElementError>> = Atom.family(
  (host: HostId) =>
    hostRuntime(host)
      .atom((get) => watchBoard(host, Option.getOrUndefined(Option.flatMap(get.self<AsyncResult.AsyncResult<HostBoard, unknown>>(), AsyncResult.value))))
      .pipe(Atom.keepAlive),
)
