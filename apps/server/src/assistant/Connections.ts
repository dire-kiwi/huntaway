import { Context, Effect, Layer, Ref, Schedule } from "effect"
import type { ProfileId, RequestResolution, TaskId } from "@huntaway/contracts"
import { QuestionClosed, QuestionNotFound, Questions } from "../permissions/Questions.ts"
import { Runs } from "../runs/Runs.ts"
import type { StoredRequest } from "../threads/model.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import {
  connectedResolution,
  connectedText,
  connectionOf,
  connectionRequest,
  movedOnResolution,
  skippedResolution,
  skippedText,
  SWEEP_EVERY,
} from "./connectionText.ts"
import type { ConnectionKind, ConnectionState } from "./connectionText.ts"
import { Google } from "./Google.ts"

export class Connections extends Context.Service<Connections>()("huntaway-server/assistant/Connections", {
  make: Effect.gen(function* () {
    const google = yield* Google
    const questions = yield* Questions
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const store = yield* ThreadStore
    const tasks = yield* TaskRepo
    const runs = yield* Runs
    const maybeOpen = yield* Ref.make(true)

    const googleState = Effect.fnUntraced(function* (profile: ProfileId): Effect.fn.Return<ConnectionState> {
      const st = yield* google.status(profile, true).pipe(Effect.result)
      if (st._tag === "Failure")
        return { connected: false, account: null, problem: st.failure._tag === "Conflict" ? st.failure.detail : "this profile isn't on this host" }
      const s = st.success
      const connected = s.connected && s.verified !== false
      return { connected, account: connected ? s.account : null, problem: connected ? null : (s.problem ?? s.verify_error ?? null) }
    })

    const states: { readonly [K in ConnectionKind]: (profile: ProfileId) => Effect.Effect<ConnectionState> } = { google: googleState }
    const state = Effect.fn("Connections.state")(function* (kind: ConnectionKind, profile: ProfileId) {
      return yield* states[kind](profile)
    })

    const ask = Effect.fn("Connections.ask")(function* (task: TaskId, callId: string, kind: ConnectionKind, reason: string, problem: string | null) {
      if (yield* readers.asked(task, callId)) return
      yield* threads.openRequest(task, connectionRequest(kind, reason, problem, callId))
      yield* Ref.set(maybeOpen, true)
    })

    const stillOpen = Effect.fnUntraced(function* (task: TaskId, stored: StoredRequest) {
      if (stored.request.resolution !== undefined) return yield* new QuestionClosed({ reason: "answered", detail: "this card has been settled already" })
      if (stored.write_no !== null && (yield* readers.movedOn(task, stored.write_no)))
        return yield* new QuestionClosed({ reason: "moved_on", detail: "the conversation has moved on since this was asked" })
      return stored
    })

    const openCard = Effect.fnUntraced(function* (task: TaskId, requestId: string) {
      const t = yield* tasks.get(task)
      if (t === null) return yield* new TaskNotFound({ id: task })
      const stored = yield* store.request(task, requestId)
      const kind = stored === null ? null : connectionOf(stored.request)
      if (stored === null || kind === null || stored.request.type !== "question") return yield* new QuestionNotFound({ task_id: task, request_id: requestId })
      yield* stillOpen(task, stored)
      return { task: t, kind, stored }
    })

    const settle = Effect.fnUntraced(function* (task: TaskId, stored: StoredRequest, resolution: RequestResolution, text: string) {
      yield* threads
        .resolveRequest(task, stored.request.id, resolution)
        .pipe(Effect.catchTag("RequestNotOpen", () => Effect.fail(new QuestionClosed({ reason: "answered", detail: "this card has been settled already" }))))
      const sent = yield* runs.send(task, { text, source: "board" }).pipe(Effect.tapError(() => threads.openRequest(task, stored.request).pipe(Effect.ignore)))
      yield* questions.settle(task, "replied")
      return sent
    })

    const check = Effect.fn("Connections.check")(function* (task: TaskId, requestId: string) {
      const card = yield* openCard(task, requestId)
      const now = yield* state(card.kind, card.task.profile_id)
      if (now.connected) yield* settle(task, card.stored, connectedResolution(now.account), connectedText(card.kind, now.account))
      return now
    })

    const skip = Effect.fn("Connections.skip")(function* (task: TaskId, requestId: string) {
      const card = yield* openCard(task, requestId)
      return yield* settle(task, card.stored, skippedResolution, skippedText(card.kind))
    })

    const sweep = Effect.gen(function* () {
      if (!(yield* Ref.getAndSet(maybeOpen, false))) return 0
      const open = yield* store.openConnections
      if (open.length > 0) yield* Ref.set(maybeOpen, true)
      let settled = 0
      const seen = new Map<string, ConnectionState>()
      for (const { task_id, stored } of open) {
        const kind = connectionOf(stored.request)
        const t = yield* tasks.get(task_id)
        if (kind === null || t === null) continue
        if (stored.write_no !== null && (yield* readers.movedOn(task_id, stored.write_no))) {
          yield* threads.resolveRequest(task_id, stored.request.id, movedOnResolution).pipe(Effect.ignore)
          continue
        }
        const key = `${kind}\u0000${t.profile_id}`
        const now = seen.get(key) ?? (yield* state(kind, t.profile_id))
        seen.set(key, now)
        if (!now.connected) continue
        const done = yield* stillOpen(task_id, stored).pipe(
          Effect.andThen(settle(task_id, stored, connectedResolution(now.account), connectedText(kind, now.account))),
          Effect.as(true),
          Effect.orElseSucceed(() => false),
        )
        if (done) settled += 1
      }
      return settled
    }).pipe(Effect.withSpan("Connections.sweep"))

    return { state, ask, check, skip, sweep }
  }),
}) {
  static readonly layer = Layer.effect(Connections, Connections.make)

  static readonly watcher = Layer.effectDiscard(
    Effect.gen(function* () {
      const connections = yield* Connections
      yield* connections.sweep.pipe(
        Effect.catchCause((cause) => Effect.logWarning("checking connections failed", cause)),
        Effect.repeat(Schedule.spaced(SWEEP_EVERY)),
        Effect.annotateLogs({ module: "assistant" }),
        Effect.forkScoped,
      )
    }),
  )
}
