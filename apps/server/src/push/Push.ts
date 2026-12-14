import { Clock, Context, Effect, FiberMap, FiberSet, Layer, Ref, Schema, Stream, SubscriptionRef } from "effect"
import { SecureRandom } from "effect/crypto"
import { Invalid, PushSubscriptionId } from "@huntaway/contracts"
import type { BoardEvent, PushEventsPatch, PushKeys, RequestId, Status, Task, TaskId } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { PermissionRepo } from "../permissions/PermissionRepo.ts"
import type { PromptRow } from "../permissions/PermissionRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { PushRepo, shown } from "./PushRepo.ts"
import type { Subscription } from "./PushRepo.ts"
import {
  DEFAULT_EVENTS,
  endpointProblem,
  eventStatus,
  mergedEvents,
  notificationText,
  promptText,
  readyToCheck,
  reportText,
  seenOf,
  taskEvent,
  wants,
  wantsPrompt,
} from "./rules.ts"
import type { PushEvent, Seen } from "./rules.ts"
import { WebPush } from "./WebPush.ts"
import type { Message, Undelivered } from "./WebPush.ts"

export class SubscriptionNotFound extends Schema.TaggedError<SubscriptionNotFound, { readonly brand: unique symbol }>()("SubscriptionNotFound", {
  id: Schema.String,
}) {}
export class PushFailed extends Schema.TaggedError<PushFailed, { readonly brand: unique symbol }>()("PushFailed", { reason: Schema.String }) {}

export const REVIEW_GRACE = "5 seconds"
export const MOVE_GRACE_MS = 15_000

const nameOf = (name: string | undefined) =>
  Array.from((name ?? "").trim())
    .slice(0, 100)
    .join("")
const dropKey = <K, V>(map: ReadonlyMap<K, V>, key: K): ReadonlyMap<K, V> => (map.has(key) ? new Map([...map].filter(([k]) => k !== key)) : map)

export class Push extends Context.Service<Push>()("huntaway-server/push/Push", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* PushRepo
    const webPush = yield* WebPush
    const events = yield* Events
    const host = (yield* Identity).hostId
    const taskRepo = yield* TaskRepo
    const prompts = yield* PermissionRepo
    const random = yield* SecureRandom.SecureRandom

    const known = new Map<TaskId, Seen>()
    const reviewing = new Map<TaskId, Task>()
    const seen = new Map<TaskId, ReadonlySet<RequestId>>()
    const whole = (id: TaskId) => {
      const t = reviewing.get(id)
      return t !== undefined ? Effect.succeed(t) : taskRepo.get(id)
    }
    const prompted = yield* Ref.make<ReadonlyMap<TaskId, ReadonlySet<RequestId>>>(new Map())
    const moves = yield* Ref.make<ReadonlyMap<TaskId, { readonly status: Status; readonly at: number }>>(new Map())
    const handled = yield* SubscriptionRef.make(0)
    const graces = yield* FiberMap.make<TaskId>()
    const sends = yield* FiberSet.make()

    const noted = (sub: Subscription, result: Undelivered | null) =>
      result === null
        ? Effect.flatMap(nowTimestamp, (at) => repo.sent(sub.id, sub.endpoint, at))
        : result.gone
          ? Effect.flatMap(repo.gone(sub.id, sub.endpoint), (deleted) =>
              deleted ? Effect.logInfo(`push subscription ${sub.id} (${sub.name}) is gone; deleted it`) : Effect.void,
            )
          : repo.failed(sub.id, sub.endpoint, result.error).pipe(Effect.andThen(Effect.logWarning(`push to ${sub.id} (${sub.name}) failed: ${result.error}`)))

    const send = Effect.fnUntraced(function* (sub: Subscription, message: Message, urgent: boolean) {
      const result = yield* webPush.deliver(sub, message, urgent)
      yield* noted(sub, result)
      return result
    })

    const sendAll = (subs: ReadonlyArray<Subscription>, message: Message, urgent: boolean) =>
      subs.length === 0
        ? Effect.void
        : FiberSet.run(
            sends,
            Effect.forEach(subs, (sub) => send(sub, message, urgent), { concurrency: 1, discard: true }),
          ).pipe(Effect.asVoid)

    const subscribers = (keep: (sub: Subscription) => boolean) => Effect.map(repo.list, (all) => all.filter((s) => s.kind === "web" && keep(s)))

    const moved = Effect.fnUntraced(function* (id: TaskId, e: PushEvent) {
      const m = (yield* Ref.get(moves)).get(id)
      return m !== undefined && m.status === eventStatus(e) && (yield* Clock.currentTimeMillis) - m.at < MOVE_GRACE_MS
    })

    const notify = Effect.fnUntraced(function* (t: Task, e: Exclude<PushEvent, "prompt" | "reply" | "report">) {
      const waiting = e === "attention" && ((yield* Ref.get(prompted)).get(t.id)?.size ?? 0) > 0
      const subs = yield* subscribers((s) => wants(s.events, e) && !(waiting && wantsPrompt(s.events, t)))
      yield* sendAll(subs, { ...notificationText(e, t), url: `/t/${t.id}`, tag: `${host}:${t.id}`, task_id: t.id, event: e }, e === "attention")
    })

    const notifyPrompt = Effect.fnUntraced(function* (t: Task, row: PromptRow) {
      const subs = yield* subscribers((s) => wantsPrompt(s.events, t))
      const input = yield* Schema.decodeEffect(Schema.fromJsonString(Schema.Unknown))(row.input).pipe(Effect.orElseSucceed(() => null))
      yield* sendAll(
        subs,
        {
          title: `${t.key} ${t.title}`,
          body: promptText({ kind: row.kind, tool_name: row.tool_name, input }),
          url: `/t/${t.id}`,
          tag: `${host}:${t.id}:${row.id}`,
          task_id: t.id,
          event: "prompt",
          request_id: row.id,
        },
        true,
      )
    })

    const promptsOf = Effect.fnUntraced(function* (t: Task) {
      const pending = yield* prompts.pending({ task: t.id })
      const before = seen.get(t.id) ?? new Set<RequestId>()
      const fresh = pending.filter((p) => !before.has(p.id))
      const ids = new Set(pending.map((p) => p.id))
      if (ids.size === 0) seen.delete(t.id)
      else seen.set(t.id, ids)
      yield* Ref.update(prompted, (all) => {
        const now = new Set([...[...(all.get(t.id) ?? [])].filter((id) => ids.has(id)), ...fresh.map((p) => p.id)])
        return now.size === 0 ? dropKey(all, t.id) : new Map(all).set(t.id, now)
      })
      yield* Effect.forEach(fresh, (row) => notifyPrompt(t, row), { concurrency: 1, discard: true })
    })

    const observe = Effect.fnUntraced(function* (t: Task) {
      if (!t.running) yield* Ref.update(prompted, (all) => dropKey(all, t.id))
      if (t.kind === "task" && t.status === "needs_attention") yield* promptsOf(t)
      const prev = known.get(t.id)
      known.set(t.id, seenOf(t))
      if (reviewing.has(t.id)) reviewing.set(t.id, t)
      if (prev === undefined) return
      const e = taskEvent(prev, t)
      if (e === null || (yield* moved(t.id, e))) return
      if (e !== "review") {
        yield* notify(t, e)
        return
      }
      if (!reviewing.has(t.id)) reviewing.set(t.id, t)
      yield* FiberMap.run(
        graces,
        t.id,
        Effect.gen(function* () {
          yield* Effect.sleep(REVIEW_GRACE)
          const now = known.get(t.id)
          if (now === undefined || !readyToCheck(now)) return
          const task = yield* whole(t.id)
          if (task !== null) yield* notify(task, "review")
        }).pipe(Effect.ensuring(Effect.sync(() => reviewing.delete(t.id)))),
        { onlyIfMissing: true },
      )
    })

    const handle = (ev: BoardEvent): Effect.Effect<void> =>
      Effect.gen(function* () {
        if (ev.type === "task") yield* observe(ev.task)
        else if (ev.type === "task_deleted") {
          known.delete(ev.id)
          seen.delete(ev.id)
          reviewing.delete(ev.id)
          yield* Ref.update(prompted, (all) => dropKey(all, ev.id))
        } else if (ev.type === "assistant_reply") {
          const subs = yield* subscribers((s) => wants(s.events, "reply"))
          const t = subs.length === 0 ? null : yield* whole(ev.task_id)
          if (t !== null && t.task_type === "assistant")
            yield* sendAll(
              subs,
              { ...notificationText("reply", t), url: `/t/${ev.task_id}`, tag: `${host}:${ev.task_id}:reply`, task_id: ev.task_id, event: "reply" },
              false,
            )
        } else if (ev.type === "routine_report") {
          const text = reportText(ev)
          if (text !== null)
            yield* sendAll(
              yield* subscribers((s) => wants(s.events, "report")),
              { ...text, url: `/t/${ev.task_id}`, tag: `${host}:${ev.task_id}:report:${ev.id}`, task_id: ev.task_id, event: "report" },
              false,
            )
        }
      }).pipe(
        Effect.catchCause((cause) => Effect.logWarning("push: handling an event failed", cause)),
        Effect.andThen(SubscriptionRef.set(handled, ev.seq)),
      )

    const watch = Effect.scoped(
      Effect.gen(function* () {
        const w = yield* events.watch(undefined)
        known.clear()
        for (const t of yield* taskRepo.states) known.set(t.id, seenOf(t))
        for (const p of yield* prompts.pending({})) seen.set(p.task_id, new Set([...(seen.get(p.task_id) ?? []), p.id]))
        yield* Ref.set(prompted, new Map())
        yield* SubscriptionRef.set(handled, w.seq)
        yield* Stream.runForEach(w.live, handle)
      }),
    ).pipe(Effect.forever, Effect.annotateLogs({ module: "push" }))

    const found = Effect.fnUntraced(function* (id: string) {
      const sub = yield* repo.get(id)
      if (sub === null) return yield* new SubscriptionNotFound({ id })
      return sub
    })

    return {
      info: Effect.gen(function* () {
        return { public_key: yield* webPush.publicKey, subscriptions: (yield* repo.list).map(shown) }
      }),
      subscribe: Effect.fn("Push.subscribe")(function* (input: {
        readonly endpoint: string
        readonly keys: PushKeys
        readonly name?: string | undefined
        readonly events?: PushEventsPatch | undefined
      }) {
        const problem = endpointProblem(input.endpoint)
        if (problem !== null) return yield* new Invalid({ field: "endpoint", reason: problem })
        const keys = yield* webPush.checkKeys(input.keys)
        if (keys === null) return yield* new Invalid({ field: "keys", reason: "keys must have the subscription's p256dh public key and 16-byte auth secret" })
        const name = nameOf(input.name)
        const newId = PushSubscriptionId.make(yield* random.uuidV4().pipe(Effect.orDie))
        const at = yield* nowTimestamp
        const id = yield* db.tx(
          Effect.gen(function* () {
            const old = yield* repo.byEndpoint(input.endpoint)
            if (old === null) {
              yield* repo.insert({
                id: newId,
                endpoint: input.endpoint,
                kind: "web",
                ...keys,
                name,
                device_id: null,
                events: mergedEvents(DEFAULT_EVENTS, input.events ?? {}),
                created_at: at,
              })
              return newId
            }
            if (old.kind !== "web") return yield* new Invalid({ field: "endpoint", reason: "that endpoint is subscribed as another kind" })
            yield* repo.resubscribe(old.id, keys, name, input.events === undefined ? null : mergedEvents(old.events, input.events))
            return old.id
          }),
        )
        return shown(yield* found(id).pipe(Effect.orDie))
      }),
      update: Effect.fn("Push.update")(function* (
        id: PushSubscriptionId,
        change: { readonly name?: string | undefined; readonly events?: PushEventsPatch | undefined },
      ) {
        yield* db.tx(
          Effect.gen(function* () {
            const sub = yield* found(id)
            if (change.name !== undefined) yield* repo.setName(id, nameOf(change.name))
            if (change.events !== undefined) yield* repo.setEvents(id, mergedEvents(sub.events, change.events))
          }),
        )
        return shown(yield* found(id))
      }),
      unsubscribe: Effect.fn("Push.unsubscribe")(function* (id: PushSubscriptionId) {
        if (!(yield* repo.delete(id))) return yield* new SubscriptionNotFound({ id })
        return yield* Effect.void
      }),
      test: Effect.fn("Push.test")(function* (id: PushSubscriptionId) {
        const sub = yield* found(id)
        if (sub.kind !== "web") return yield* new PushFailed({ reason: "pushing to the phone app isn't on this server yet" })
        const result = yield* send(
          sub,
          { title: "Huntaway", body: "Push notifications work on this device.", url: "/settings/notifications", tag: "test" },
          true,
        )
        if (result !== null) return yield* new PushFailed({ reason: result.error })
        return yield* Effect.void
      }),
      noteMove: (id: TaskId, status: Status) =>
        Effect.flatMap(Clock.currentTimeMillis, (now) =>
          Ref.update(moves, (all) => new Map([...all].filter(([, m]) => now - m.at < MOVE_GRACE_MS)).set(id, { status, at: now })),
        ),
      watch,
      idle: Effect.gen(function* () {
        const seq = yield* events.seq
        yield* SubscriptionRef.changes(handled).pipe(
          Stream.filter((n) => n >= seq),
          Stream.take(1),
          Stream.runDrain,
        )
        yield* FiberSet.awaitEmpty(sends)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly watcher = Layer.effectDiscard(Effect.flatMap(Push, (p) => Effect.forkScoped(p.watch)))
}
