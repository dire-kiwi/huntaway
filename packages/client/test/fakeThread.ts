import { type Cause, Effect, Predicate, Queue, Stream } from "effect"
import type { RpcClientError } from "effect/rpc"
import {
  applyEvent,
  type Item,
  initialState,
  itemPage,
  NotFound,
  type SavedEvent,
  type Snapshot,
  snapshotWindow,
  TaskId,
  type ThreadMessage,
} from "@huntaway/contracts"
import { droppedError, type FakeHost } from "./fakeHost.ts"
import { AT } from "./fixtures.ts"

type NewSaved = SavedEvent extends infer E ? (E extends unknown ? Omit<E, "seq" | "thread_id"> : never) : never

export interface FakeThread {
  readonly id: TaskId
  state: Snapshot
  readonly watches: Array<number | undefined>
  readonly pages: Array<number>
  emit(event: NewSaved): Effect.Effect<void>
  send(message: ThreadMessage): Effect.Effect<void>
  drop: Effect.Effect<void>
}

export const message = (id: string, text: string): Item => ({ id, type: "assistant_message", text })
const number = (u: unknown, key: string): number | undefined => (Predicate.hasProperty(u, key) && typeof u[key] === "number" ? u[key] : undefined)

export const fakeThread = (host: FakeHost, id: string, items: ReadonlyArray<Item> = []): FakeThread => {
  const task = TaskId.make(id)
  const log: Array<SavedEvent> = []
  let open: Queue.Queue<ThreadMessage, RpcClientError.RpcClientError | Cause.Done> | undefined
  const fake: FakeThread = {
    id: task,
    state: { ...initialState({ id: task, harness: "claude", status: "idle", created_at: AT }), items },
    watches: [],
    pages: [],
    emit: (event) =>
      Effect.suspend(() => {
        const saved = { ...event, thread_id: task, seq: fake.state.seq + 1 }
        log.push(saved)
        fake.state = applyEvent(fake.state, saved)
        return open ? Effect.asVoid(Queue.offer(open, saved)) : Effect.void
      }),
    send: (m) =>
      Effect.suspend(() => {
        if (m.type !== "preview" && m.seq > fake.state.seq) fake.state = { ...fake.state, seq: m.seq }
        return open ? Effect.asVoid(Queue.offer(open, m)) : Effect.void
      }),
    drop: Effect.suspend(() => (open ? Effect.asVoid(Queue.fail(open, droppedError)) : Effect.void)),
  }
  host
    .on("threads.watch", (payload) => {
      if (!Predicate.hasProperty(payload, "task_id") || payload.task_id !== task) return Stream.fail(new NotFound({ what: "task", id: String(payload) }))
      const since = number(payload, "since")
      const limit = number(payload, "limit")
      return Stream.unwrap(
        Effect.gen(function* () {
          fake.watches.push(since)
          const queue = yield* Queue.unbounded<ThreadMessage, RpcClientError.RpcClientError | Cause.Done>()
          open = queue
          if (since !== undefined && since <= fake.state.seq)
            yield* Queue.offerAll(
              queue,
              log.filter((e) => e.seq > since),
            )
          else yield* Queue.offer(queue, { type: "snapshot", ...snapshotWindow(fake.state, limit), preview: null })
          return Stream.fromQueue(queue)
        }),
      )
    })
    .on("threads.page", (payload) =>
      Effect.sync(() => {
        const before = number(payload, "before") ?? 0
        fake.pages.push(before)
        return itemPage(fake.state, before, number(payload, "limit") ?? 100)
      }),
    )
  return fake
}
