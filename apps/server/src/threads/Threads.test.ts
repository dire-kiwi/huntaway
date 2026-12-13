import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber, Result, Schema, Stream } from "effect"
import type { Layer, Scope } from "effect"
import { TestClock } from "effect/testing"
import { SqlClient } from "effect/sql"
import { ItemAdded, ProfileId, TaskId, ThreadPreview, ThreadSnapshot, Timestamp } from "@huntaway/contracts"
import type { BoardEvent, NewEvent, ThreadMessage, ToolCall } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { WriteNo } from "./model.ts"
import { ThreadStore } from "./ThreadStore.ts"
import { coalescePreviews, Threads } from "./Threads.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)
const tag = <A, E extends { readonly _tag: string }, R>(fx: Effect.Effect<A, E, R>) => die(Effect.map(Effect.flip(fx), (e) => e._tag))
const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const EPOCH = Timestamp.make("1970-01-01T00:00:00.000Z")
const isSnapshot = Schema.is(ThreadSnapshot)
const isAdded = Schema.is(ItemAdded)
const isPreview = Schema.is(ThreadPreview)

const newTask = die(
  Effect.gen(function* () {
    yield* (yield* SqlClient.SqlClient)`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    return (yield* (yield* Tasks).create({ profile_id: ProfileId.make("p"), title: "t" }, Actor.user)).id
  }),
)

type WatchOpts = { readonly limit?: number; readonly since?: number }
const subscribed = (task: TaskId, n: number, o: WatchOpts = {}) =>
  Effect.flatMap(Threads, (t) =>
    t.watch(task, { limit: o.limit ?? 50, since: o.since }).pipe(Stream.take(n), Stream.runCollect, Effect.forkChild({ startImmediately: true })),
  )
const watching = (task: TaskId, n: number, o: WatchOpts = {}) =>
  Effect.gen(function* () {
    const first = yield* Deferred.make<void>()
    const fiber = yield* (yield* Threads).watch(task, { limit: o.limit ?? 50, since: o.since }).pipe(
      Stream.tap(() => Deferred.succeed(first, undefined)),
      Stream.take(n),
      Stream.runCollect,
      Effect.forkChild({ startImmediately: true }),
    )
    yield* Deferred.await(first)
    return fiber
  })

const brief = (m: ThreadMessage): string =>
  isSnapshot(m)
    ? `snapshot ${m.seq} [${m.items.map((i) => i.id).join(" ")}]${m.preview === null ? "" : ` preview ${m.preview.text}`}`
    : isAdded(m)
      ? `${m.seq} added ${m.item.id}`
      : isPreview(m)
        ? `preview ${m.offset} ${m.text}`
        : `${m.seq} ${m.type}`
const joined = <E>(fiber: Fiber.Fiber<ReadonlyArray<ThreadMessage>, E>) => Effect.map(Fiber.join(fiber), (ms) => ms.map(brief))
const perm = (id: string, input: Record<string, unknown> = {}) => ({ id, type: "permission" as const, name: "Bash", kind: "shell" as const, input })
const todo = (id: string, todos: ToolCall["todos"], parent_id?: string): ToolCall => ({
  id,
  type: "tool_call",
  name: "TodoWrite",
  kind: "todo",
  input: {},
  status: "running",
  todos: todos ?? [],
  ...(parent_id === undefined ? {} : { parent_id }),
})

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const makeCtx = Effect.gen(function* () {
  const threads = yield* Threads
  const store = yield* ThreadStore
  const task = yield* newTask
  return { threads, store, task, note: (t: string) => threads.notice(task, "info", t) }
})
const test = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () => Effect.flatMap(makeCtx, (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.scoped, Effect.provide(TestBoard())))

describe("Threads' board writes", () => {
  test("take the next write number, and make items and requests named by it", function* ({ threads, store, task }) {
    const other = yield* newTask
    const nums = [
      yield* threads.userMessage(task, "Fix it", { auto: true, start: true }),
      yield* threads.notice(other, "warning", "Worktree ready", "on branch x"),
      yield* threads.userMessage(task, "And this", { from_agent: true, user_text: "this", steered: true }),
      yield* threads.openRequest(task, { type: "question", questions: [{ id: "q", question: "Which?" }] }),
      yield* threads.openRequest(task, perm("perm-1", { command: "ls" })),
    ]
    eq(nums, [1, 2, 3, 4, 5])
    const e0 = { id: "legacy:1", type: "user_message", text: "Fix it", created_at: EPOCH, metadata: { auto: true } }
    const e1 = { id: "legacy:3", type: "user_message", text: "And this", created_at: EPOCH, steered: true }
    const entries = (yield* store.entries(task)).map((e) => ({ item: e.item, meta: e.meta, write_no: e.write_no }))
    eq(entries, [
      { item: e0, meta: { auto: true, start: true }, write_no: WriteNo.make(1) },
      { item: e1, meta: { from_agent: true, user_text: "this" }, write_no: WriteNo.make(3) },
    ])
    const n2 = { id: "legacy:2", type: "notice", level: "warning", text: "Worktree ready", created_at: EPOCH, detail: "on branch x" }
    eq((yield* store.item(other, "legacy:2"))?.item, n2)
    eq([(yield* store.requests(task)).map((r) => r.id), (yield* store.request(task, "perm-1"))?.write_no], [["legacy:4", "perm-1"], 5])
  })
  test("fail with TaskNotFound for a task that isn't there, and write nothing", function* ({ threads, store }) {
    const gone = TaskId.make("gone")
    const got = [
      yield* tag(threads.userMessage(gone, "hi", {})),
      yield* tag(threads.notice(gone, "info", "x")),
      yield* tag(threads.appendFromAgent(gone, [])),
      yield* tag(threads.page(gone, 0, 10)),
      yield* tag(Stream.runCollect(threads.watch(gone, { limit: 10 }))),
    ]
    eq([got, yield* store.seq(gone)], [["TaskNotFound", "TaskNotFound", "TaskNotFound", "TaskNotFound", "TaskNotFound"], 0])
  })
  test("rolled back with the caller's transaction, publish nothing and leave no gap", function* ({ task, note }) {
    const watcher = yield* watching(task, 2)
    yield* (yield* Db).tx(Effect.andThen(note("lost"), Effect.fail("the rest failed"))).pipe(Effect.ignore)
    yield* note("kept")
    eq(yield* joined(watcher), ["snapshot 0 []", "1 added legacy:1"])
  })
})

describe("Threads' agent writes", () => {
  const call: ToolCall = { id: "toolu_1", type: "tool_call", name: "Bash", kind: "shell", input: { command: "ls" }, status: "running" }
  test("save the agent's events as given, with their metas", function* ({ threads, store, task }) {
    const saved = yield* threads.appendFromAgent(task, [{ type: "item.added", item: call }], new Map([["toolu_1", { session: "S" }]]))
    const entry = yield* store.item(task, "toolu_1")
    eq([saved.map((e) => `${e.seq}:${e.type}`), entry?.meta, entry?.write_no], [["1:item.added"], { session: "S" }, null])
  })
  test("that need a write number take one in the same transaction", function* ({ threads, store, task, note }) {
    yield* note("first")
    const { writeNo, saved } = yield* threads.writeFromAgent(task, (n) => ({
      events: [0, 1].map((block): NewEvent => ({ type: "item.added", item: { id: `legacy:${n}:${block}`, type: "assistant_message", text: `${block}` } })),
    }))
    is(writeNo, 2)
    eq(
      saved.map((e) => (e.type === "item.added" ? e.item.id : "")),
      ["legacy:2:0", "legacy:2:1"],
    )
    eq(
      (yield* threads.stored(task)).entries.map((e) => `${e.item.id} ${e.write_no}`),
      ["legacy:1 1", "legacy:2:0 2", "legacy:2:1 2"],
    )
    is((yield* store.item(task, "legacy:2:1"))?.pos, 2)
  })
  test("keep the agent's todo list on its task once its call is done, and not a subagent's", function* ({ threads, task }) {
    const todos = Effect.map((yield* TaskRepo).get(task), (t) => t?.todos)
    const write = (id: string, list: ToolCall["todos"], parent_id?: string) =>
      threads.appendFromAgent(task, [{ type: "item.added", item: todo(id, list, parent_id) }])
    const done = (id: string) => threads.appendFromAgent(task, [{ type: "item.updated", item_id: id, patch: { status: "completed" } }])
    const list: ToolCall["todos"] = [
      { text: "Read it", status: "completed" },
      { text: "Fix it", status: "in_progress" },
      { text: "Test it", status: "pending" },
    ]
    const watch = yield* (yield* Events).watch(undefined)
    const sent = yield* watch.live.pipe(
      Stream.filter((e: BoardEvent) => e.type === "task" && e.task.id === task),
      Stream.take(3),
      Stream.runCollect,
      Effect.forkScoped,
    )
    yield* write("todo1", list)
    eq(yield* todos, [])
    yield* done("todo1")
    eq(yield* todos, list)
    yield* write("todo2", [{ text: "Theirs", status: "pending" }], "agent1")
    yield* done("todo2")
    eq(yield* todos, list)
    yield* write("todo3", [{ text: "Fix it", status: "in_progress" }])
    yield* done("todo3")
    eq(yield* todos, [{ text: "Fix it", status: "in_progress" }])
    yield* write("todo4", [{ text: "Fix it", status: "in_progress" }])
    yield* done("todo4")
    yield* threads.appendFromAgent(task, [{ type: "item.added", item: { ...todo("todo5", [{ text: "Fix it", status: "completed" }]), status: "completed" } }])
    eq([yield* todos, (yield* Fiber.join(sent)).map((e) => (e.type === "task" ? e.task.todos.length : -1))], [[], [3, 1, 0]])
  })
})

describe("Threads.watch", () => {
  test("a task with no thread yet is an empty snapshot; then its events as they commit", function* ({ threads, task, note }) {
    const watcher = yield* watching(task, 3)
    yield* note("one")
    yield* threads.userMessage(task, "two", {})
    const got = yield* Fiber.join(watcher)
    eq(got.map(brief), ["snapshot 0 []", "1 added legacy:1", "2 added legacy:2"])
    const [s] = got
    const fields = isSnapshot(s) ? [s.thread.id, s.thread.harness, s.thread.status, s.thread.title, s.preview] : []
    eq(fields, [task, "claude", "idle", "t", null])
  })
  test("a write between subscribing and reading the window is neither lost nor doubled", function* ({ threads, task, note }) {
    const [inside, commit] = [yield* Deferred.make<void>(), yield* Deferred.make<void>()]
    const writer = yield* (yield* Db)
      .tx(
        Effect.gen(function* () {
          yield* note("between")
          yield* Deferred.succeed(inside, undefined)
          yield* Deferred.await(commit)
        }),
      )
      .pipe(Effect.forkChild)
    yield* Deferred.await(inside)
    const watcher = yield* subscribed(task, 2)
    is(yield* threads.watchers(task), 1)
    yield* Deferred.succeed(commit, undefined)
    yield* Fiber.join(writer)
    yield* note("after")
    eq(yield* joined(watcher), ["snapshot 1 [legacy:1]", "2 added legacy:2"])
  })
  test("with a since the log reaches, the events after it; otherwise a snapshot", function* ({ task, note }) {
    for (const text of ["a", "b", "c"]) yield* note(text)
    const replay = yield* watching(task, 3, { since: 1 })
    yield* note("d")
    eq(yield* joined(replay), ["2 added legacy:2", "3 added legacy:3", "4 added legacy:4"])
    const current = yield* subscribed(task, 1, { since: 4 })
    yield* note("e")
    eq(yield* joined(current), ["5 added legacy:5"])
    eq(yield* joined(yield* watching(task, 1, { since: 99, limit: 2 })), ["snapshot 5 [legacy:4 legacy:5]"])
  })
  test("past the day the log keeps, a snapshot (pruned on the test clock)", function* ({ store, task, note }) {
    yield* note("old")
    yield* TestClock.adjust("25 hours")
    yield* note("new")
    eq([yield* store.eventsAfter(task, 0), (yield* store.eventsAfter(task, 1))?.length], [null, 1])
    eq(yield* joined(yield* watching(task, 1, { since: 0 })), ["snapshot 2 [legacy:1 legacy:2]"])
    eq(yield* joined(yield* watching(task, 1, { since: 1 })), ["2 added legacy:2"])
    yield* TestClock.adjust("25 hours")
    eq([yield* store.eventsAfter(task, 1), yield* store.seq(task)], [null, 2])
  })
  test("the thread's own state is its task's", function* ({ threads, task }) {
    const tasks = yield* TaskRepo
    const state = Effect.map(Stream.runCollect(Stream.take(threads.watch(task, { limit: 10 }), 1)), ([first]) => (isSnapshot(first) ? first.thread : null))
    yield* tasks.write(task, { model: "sonnet", permission_mode: "acceptEdits", session_id: "sess_9", worktree_path: "/w" }, AT)
    const idle = yield* state
    eq([idle?.status, idle?.model, idle?.permission_mode, idle?.session_id, idle?.cwd, idle?.title], ["idle", "sonnet", "accept_edits", "sess_9", "/w", "t"])
    yield* tasks.write(task, { running: true }, AT)
    is((yield* state)?.status, "running")
    yield* threads.openRequest(task, perm("p9"))
    is((yield* state)?.status, "waiting")
    yield* threads.resolveRequest(task, "p9", { outcome: "allow" })
    is((yield* state)?.status, "running")
  })
  test("the snapshot carries the reply being written, and a saved reply ends it", function* ({ threads, task }) {
    yield* threads.userMessage(task, "go", {})
    const live = yield* watching(task, 3)
    yield* threads.preview(task, "Hel")
    const late = yield* watching(task, 2)
    yield* threads.preview(task, "lo")
    const first = yield* Fiber.join(live)
    eq(
      [first.map(brief), yield* joined(late)],
      [
        ["snapshot 1 [legacy:1]", "preview 0 Hel", "preview 3 lo"],
        ["snapshot 1 [legacy:1] preview Hel", "preview 3 lo"],
      ],
    )
    const ids = first.flatMap((m) => (isPreview(m) ? [m.item_id] : []))
    assert.match(ids[0] ?? "", /^stream:/)
    is(ids[0], ids[1])
    yield* threads.appendFromAgent(task, [{ type: "item.added", item: { id: "a1", type: "assistant_message", text: "Hello" } }])
    const after = yield* watching(task, 2)
    yield* threads.preview(task, "Next")
    const next = yield* Fiber.join(after)
    eq(next.map(brief), ["snapshot 2 [legacy:1 a1]", "preview 0 Next"])
    assert.notStrictEqual(isPreview(next[1]) ? next[1].item_id : null, ids[0])
    yield* threads.endPreview(task)
    eq(yield* joined(yield* watching(task, 1)), ["snapshot 2 [legacy:1 a1]"])
  })
  test("a since resume while a reply is mid-stream sends the preview text so far at offset 0 before later chunks (HE-159)", function* ({
    threads,
    task,
    note,
  }) {
    yield* note("before")
    yield* threads.preview(task, "Hel")
    yield* threads.preview(task, "lo ")
    const resumed = yield* subscribed(task, 2, { since: 1 })
    yield* threads.preview(task, "world")
    const got = yield* Fiber.join(resumed)
    eq(got.map(brief), ["preview 0 Hello ", "preview 6 world"])
    is(isPreview(got[0]) ? got[0].item_id : null, isPreview(got[1]) ? got[1].item_id : undefined)
  })
  it("coalescePreviews merges contiguous previews of the same item and keeps separate items apart (HE-159)", () => {
    const t = TaskId.make("t-1")
    const p = (seq: number, item_id: string, offset: number, text: string) => ({ type: "preview" as const, thread_id: t, seq, item_id, offset, text })
    eq(coalescePreviews([p(1, "stream:1", 0, "Hel"), p(1, "stream:1", 3, "lo "), p(1, "stream:1", 6, "world"), p(2, "stream:2", 0, "Next")]), [
      p(1, "stream:1", 0, "Hello world"),
      p(2, "stream:2", 0, "Next"),
    ])
  })
  test("a thread's hub is made with its first watcher and goes with its last", function* ({ threads, task, note }) {
    const [one, two] = [yield* watching(task, 99), yield* watching(task, 99)]
    is(yield* threads.watchers(task), 2)
    yield* Fiber.interrupt(one)
    is(yield* threads.watchers(task), 1)
    yield* Fiber.interrupt(two)
    is(yield* threads.watchers(task), 0)
    yield* note("unwatched")
  })
  test("pages before a window's start", function* ({ threads, task, note }) {
    for (const text of ["a", "b", "c", "d", "e"]) yield* note(text)
    const [snapshot] = yield* Fiber.join(yield* watching(task, 1, { limit: 2 }))
    const page = yield* threads.page(task, 3, 2)
    eq([isSnapshot(snapshot) ? snapshot.start : null, page.start, page.items.map((i) => i.id), page.seq], [3, 1, ["legacy:2", "legacy:3"], 5])
  })
})

describe("Threads.resolveRequest", () => {
  test("is first-answer-wins: of two at once, one answers and the other finds it not open", function* ({ threads, store, task }) {
    yield* threads.openRequest(task, perm("p1"))
    const r1 = Effect.result(threads.resolveRequest(task, "p1", { outcome: "allow" }))
    const r2 = Effect.result(threads.resolveRequest(task, "p1", { outcome: "deny", message: "no" }))
    const [a, b] = yield* Effect.all([r1, r2], { concurrency: 2 })
    const loser = Result.isFailure(a) ? a : b
    const outcome = (yield* store.request(task, "p1"))?.request.resolution?.outcome
    eq(
      [[a, b].filter(Result.isSuccess).length, outcome, Result.isFailure(loser) ? loser.failure._tag : null],
      [1, Result.isSuccess(a) ? "allow" : "deny", "RequestNotOpen"],
    )
    eq(
      ((yield* store.eventsAfter(task, 0)) ?? []).map((e) => e.type),
      ["request.opened", "request.resolved"],
    )
    yield* threads.openRequest(task, perm("p1"))
    yield* threads.resolveRequest(task, "p1", { outcome: "cancel" })
    const missing = yield* die(Effect.flip(threads.resolveRequest(task, "nope", { outcome: "cancel" })))
    eq([missing._tag, missing._tag === "RequestNotOpen" ? missing.request_id : ""], ["RequestNotOpen", "nope"])
  })
})
