import { Context, Effect, Layer, Queue, Ref, Semaphore, Stream } from "effect"
import type { Cause, Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import type { BoardEvent, BoardEventInput } from "@huntaway/contracts"

export const TAIL = 5000
export const BACKLOG = 10_000

export interface Since {
  readonly boot: string
  readonly seq: number
}
export interface Watch {
  readonly seq: number
  readonly replay: ReadonlyArray<BoardEvent> | null
  readonly live: Stream.Stream<BoardEvent>
}

export const replacedBy = (event: BoardEvent): string | null =>
  event.type === "task"
    ? `task ${event.task.id}`
    : event.type === "task_deleted"
      ? `task ${event.id}`
      : event.type === "usage"
        ? `usage ${event.usage.config_id}`
        : null

export interface Tail {
  readonly events: Map<number, BoardEvent>
  readonly latest: Map<string, number>
  floor: number
}

export const keep = (tail: Tail, event: BoardEvent) => {
  const key = replacedBy(event)
  if (key !== null) {
    const before = tail.latest.get(key)
    if (before !== undefined) tail.events.delete(before)
    tail.latest.set(key, event.seq)
  }
  tail.events.set(event.seq, event)
  while (tail.events.size > TAIL) {
    const first = tail.events.entries().next()
    if (first.done === true) break
    const [seq, oldest] = first.value
    tail.events.delete(seq)
    tail.floor = seq
    const oldestKey = replacedBy(oldest)
    if (oldestKey !== null && tail.latest.get(oldestKey) === seq) tail.latest.delete(oldestKey)
  }
}

type Subscriber = Queue.Queue<BoardEvent, Cause.Done>

export class Events extends Context.Service<Events>()("huntaway-server/platform/Events", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const boot = yield* (yield* SecureRandom.SecureRandom).uuidV4()
    const lock = yield* Semaphore.make(1)
    const state = yield* Ref.make<{ readonly seq: number; readonly subscribers: ReadonlySet<Subscriber> }>({ seq: 0, subscribers: new Set() })
    const tail: Tail = { events: new Map(), latest: new Map(), floor: 0 }

    const publish = (input: BoardEventInput) =>
      Semaphore.withPermits(
        lock,
        1,
      )(
        Effect.gen(function* () {
          const before = yield* Ref.get(state)
          const event: BoardEvent = { ...input, seq: before.seq + 1 }
          const dropped: Array<Subscriber> = []
          for (const q of before.subscribers) if (!Queue.offerUnsafe(q, event)) dropped.push(q)
          for (const q of dropped) Queue.endUnsafe(q)
          keep(tail, event)
          const subscribers = dropped.length === 0 ? before.subscribers : new Set([...before.subscribers].filter((s) => !dropped.includes(s)))
          yield* Ref.set(state, { seq: event.seq, subscribers })
        }),
      )

    const watch = Effect.fnUntraced(function* (since: Since | undefined): Effect.fn.Return<Watch, never, Scope.Scope> {
      const queue = yield* Queue.bounded<BoardEvent, Cause.Done>(BACKLOG)
      const taken = yield* Semaphore.withPermits(
        lock,
        1,
      )(
        Ref.modify(state, (s) => {
          const covered = since !== undefined && since.boot === boot && since.seq <= s.seq && since.seq >= tail.floor
          const replay = covered ? [...tail.events.values()].filter((e) => e.seq > since.seq) : null
          return [
            { seq: s.seq, replay },
            { ...s, subscribers: new Set([...s.subscribers, queue]) },
          ] as const
        }),
      )
      yield* Effect.addFinalizer(() =>
        Ref.update(state, (s) => ({ ...s, subscribers: new Set([...s.subscribers].filter((x) => x !== queue)) })).pipe(Effect.andThen(Queue.shutdown(queue))),
      )
      const live = Stream.fromQueue(queue).pipe(
        Stream.concat(Stream.fromEffect(Effect.map(Ref.get(state), (s): BoardEvent => ({ type: "resync", seq: s.seq })))),
      )
      return { seq: taken.seq, replay: taken.replay, live }
    })

    return { boot, emit: (event: BoardEventInput) => sql.afterCommit(publish(event)), seq: Effect.map(Ref.get(state), (s) => s.seq), watch }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type EventsShape = (typeof Events)["Service"]
