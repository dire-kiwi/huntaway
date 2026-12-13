import { assert, describe, it } from "@effect/vitest"
import { Effect, Option, Path, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { applyEvents, initialState, itemPage, ProfileId, SavedEvent, snapshotWindow, Timestamp } from "@huntaway/contracts"
import type { Item, NewEvent, Snapshot, TaskId, Thread, ThreadRequest, ToolCall } from "@huntaway/contracts"
import { readJsonLines, TestBoard, threadFixturesDir } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { WriteNo } from "./model.ts"
import { ThreadStore } from "./ThreadStore.ts"
import type { AppendOptions } from "./ThreadStore.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)
const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const thread = (id: TaskId): Thread => ({ id, harness: "claude", status: "idle", created_at: AT })

const newTask = die(
  Effect.gen(function* () {
    yield* (yield* SqlClient.SqlClient)`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`
    return (yield* (yield* Tasks).create({ profile_id: ProfileId.make("p") }, Actor.user)).id
  }),
)
const append = (task: TaskId, events: ReadonlyArray<NewEvent>, options: Partial<AppendOptions> = {}) =>
  Effect.gen(function* () {
    return yield* (yield* Db).tx((yield* ThreadStore).append(task, events, { at: AT, ...options }))
  })
const added = (item: Item): NewEvent => ({ type: "item.added", item })
const note = (id: string) => added({ id, type: "notice", level: "info", text: id })
const notices = (n: number, from = 0): ReadonlyArray<NewEvent> =>
  Array.from({ length: n }, (_, i) => added({ id: `n${from + i}`, type: "notice", level: "info", text: `${from + i}` }))
const ids = (list: ReadonlyArray<{ readonly id: string }>) => list.map((x) => x.id)
const rows = (table: string, task: TaskId) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) =>
    Effect.map(die(sql<{ n: number }>`SELECT COUNT(*) AS n FROM ${sql(table)} WHERE task_id = ${task}`), (r) => r[0]?.n ?? 0),
  )
const tableCounts = (t: TaskId) =>
  Effect.forEach(["threads", "thread_items", "thread_requests", "thread_events"], (table) => rows(table, t), { concurrency: 1 })
const whole = (task: TaskId): Effect.Effect<Snapshot, never, ThreadStore> =>
  Effect.flatMap(ThreadStore, (store) => Effect.map(store.window(task, undefined), (state) => ({ thread: thread(task), ...state })))

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
type Ctx = { readonly store: Effect.Success<typeof ThreadStore>; readonly task: TaskId }
const test = <A>(name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () =>
    Effect.gen(function* () {
      const ctx = { store: yield* ThreadStore, task: yield* newTask }
      return yield* Effect.gen(() => f(ctx))
    }).pipe(Effect.scoped, Effect.provide(TestBoard())),
  )
const opened = (request: ThreadRequest): NewEvent => ({ type: "request.opened", request })
const resolved = (request_id: string, resolution: NonNullable<ThreadRequest["resolution"]>): NewEvent => ({ type: "request.resolved", request_id, resolution })
const updated = (item_id: string, patch: Extract<NewEvent, { readonly type: "item.updated" }>["patch"]): NewEvent => ({ type: "item.updated", item_id, patch })

describe("ThreadStore.append", () => {
  test("adds items after the last, and updates them in place", function* ({ store, task }) {
    const call: ToolCall = { id: "tc1", type: "tool_call", name: "Bash", kind: "shell", input: { command: "ls" }, status: "pending" }
    const saved = yield* append(task, [added({ id: "u1", type: "user_message", text: "hi" }), added(call)], { writeNo: WriteNo.make(7) })
    eq(
      saved.map((e) => `${e.thread_id}:${e.seq}:${e.type}`),
      [`${task}:1:item.added`, `${task}:2:item.added`],
    )
    const pos = Effect.map(store.entries(task), (es) => es.map((e) => `${e.item.id}:${e.pos}:${e.write_no}`))
    eq(yield* pos, ["u1:0:7", "tc1:1:7"])
    yield* append(task, [updated("tc1", { status: "completed", result: { content: "a" } })], { writeNo: WriteNo.make(8) })
    eq((yield* store.item(task, "tc1"))?.item, { ...call, status: "completed", result: { content: "a" } })
    yield* append(task, [added({ ...call, status: "failed" }), added({ id: "a1", type: "assistant_message", text: "done" })], { writeNo: WriteNo.make(9) })
    const tc1 = (yield* store.item(task, "tc1"))?.item
    eq([yield* pos, tc1?.type === "tool_call" ? tc1.status : null], [["u1:0:7", "tc1:1:7", "a1:2:9"], "failed"])
    yield* append(task, [updated("nope", { text: "x" })])
    eq([yield* rows("thread_items", task), yield* store.seq(task), (yield* whole(task)).seq], [3, 6, 6])
  })
  test("opens and resolves requests in place", function* ({ store, task }) {
    const p: ThreadRequest = { id: "p1", type: "permission", name: "Bash", kind: "shell", input: {}, tool_call_id: "tc1" }
    const q: ThreadRequest = { id: "q1", type: "question", questions: [{ id: "a", question: "?" }] }
    yield* append(task, [opened(p), opened(q)])
    eq(ids(yield* store.openRequests(task)), ["p1", "q1"])
    yield* append(task, [resolved("p1", { outcome: "allow", always: true }), resolved("nope", { outcome: "cancel" })])
    eq([yield* store.requests(task), ids(yield* store.openRequests(task))], [[{ ...p, resolution: { outcome: "allow", always: true } }, q], ["q1"]])
    yield* append(task, [opened(p)])
    eq([yield* store.requests(task), yield* rows("thread_requests", task)], [[p, q], 2])
  })
  test("writes all of a write or none of it, with the caller's transaction", function* ({ store, task }) {
    yield* append(task, [added({ id: "a", type: "assistant_message", text: "a" })])
    const tx = Effect.andThen(
      store.append(task, [added({ id: "c", type: "assistant_message", text: "c" })], { at: AT }),
      Effect.fail("the rest of the write failed"),
    )
    const failed = yield* die(Effect.flip((yield* Db).tx(tx)))
    const got = [failed, yield* store.seq(task), (yield* store.entries(task)).map((e) => e.item.id), yield* rows("thread_events", task)]
    eq(got, ["the rest of the write failed", 1, ["a"], 1])
  })
  test("numbers each thread's events on its own, whatever it was given", function* ({ store, task }) {
    const other = yield* newTask
    yield* append(task, [note("a")])
    yield* append(other, [note("a"), note("b")])
    yield* append(task, [note("b")])
    eq([yield* store.seq(task), yield* store.seq(other)], [2, 2])
    const [e] = yield* append(task, [Object.assign(note("c"), { thread_id: "x", seq: 99 })])
    eq([e?.thread_id, e?.seq, yield* store.seq(yield* newTask)], [task, 3, 0])
  })
  test("items keep what the board knows about them", function* ({ store, task }) {
    yield* append(task, [added({ id: "u1", type: "user_message", text: "hi" })])
    eq((yield* store.item(task, "u1"))?.meta, {})
    yield* append(task, [], { metas: new Map([["u1", { from_agent: true }]]) })
    yield* append(task, [updated("u1", { steered: true }), added({ id: "u1", type: "user_message", text: "hi!" })])
    eq((yield* store.item(task, "u1"))?.meta, { from_agent: true })
    yield* append(task, [], { metas: new Map([["u1", {}]]) })
    eq((yield* store.item(task, "u1"))?.meta, {})
  })
  test("a task's thread goes with it", function* ({ store, task }) {
    const other = yield* newTask
    for (const t of [task, other])
      yield* append(t, [added({ id: "a", type: "assistant_message", text: "a" }), opened(perm("p"))], { metas: new Map([["a", { auto: true }]]) })
    eq(yield* tableCounts(task), [1, 1, 1, 2])
    yield* (yield* Tasks).delete(task, { deleteBranch: false }, Actor.user)
    eq([yield* tableCounts(task), yield* tableCounts(other), (yield* store.item(other, "a"))?.meta], [[0, 0, 0, 0], [1, 1, 1, 2], { auto: true }])
  })
  test("write numbers go up across the whole board, from 1", function* ({ store }) {
    const db = yield* Db
    eq(yield* Effect.forEach([1, 2, 3], () => db.tx(store.nextWriteNo), { concurrency: 1 }), [1, 2, 3])
    yield* db.tx(Effect.andThen(store.nextWriteNo, Effect.fail("no"))).pipe(Effect.ignore)
    is(yield* db.tx(store.nextWriteNo), 4)
  })
})

describe("ThreadStore's log", () => {
  const twoDaysAgo = Timestamp.make("2026-11-10T00:00:00.000Z")
  const halfADayAgo = Timestamp.make("2026-11-11T12:00:00.000Z")
  test("saves events numbered, and reads them back after a seq", function* ({ store, task }) {
    const saved = yield* append(task, notices(5))
    const got = [yield* store.eventsAfter(task, 0), yield* store.eventsAfter(task, 3), yield* store.eventsAfter(task, 5), yield* store.eventsAfter(task, 9)]
    eq(got, [saved, saved.slice(3), [], []])
  })
  test("keeps a thread's last day of events, and its seq when they've gone", function* ({ store, task }) {
    yield* append(task, notices(10), { at: twoDaysAgo })
    is(yield* rows("thread_events", task), 10)
    yield* append(task, notices(5, 10), { at: halfADayAgo })
    yield* append(task, notices(1, 15))
    eq([yield* store.seq(task), yield* rows("thread_events", task), (yield* whole(task)).items.length], [16, 6, 16])
    eq([yield* store.eventsAfter(task, 0), yield* store.eventsAfter(task, 9), (yield* store.eventsAfter(task, 10))?.length], [null, null, 6])
    is(yield* store.prune(Timestamp.make("2026-11-15T00:00:00.000Z")), 6)
    eq([yield* store.seq(task), yield* store.eventsAfter(task, 16), yield* store.eventsAfter(task, 15)], [16, [], null])
    const [next] = yield* append(task, notices(1, 16))
    eq([next?.seq, (yield* store.eventsAfter(task, 16))?.map((e) => e.seq)], [17, [17]])
  })
  test("prune sweeps every thread", function* ({ store, task }) {
    const sql = yield* SqlClient.SqlClient
    const other = yield* newTask
    yield* append(task, notices(10), { at: twoDaysAgo })
    yield* append(other, notices(3), { at: twoDaysAgo })
    yield* append(other, notices(2, 3))
    const seqs = (t: TaskId) =>
      Effect.map(die(sql<{ seq: number }>`SELECT seq FROM thread_events WHERE task_id = ${t} ORDER BY seq`), (r) => r.map((x) => x.seq))
    eq(yield* seqs(other), [4, 5])
    is(yield* store.prune(Timestamp.make("2026-11-11T00:00:00.000Z")), 10)
    eq([yield* seqs(task), yield* seqs(other), yield* store.seq(task), yield* store.seq(other)], [[], [4, 5], 10, 5])
  })
  test("an event of a type a newer build saved reads back as unknown", function* ({ store, task }) {
    const sql = yield* SqlClient.SqlClient
    yield* append(task, notices(1))
    const newer = yield* die(Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))({ type: "thread.renamed", thread_id: task, seq: 2, title: "x" }))
    yield* die(sql`INSERT INTO thread_events (task_id, seq, type, data, created_at) VALUES (${task}, 2, 'thread.renamed', ${newer}, ${AT})`)
    yield* die(sql`UPDATE threads SET seq = 2 WHERE task_id = ${task}`)
    const [, unknown] = (yield* store.eventsAfter(task, 0)) ?? []
    eq([unknown?.type, unknown?.seq, Schema.is(SavedEvent)(unknown)], ["thread.renamed", 2, false])
  })
})

const msg = (id: string, parent_id?: string): Item => ({ id, type: "assistant_message", text: id, ...(parent_id === undefined ? {} : { parent_id }) })
const baseCall = { type: "tool_call" as const, input: {} }
const agent = (id: string, status: ToolCall["status"], parent_id?: string): Item => ({
  id,
  ...baseCall,
  name: "Agent",
  kind: "subagent",
  status,
  ...(parent_id === undefined ? {} : { parent_id }),
})
const perm = (id: string, extra: Partial<Pick<ThreadRequest, "tool_call_id" | "parent_id">> = {}): ThreadRequest => ({
  id,
  type: "permission",
  name: "Bash",
  kind: "shell",
  input: {},
  ...extra,
})

const tcItem: Item = { id: "tc", ...baseCall, name: "Bash", kind: "shell", status: "pending", parent_id: "sa" }
const baseItems = [
  msg("m0"),
  agent("sa", "completed"),
  msg("m2"),
  agent("sb", "running", "sa"),
  msg("m4"),
  msg("b1", "sb"),
  msg("m6"),
  tcItem,
  msg("m8"),
  msg("m9"),
]
const basePerms = [
  perm("p-old", { tool_call_id: "m2" }),
  perm("p-sa", { tool_call_id: "tc", parent_id: "sa" }),
  perm("p-new", { tool_call_id: "m8" }),
  perm("p-none"),
  perm("p-gone", { tool_call_id: "x1" }),
]
const events: ReadonlyArray<NewEvent> = [
  ...baseItems.map(added),
  ...basePerms.map(opened),
  ...["p-old", "p-new", "p-none", "p-gone"].map((id) => resolved(id, { outcome: "cancel" })),
]

const sameAsContracts = (task: TaskId) =>
  Effect.gen(function* () {
    const store = yield* ThreadStore
    const all = yield* whole(task)
    for (let limit = 0; limit <= all.items.length + 1; limit++)
      eq({ thread: all.thread, ...(yield* store.window(task, limit)) }, snapshotWindow(all, limit), `limit ${limit}`)
    eq({ thread: all.thread, ...(yield* store.window(task, 2.5)) }, snapshotWindow(all, 2.5))
    for (let before = -1; before <= all.items.length + 1; before++)
      for (let limit = 0; limit <= all.items.length + 1; limit++)
        eq(yield* store.page(task, before, limit), itemPage(all, before, limit), `before ${before}, limit ${limit}`)
  })

describe("ThreadStore's windows and pages", () => {
  test("are the contracts' of the whole thread, for every limit and place", function* ({ store, task }) {
    yield* append(task, events)
    const all = yield* whole(task)
    eq(ids(all.items), ["m0", "sa", "m2", "sb", "m4", "b1", "m6", "tc", "m8", "m9"])
    eq(all, applyEvents(initialState(thread(task)), (yield* store.eventsAfter(task, 0)) ?? []))
    yield* sameAsContracts(task)
    eq((yield* store.window(task, 1)).context, [1, 3, 7])
    yield* append(task, [updated("sb", { status: "completed" }), resolved("p-sa", { outcome: "allow" })])
    yield* sameAsContracts(task)
    eq((yield* store.window(task, 1)).context, [1, 3])
  })
  test("go by index where positions have gaps (an imported thread)", function* ({ task }) {
    yield* append(task, events)
    yield* die((yield* SqlClient.SqlClient)`UPDATE thread_items SET pos = pos * 3 + 5 WHERE task_id = ${task}`)
    yield* sameAsContracts(task)
  })
  test("of a thread with no items are empty", function* ({ store, task }) {
    eq(yield* store.window(task, 5), { items: [], requests: [], seq: 0 })
    eq(yield* store.page(task, 5, 5), { thread_id: task, items: [], requests: [], start: 0, context: [], seq: 0 })
  })
  test("agent-threads' example thread, saved, folds to what the store reads", function* ({ store, task }) {
    const lines = yield* readJsonLines((yield* Path.Path).join(threadFixturesDir, "examples", "thread.events.jsonl"))
    const decode = Schema.decodeUnknownOption(SavedEvent)
    const given = lines.flatMap((line): ReadonlyArray<NewEvent> =>
      Option.match(decode(line), { onNone: () => [], onSome: ({ thread_id: _t, seq: _s, ...rest }) => [rest] }),
    )
    assert.isAbove(given.length, 20)
    const saved = yield* append(task, given)
    const all = yield* whole(task)
    eq(all, applyEvents(initialState(thread(task)), saved))
    eq({ thread: all.thread, ...(yield* store.window(task, 8)) }, snapshotWindow(all, 8))
    eq(yield* store.page(task, 5, 3), itemPage(all, 5, 3))
  })
})
