import { Array as Arr, Context, Effect, Layer, Option, Predicate, PubSub, Ref, Schedule, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { holdsAnswerKey, keylessInput, keylessResult, toThreadPermissionMode } from "@huntaway/contracts"
import type {
  Agent,
  Item,
  NewEvent,
  Notice,
  Preview,
  RequestResolution,
  SavedEvent,
  Task,
  TaskId,
  Thread,
  ThreadMessage,
  ThreadPreview,
  ThreadRequest,
  ThreadSnapshot,
  Timestamp,
  Todo,
} from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { legacyId } from "./model.ts"
import type { AgentWrite, Entry, ItemMeta, ItemMetas, WriteNo } from "./model.ts"
import { keepFrom, ThreadStore } from "./ThreadStore.ts"

export class RequestNotOpen extends Schema.TaggedError<RequestNotOpen, { readonly brand: unique symbol }>()("RequestNotOpen", {
  task_id: Schema.String,
  request_id: Schema.String,
}) {}

export type UserMessageMeta = Pick<ItemMeta, "auto" | "from_agent" | "user_text" | "start" | "routine" | "review_round"> & { readonly steered?: boolean }
type Opening<T> = T extends unknown ? Omit<T, "id" | "resolution"> & { readonly id?: string } : never
export type NewRequest = Opening<ThreadRequest>
export interface StoredThread {
  readonly entries: ReadonlyArray<Entry>
  readonly requests: ReadonlyArray<ThreadRequest>
  readonly seq: number
}

type Live = SavedEvent | ThreadPreview
interface Hub {
  readonly pubsub: PubSub.PubSub<Live>
  readonly watchers: number
}
interface Previews {
  readonly started: number
  readonly byTask: ReadonlyMap<TaskId, Preview>
}

export const todosAfter = (items: ReadonlyArray<Item>): ReadonlyArray<Todo> | undefined => {
  let todos: ReadonlyArray<Todo> | undefined
  for (const item of items)
    if (item.type === "tool_call" && item.kind === "todo" && item.status === "completed" && item.parent_id === undefined) todos = item.todos ?? []
  if (todos === undefined) return undefined
  return todos.every((t) => t.status === "completed") ? [] : todos.map((t) => ({ text: t.text, status: t.status }))
}

const sameTodos = (a: ReadonlyArray<Todo>, b: ReadonlyArray<Todo>) =>
  a.length === b.length && a.every((t, i) => t.text === b[i]?.text && t.status === b[i]?.status)
const isPreviewMessage = (m: ThreadMessage): m is ThreadPreview => m.type === "preview" && "offset" in m

export const coalescePreviews = (messages: ReadonlyArray<ThreadMessage>): ReadonlyArray<ThreadMessage> => {
  if (messages.length <= 1) return messages
  const out: Array<ThreadMessage> = []
  for (const m of messages) {
    const prev = out.at(-1)
    if (prev !== undefined && isPreviewMessage(prev) && isPreviewMessage(m) && prev.item_id === m.item_id && m.offset === prev.offset + prev.text.length)
      out[out.length - 1] = { ...prev, seq: m.seq, text: prev.text + m.text }
    else out.push(m)
  }
  return out
}

const coalesceNonEmpty = (messages: Arr.NonEmptyReadonlyArray<ThreadMessage>): Arr.NonEmptyReadonlyArray<ThreadMessage> => {
  const merged = coalescePreviews(messages)
  return Arr.isReadonlyArrayNonEmpty(merged) ? merged : messages
}

export class Threads extends Context.Service<Threads>()("huntaway-server/threads/Threads", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const store = yield* ThreadStore
    const tasks = yield* TaskRepo
    const configs = yield* AgentConfigRepo
    const events = yield* Events
    const hubs = yield* Ref.make<ReadonlyMap<TaskId, Hub>>(new Map())
    const previews = yield* Ref.make<Previews>({ started: 0, byTask: new Map() })

    const load = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      if (task === null) return yield* new TaskNotFound({ id })
      return task
    })
    const check = (id: TaskId) => Effect.flatMap(tasks.exists(id), (found) => (found ? Effect.void : Effect.fail(new TaskNotFound({ id }))))

    const publish = (task: TaskId, messages: ReadonlyArray<Live>) =>
      Effect.flatMap(Ref.get(hubs), (all) => {
        const hub = all.get(task)
        return hub === undefined || messages.length === 0 ? Effect.void : Effect.asVoid(PubSub.publishAll(hub.pubsub, messages))
      })

    const subscribe = (task: TaskId): Effect.Effect<PubSub.Subscription<Live>, never, Scope.Scope> =>
      Effect.acquireRelease(
        Effect.flatMap(PubSub.unbounded<Live>(), (fresh) =>
          Ref.modify(hubs, (all) => {
            const hub = all.get(task) ?? { pubsub: fresh, watchers: 0 }
            const next = new Map(all)
            next.set(task, { pubsub: hub.pubsub, watchers: hub.watchers + 1 })
            return [hub.pubsub, next] as const
          }),
        ),
        () =>
          Effect.flatMap(
            Ref.modify(hubs, (all) => {
              const hub = all.get(task)
              if (hub === undefined) return [null, all] as const
              const next = new Map(all)
              if (hub.watchers <= 1) next.delete(task)
              else next.set(task, { pubsub: hub.pubsub, watchers: hub.watchers - 1 })
              return [hub.watchers <= 1 ? hub.pubsub : null, next] as const
            }),
            (gone) => (gone === null ? Effect.void : PubSub.shutdown(gone)),
          ),
      ).pipe(Effect.flatMap((pubsub) => PubSub.subscribe(pubsub)))

    const endPreview = (task: TaskId) =>
      Ref.update(previews, (state) => {
        if (!state.byTask.has(task)) return state
        const byTask = new Map(state.byTask)
        byTask.delete(task)
        return { started: state.started, byTask }
      })

    const afterAppend = Effect.fnUntraced(function* (task: TaskId, saved: ReadonlyArray<SavedEvent>, at: Timestamp) {
      if (saved.length === 0) return
      const touched: Array<Item> = []
      for (const e of saved) {
        if (e.type === "item.added") touched.push(e.item)
        else if (e.type === "item.updated" && ("todos" in e.patch || "status" in e.patch)) {
          const entry = yield* store.item(task, e.item_id)
          if (entry !== null) touched.push(entry.item)
        }
      }
      const todos = todosAfter(touched)
      if (todos !== undefined) {
        const before = yield* tasks.get(task)
        if (before !== null && !sameTodos(before.todos, todos)) {
          yield* tasks.write(task, { todos }, at)
          const after = yield* tasks.get(task)
          if (after !== null) yield* events.emit({ type: "task", task: after })
        }
      }
      const ends = saved.some((e) => e.type === "item.added" && e.item.parent_id === undefined)
      yield* db.sql.afterCommit(Effect.andThen(ends ? endPreview(task) : Effect.void, publish(task, saved)))
    })

    const keyless = Effect.fnUntraced(function* (task: TaskId, written: ReadonlyArray<NewEvent>) {
      const calls = new Map<string, { readonly name: string; readonly server?: string | undefined }>()
      const out: Array<NewEvent> = []
      for (const e of written) {
        if (e.type === "item.added" && e.item.type === "tool_call") {
          const item = e.item
          calls.set(item.id, item)
          if (!holdsAnswerKey(item)) out.push(e)
          else {
            const result = item.result === undefined ? {} : { result: { ...item.result, content: keylessResult(item, item.result.content) } }
            out.push({ ...e, item: { ...item, input: keylessInput(item, item.input), ...result } })
          }
          continue
        }
        if (e.type === "item.updated" && ("input" in e.patch || "result" in e.patch)) {
          let call = calls.get(e.item_id)
          if (call === undefined) {
            const stored = yield* store.item(task, e.item_id)
            if (stored?.item.type === "tool_call") call = stored.item
          }
          if (call !== undefined && holdsAnswerKey(call)) {
            const patch: Record<string, unknown> = { ...e.patch }
            if ("input" in patch) patch["input"] = keylessInput(call, patch["input"])
            const result = patch["result"]
            if (Predicate.isObject(result) && typeof result["content"] === "string")
              patch["result"] = { ...result, content: keylessResult(call, result["content"]) }
            out.push({ ...e, patch })
            continue
          }
        }
        out.push(e)
      }
      return out
    })

    const commit = Effect.fnUntraced(function* (task: TaskId, made: AgentWrite, at: Timestamp, writeNo: WriteNo | undefined) {
      const saved = yield* store.append(task, yield* keyless(task, made.events), { at, writeNo, metas: made.metas })
      yield* afterAppend(task, saved, at)
      return saved
    })

    const numbered = Effect.fnUntraced(function* (task: TaskId, make: (writeNo: WriteNo, at: Timestamp) => AgentWrite) {
      const writeNo = yield* store.nextWriteNo
      const at = yield* nowTimestamp
      return { writeNo, saved: yield* commit(task, make(writeNo, at), at, writeNo) }
    })

    const numberedWrite = (task: TaskId, make: (writeNo: WriteNo, at: Timestamp) => AgentWrite) => db.tx(Effect.andThen(check(task), numbered(task, make)))
    const boardWrite = (task: TaskId, make: (writeNo: WriteNo, at: Timestamp) => AgentWrite) => Effect.map(numberedWrite(task, make), (d) => d.writeNo)

    const userMessage = Effect.fn("Threads.userMessage")(function* (task: TaskId, text: string, meta: UserMessageMeta) {
      return yield* boardWrite(task, (n, at) => {
        const id = legacyId(n)
        const item: Item = {
          id,
          type: "user_message",
          text,
          created_at: at,
          ...(meta.steered === true ? { steered: true } : {}),
          ...(meta.auto === true ? { metadata: { auto: true } } : {}),
        }
        const kept: ItemMeta = {
          ...(meta.auto === true ? { auto: true } : {}),
          ...(meta.from_agent === true ? { from_agent: true } : {}),
          ...(meta.user_text === undefined ? {} : { user_text: meta.user_text }),
          ...(meta.start === true ? { start: true } : {}),
          ...(meta.routine === true ? { routine: true } : {}),
          ...(meta.review_round === undefined ? {} : { review_round: meta.review_round }),
        }
        return { events: [{ type: "item.added", item }], metas: Object.keys(kept).length === 0 ? undefined : new Map([[id, kept]]) }
      })
    })

    const notice = Effect.fn("Threads.notice")(function* (task: TaskId, level: Notice["level"], text: string, detail?: string) {
      return yield* boardWrite(task, (n, at) => ({
        events: [{ type: "item.added", item: { id: legacyId(n), type: "notice", level, text, created_at: at, ...(detail === undefined ? {} : { detail }) } }],
      }))
    })

    const report = Effect.fn("Threads.report")(function* (task: TaskId, level: Notice["level"], text: string, metadata: Readonly<Record<string, unknown>>) {
      return yield* boardWrite(task, (n, at) => ({
        events: [
          { type: "item.added", item: { id: legacyId(n), type: "notice", level, text, code: "routine_report", created_at: at, metadata: { ...metadata } } },
        ],
      }))
    })

    const card = Effect.fn("Threads.card")(function* (task: TaskId, code: string, text: string, metadata: Readonly<Record<string, unknown>>) {
      return legacyId(
        yield* boardWrite(task, (n, at) => ({
          events: [{ type: "item.added", item: { id: legacyId(n), type: "notice", level: "info", text, code, created_at: at, metadata: { ...metadata } } }],
        })),
      )
    })

    const updateItem = Effect.fn("Threads.updateItem")(function* (task: TaskId, id: string, patch: Readonly<Record<string, unknown>>) {
      yield* db.tx(
        Effect.gen(function* () {
          yield* check(task)
          if ((yield* store.item(task, id)) === null) return
          yield* commit(task, { events: [{ type: "item.updated", item_id: id, patch: { ...patch } }] }, yield* nowTimestamp, undefined)
        }),
      )
    })

    const openRequest = Effect.fn("Threads.openRequest")(function* (task: TaskId, request: NewRequest) {
      return yield* boardWrite(task, (n, at) => ({
        events: [{ type: "request.opened", request: { ...request, id: request.id ?? legacyId(n), created_at: request.created_at ?? at } }],
      }))
    })

    const resolveRequest = Effect.fn("Threads.resolveRequest")(function* (task: TaskId, id: string, resolution: RequestResolution) {
      yield* db.tx(
        Effect.gen(function* () {
          yield* check(task)
          const found = yield* store.request(task, id)
          if (found === null || found.request.resolution !== undefined) return yield* new RequestNotOpen({ task_id: task, request_id: id })
          return yield* commit(task, { events: [{ type: "request.resolved", request_id: id, resolution }] }, yield* nowTimestamp, undefined)
        }),
      )
    })

    const appendFromAgent = Effect.fnUntraced(function* (task: TaskId, added: ReadonlyArray<NewEvent>, metas?: ItemMetas) {
      return yield* db.tx(
        Effect.gen(function* () {
          yield* check(task)
          return yield* commit(task, { events: added, metas }, yield* nowTimestamp, undefined)
        }),
      )
    })

    const preview = Effect.fnUntraced(function* (task: TaskId, text: string) {
      if (text === "") return
      const { id, offset } = yield* Ref.modify(previews, (state) => {
        const current = state.byTask.get(task)
        const started = current === undefined ? state.started + 1 : state.started
        const item_id = current?.item_id ?? `stream:${events.boot}:${started}`
        const had = current?.text ?? ""
        const byTask = new Map(state.byTask)
        byTask.set(task, { item_id, text: had + text })
        return [
          { id: item_id, offset: had.length },
          { started, byTask },
        ] as const
      })
      const hub = (yield* Ref.get(hubs)).get(task)
      if (hub === undefined) return
      const seq = yield* store.seq(task)
      yield* Effect.asVoid(PubSub.publish(hub.pubsub, { type: "preview", thread_id: task, seq, item_id: id, offset, text }))
    })

    const agent = (id: Task["claude_config_id"]) =>
      id === null
        ? Effect.succeed(Option.none<Agent>())
        : Effect.map(
            configs.get(id),
            Option.map((c) => c.agent),
          )

    const agentOf = Effect.fnUntraced(function* (task: Task) {
      if (task.claude_config_id !== null) {
        const own = yield* agent(task.claude_config_id)
        if (Option.isSome(own)) return own.value
      } else if (task.session_id !== null) return "claude" as const
      const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
      const [first] = yield* tasks.configs(task.profile_id, project)
      return Option.getOrElse(yield* agent(first ?? null), (): Agent => "claude")
    })

    const threadOf = Effect.fnUntraced(function* (task: Task, openRequests: number): Effect.fn.Return<Thread> {
      return {
        id: task.id,
        harness: yield* agentOf(task),
        status: !task.running ? "idle" : openRequests > 0 ? "waiting" : "running",
        title: task.title,
        created_at: task.created_at,
        updated_at: task.updated_at,
        ...(task.model === null ? {} : { model: task.model }),
        ...(task.effort === null ? {} : { effort: task.effort }),
        ...(task.permission_mode === null ? {} : { permission_mode: toThreadPermissionMode(task.permission_mode) }),
        ...(task.worktree_path === null ? {} : { cwd: task.worktree_path }),
        ...(task.session_id === null ? {} : { session_id: task.session_id }),
      }
    })

    const head = Effect.fnUntraced(function* (id: TaskId, limit: number, since: number | undefined) {
      return yield* db.tx(
        Effect.gen(function* () {
          const task = yield* load(id)
          const streamed = (yield* Ref.get(previews)).byTask.get(id) ?? null
          if (since !== undefined) {
            const seq = yield* store.seq(id)
            const replay = since <= seq ? yield* store.eventsAfter(id, since) : null
            if (replay !== null) {
              const first: ReadonlyArray<ThreadMessage> =
                streamed === null ? replay : [...replay, { type: "preview", thread_id: id, seq, item_id: streamed.item_id, offset: 0, text: streamed.text }]
              return { first, seq }
            }
          }
          const state = yield* store.window(id, limit)
          const thread = yield* threadOf(task, state.requests.filter((r) => r.resolution === undefined).length)
          const snapshot: ThreadSnapshot = { type: "snapshot", thread, ...state, preview: streamed }
          return { first: [snapshot] as ReadonlyArray<ThreadMessage>, seq: state.seq }
        }),
      )
    })

    const watch = (task: TaskId, options: { readonly limit: number; readonly since?: number | undefined }): Stream.Stream<ThreadMessage, TaskNotFound> =>
      Stream.unwrap(
        Effect.gen(function* () {
          const subscription = yield* subscribe(task)
          const start = yield* head(task, options.limit, options.since)
          const live = Stream.fromSubscription(subscription).pipe(
            Stream.mapAccum(
              () => start.seq,
              (seq, message): readonly [number, ReadonlyArray<ThreadMessage>] =>
                message.type === "preview" ? [seq, [message]] : message.seq <= seq ? [seq, []] : [message.seq, [message]],
            ),
            Stream.mapArray(coalesceNonEmpty),
          )
          return Stream.concat(Stream.fromIterable(start.first), live)
        }),
      )

    return {
      userMessage,
      notice,
      report,
      card,
      updateItem,
      openRequest,
      resolveRequest,
      appendFromAgent,
      writeFromAgent: Effect.fnUntraced(function* (task: TaskId, make: (writeNo: WriteNo) => AgentWrite) {
        return yield* numberedWrite(task, (writeNo) => make(writeNo))
      }),
      writeFromRun: (task: TaskId, make: (writeNo: WriteNo) => AgentWrite) => numbered(task, (writeNo) => make(writeNo)),
      preview,
      endPreview,
      watch,
      page: Effect.fn("Threads.page")(function* (task: TaskId, before: number, limit: number) {
        return yield* db.tx(Effect.andThen(check(task), store.page(task, before, limit)))
      }),
      stored: Effect.fn("Threads.stored")(function* (task: TaskId): Effect.fn.Return<StoredThread, TaskNotFound> {
        return yield* db.tx(
          Effect.gen(function* () {
            yield* check(task)
            return { entries: yield* store.entries(task), requests: yield* store.requests(task), seq: yield* store.seq(task) }
          }),
        )
      }),
      prune: Effect.flatMap(nowTimestamp, (now) => store.prune(keepFrom(now))).pipe(Effect.withSpan("Threads.prune")),
      watchers: (task: TaskId) => Effect.map(Ref.get(hubs), (all) => all.get(task)?.watchers ?? 0),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly pruner = Layer.effectDiscard(
    Effect.flatMap(Threads, (threads) => threads.prune.pipe(Effect.repeat(Schedule.spaced("1 hour")), Effect.forkScoped)),
  )
}

export type ThreadsShape = (typeof Threads)["Service"]
