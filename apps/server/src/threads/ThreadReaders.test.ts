import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, Ref } from "effect"
import type { Layer, Scope } from "effect"
import { TestClock } from "effect/testing"
import { SqlClient, Statement } from "effect/sql"
import { ProfileId, Timestamp } from "@huntaway/contracts"
import type { Item, NewEvent, TaskId, ToolKind } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { WriteNo } from "./model.ts"
import type { ItemMeta } from "./model.ts"
import { ThreadReaders } from "./ThreadReaders.ts"
import { Threads } from "./Threads.ts"
import type { UserMessageMeta } from "./Threads.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const die = <A, E, R>(fx: Effect.Effect<A, E, R>) => fx.pipe(Effect.orDie)

type Block = { readonly text: string } | { readonly thinking: string } | { readonly call: string; readonly name: string; readonly input?: unknown }
type DoneOpts = { readonly subtype?: string; readonly isError?: boolean; readonly interrupted?: boolean; readonly compact?: boolean }
type Step =
  | { readonly _tag: "user"; readonly text: string; readonly meta: UserMessageMeta }
  | { readonly _tag: "assistant"; readonly blocks: ReadonlyArray<Block>; readonly parent?: string; readonly apiError?: string }
  | { readonly _tag: "results"; readonly results: ReadonlyArray<readonly [string, string, boolean]> }
  | ({ readonly _tag: "done"; readonly text?: string } & DoneOpts)
  | { readonly _tag: "started"; readonly call: string; readonly task: string }
  | { readonly _tag: "question"; readonly question: string; readonly metadata?: Record<string, unknown> }
  | { readonly _tag: "answer"; readonly question: string; readonly outcome: "answer" | "cancel" }
  | { readonly _tag: "nothing" }

const user = (text: string, meta: UserMessageMeta = {}): Step => ({ _tag: "user", text, meta })
const assistant = (blocks: ReadonlyArray<Block>, more: { readonly parent?: string; readonly apiError?: string } = {}): Step => ({
  _tag: "assistant",
  blocks,
  ...more,
})
const results = (...list: ReadonlyArray<readonly [string, string, boolean?]>): Step => ({
  _tag: "results",
  results: list.map(([id, c, e]) => [id, c, e === true] as const),
})
const done = (text?: string, more: DoneOpts = {}): Step => ({ _tag: "done", ...(text === undefined ? {} : { text }), ...more })
const text = (t: string): Block => ({ text: t })
const call = (id: string, name: string, input: unknown = {}): Block => ({ call: id, name, input })
const added = (item: Item): NewEvent => ({ type: "item.added", item })
const at = (i: number) => Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(i * 1000)))

const sub = (tool_use_id?: string, task_id?: string) => ({
  ...(tool_use_id === undefined ? {} : { tool_use_id }),
  ...(task_id === undefined ? {} : { task_id }),
})
const KINDS: Record<string, ToolKind> = { Bash: "shell", Read: "read", Edit: "edit", Write: "edit", Agent: "subagent", Task: "subagent" }
const toolFields = (name: string): { readonly name: string; readonly kind: ToolKind; readonly server?: string } => {
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name)
  return mcp?.[1] !== undefined && mcp[2] !== undefined
    ? mcp[1] === "app"
      ? { name: mcp[2], kind: "app" }
      : { name: mcp[2], kind: "mcp", server: mcp[1] }
    : { name, kind: KINDS[name] ?? "other" }
}

const writeStep = (task: TaskId, step: Step, said: Ref.Ref<string | null>, questions: Map<string, string>) =>
  die(
    Effect.gen(function* () {
      const threads = yield* Threads
      if (step._tag === "user") {
        yield* Ref.set(said, null)
        return yield* threads.userMessage(task, step.text, step.meta)
      }
      if (step._tag === "assistant") {
        const parent = step.parent === undefined ? {} : { parent_id: step.parent }
        const { writeNo } = yield* threads.writeFromAgent(task, (n) => {
          if (step.apiError !== undefined) {
            const txt = step.blocks.flatMap((b) => ("text" in b ? [b.text] : [])).join("\n")
            return { events: [added({ id: `legacy:${n}`, type: "notice", level: "error", text: txt, code: step.apiError, ...parent })] }
          }
          const events: Array<NewEvent> = []
          const metas = new Map<string, ItemMeta>()
          for (const [i, b] of step.blocks.entries()) {
            if ("text" in b && b.text.trim() !== "") events.push(added({ id: `legacy:${n}:${i}`, type: "assistant_message", text: b.text, ...parent }))
            else if ("thinking" in b && b.thinking.trim() !== "") events.push(added({ id: `legacy:${n}:${i}`, type: "reasoning", text: b.thinking, ...parent }))
            else if ("call" in b) {
              events.push(added({ id: b.call, type: "tool_call", ...toolFields(b.name), input: b.input, status: "running", ...parent }))
              metas.set(b.call, { session: "s1" })
            }
          }
          return { events, metas }
        })
        const texts = step.blocks.flatMap((b) => ("text" in b && b.text.trim() !== "" ? [b.text] : []))
        if (step.parent === undefined && texts.length > 0) yield* Ref.set(said, texts.join("\n"))
        return writeNo
      }
      if (step._tag === "results") {
        const evs = step.results.map(([id, content, isError]): NewEvent => ({
          type: "item.updated",
          item_id: id,
          patch: { status: isError ? "failed" : "completed", result: { content } },
        }))
        yield* threads.appendFromAgent(task, evs)
      } else if (step._tag === "started") {
        const ev: NewEvent = { type: "item.updated", item_id: step.call, patch: { kind: "subagent", subagent: { status: "running" } } }
        yield* threads.appendFromAgent(task, [ev], new Map([[step.call, { session: "s1", subagent_task: step.task }]]))
      } else if (step._tag === "done") {
        const before = yield* Ref.getAndSet(said, null)
        const { writeNo } = yield* threads.writeFromAgent(task, (n) => {
          const ok = (step.subtype ?? "success") === "success" && step.isError !== true
          const events: Array<NewEvent> = []
          const metas = new Map<string, ItemMeta>()
          const result = step.text
          if (result !== undefined && ok && result.trim() !== "" && before?.trim() !== result.trim()) {
            events.push(added({ id: `legacy:${n}:result`, type: "assistant_message", text: result, metadata: { from_result: true } }))
            metas.set(`legacy:${n}:result`, { from_result: true })
          }
          const error = !ok && (result !== undefined || step.interrupted !== true) ? { error: result ?? step.subtype ?? "error" } : {}
          events.push(added({ id: `legacy:${n}`, type: "turn_result", ok, ...(step.interrupted === true ? { interrupted: true } : {}), ...error }))
          metas.set(`legacy:${n}`, { ...(result === undefined ? {} : { result_text: result }), compact: step.compact === true })
          return { events, metas }
        })
        return writeNo
      } else if (step._tag === "question") {
        const n = yield* threads.openRequest(task, {
          type: "question",
          questions: [{ id: "q", question: step.question, options: [{ label: "A" }] }],
          ...(step.metadata === undefined ? {} : { metadata: step.metadata }),
        })
        questions.set(step.question, `legacy:${n}`)
        return n
      } else if (step._tag === "answer") yield* die(threads.resolveRequest(task, questions.get(step.question) ?? "", { outcome: step.outcome }))
      return null
    }),
  )

const history = (steps: ReadonlyArray<Step>) =>
  Effect.gen(function* () {
    const threads = yield* Threads
    yield* die((yield* SqlClient.SqlClient)`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${at(0)})`)
    const task = (yield* die((yield* Tasks).create({ profile_id: ProfileId.make("p") }, Actor.user))).id
    const said = yield* Ref.make<string | null>(null)
    const questions = new Map<string, string>()
    const numbers: Array<WriteNo | null> = []
    const start = yield* DateTime.now
    for (const [i, step] of steps.entries()) {
      yield* TestClock.adjust(i * 1000 - (DateTime.toEpochMillis(yield* DateTime.now) - DateTime.toEpochMillis(start)))
      numbers.push(yield* writeStep(task, step, said, questions).pipe(Effect.provideService(Threads, threads)))
    }
    return { task, numbers }
  })

const report = (n: number, read: boolean): NewEvent =>
  added({ id: `legacy:${n}`, type: "notice", level: "info", code: "routine_report", text: `report ${n}`, metadata: { outcome: "reported", read } })

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
type Ctx = { readonly readers: Effect.Success<typeof ThreadReaders>; readonly threads: Effect.Success<typeof Threads> }
const test = <A>(name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () =>
    Effect.flatMap(Effect.all({ readers: ThreadReaders, threads: Threads }, { concurrency: 1 }), (ctx) => Effect.gen(() => f(ctx))).pipe(
      Effect.scoped,
      Effect.provide(TestBoard()),
    ),
  )

describe("ThreadReaders", () => {
  test("what the agent said: its messages' text, results' and API errors", function* ({ readers, threads }) {
    const { task: id } = yield* history([
      user("start", { auto: true, start: true }),
      assistant([text("Looking."), call("t1", "Bash", { command: "ls" }), text("Found it.")]),
      results(["t1", "a\nb"]),
      assistant([{ thinking: "hmm" }, text("  "), text("Done: two files.")]),
      done("Done: two files."),
      user("And now?"),
      assistant([text("Working on it.")]),
      done("All finished."),
    ])
    eq([yield* readers.lastAssistantText(id), yield* readers.saidSinceAsked(id)], ["All finished.", "All finished."])
    eq(yield* readers.userReplies(id, null), { replies: [["Done: two files.", "And now?"]], since: "Working on it.", earlier: 0 })
    const joined = yield* history([user("go"), assistant([text("one"), call("t1", "Read", { file_path: "/x" }), text("two")])])
    is(yield* readers.lastAssistantText(joined.task), "one\ntwo")
    const limited = yield* history([user("go"), assistant([text("Before.")]), assistant([text("You've hit your limit.")], { apiError: "rate_limit" })])
    is(yield* readers.lastAssistantText(limited.task), "You've hit your limit.")
    eq(yield* readers.userReplies(limited.task, null), { replies: [[null, "go"]], since: "You've hit your limit.", earlier: 0 })
    const asked = yield* history([assistant([text("Earlier.")]), user("Summarize?", { auto: true })])
    eq([yield* readers.saidSinceAsked(asked.task), yield* readers.lastAssistantText(asked.task)], [null, "Earlier."])
    assert.isNull(yield* readers.lastAssistantText((yield* history([])).task))
    const failed = yield* history([user("go"), assistant([text("Trying.")]), done(undefined, { subtype: "error_during_execution", isError: true })])
    is(yield* readers.saidSinceAsked(failed.task), "Trying.")
    const reported = yield* history([user("go"), assistant([text("Mine.")])])
    yield* threads.appendFromAgent(reported.task, [
      added({ id: "legacy:99", type: "notice", level: "error", code: "routine_report", text: "It broke", metadata: { outcome: "failed" } }),
    ])
    is(yield* readers.lastAssistantText(reported.task), "Mine.")
  })
  test("Telegram's: what the agent said in a turn, and how the latest turn ended", function* ({ readers }) {
    const steps: ReadonlyArray<Step> = [
      user("go"),
      assistant([text("Looking."), call("t1", "Bash", { command: "ls" }), text("Found it.")]),
      results(["t1", "a"]),
      done(),
      { _tag: "nothing" },
      done(""),
      user("And?"),
      assistant([text("Thinking.")]),
      done("All finished."),
      user("Compact", { auto: true }),
      done("", { compact: true }),
      user("Again"),
      assistant([text("Partly.")]),
      done(undefined, { subtype: "error_during_execution", isError: true }),
      user("Stop?"),
      done(undefined, { interrupted: true }),
      user("Late"),
      assistant([text("After the turn.")]),
    ]
    const { task: id, numbers } = yield* history(steps)
    const ends = steps.flatMap((s, i) => (s._tag === "done" ? [i] : []))
    const endNumbers = ends.map((i) => numbers[i] ?? WriteNo.make(0))
    const said = yield* Effect.forEach(endNumbers, (n) => readers.saidInTurn(id, n), { concurrency: 1 })
    eq(said, ["Looking.\nFound it.", null, "All finished.", null, "Partly.", null])
    eq([yield* readers.saidInTurn(id, WriteNo.make(99999)), yield* readers.saidInTurn(id, numbers[0] ?? WriteNo.make(0))], [null, null])
    eq(yield* readers.lastTurnEnd(id), { write_no: endNumbers[5], end: "failed" })
    for (const [n, end] of Object.entries({ 4: "failed", 3: "compact", 2: "reply", 0: "reply" }))
      is((yield* readers.lastTurnEnd((yield* history(steps.slice(0, (ends[Number(n)] ?? 0) + 1))).task))?.end, end, `end ${n}`)
    assert.isNull(yield* readers.lastTurnEnd((yield* history([user("go")])).task))
  })
  test("the user's replies: their own words, with what the agent said before each, and limits", function* ({ readers }) {
    const { task: id } = yield* history([
      user("Start working on this task.", { auto: true, start: true }),
      assistant([text("Which colour?")]),
      user("Blue."),
      assistant([text("And the size?")]),
      user("From another agent", { from_agent: true }),
      user("Review found issues", { auto: true }),
      assistant([text("Fixed.")]),
      user("[agent] note\n\nLarge.", { user_text: "  Large.  " }),
      user("Also round corners."),
      assistant([text("Will do.")]),
    ])
    const [r0, r1, r2] = [
      ["Which colour?", "Blue."],
      ["Fixed.", "Large."],
      [null, "Also round corners."],
    ] as const
    eq(yield* readers.userReplies(id, null), { replies: [r0, r1, r2], since: "Will do.", earlier: 0 })
    eq(yield* readers.userReplies(id, 1), { replies: [r2], since: "Will do.", earlier: 2 })
    eq(yield* readers.userReplies(id, 2), { replies: [r1, r2], since: "Will do.", earlier: 1 })
  })
  test("reads a long thread back as far as it needs", function* ({ readers }) {
    const filler = Array.from({ length: 150 }, (_, i) => user(`From an agent ${i}`, { from_agent: true }))
    const { task: id } = yield* history([user("first"), assistant([text("Long ago.")]), ...filler, user("Mine.")])
    const [r0, r1] = [
      [null, "first"],
      ["Long ago.", "Mine."],
    ] as const
    eq(yield* readers.userReplies(id, null), { replies: [r0, r1], since: null, earlier: 0 })
    eq(yield* readers.userReplies(id, 1), { replies: [r1], since: null, earlier: 1 })
    is(yield* readers.lastAssistantText(id), "Long ago.")
  })
  test("tool calls since a time, as Claude's blocks", function* ({ readers }) {
    const { task: id } = yield* history([
      user("go"),
      assistant([call("e1", "Edit", { file_path: "/a", old_string: "x", new_string: "y" })]),
      results(["e1", "error: no match", true]),
      assistant([call("b1", "Bash", { command: "echo hi > /repo/file" })]),
      results(["b1", "The user denied this action.", true]),
      assistant([call("m1", "mcp__huntaway__list_tasks"), call("a1", "mcp__app__thing")]),
      results(["m1", "[]"], ["a1", "ok"]),
      assistant([call("e2", "Write", { file_path: "/b", content: "z" })]),
      results(["e2", "written"]),
      assistant([call("e3", "Edit", { file_path: "/c" })], { parent: "x1" }),
      assistant([call("b2", "Bash", { command: "git commit -m x" })]),
    ])
    const all = yield* readers.toolCallsSince(id, null)
    const got = all.map((r) => `${r.call.id}:${r.call.name}:${r.result?.is_error ?? null}`)
    eq(got, [
      "e1:Edit:true",
      "b1:Bash:true",
      "m1:mcp__huntaway__list_tasks:false",
      "a1:mcp__app__thing:false",
      "e2:Write:false",
      "e3:Edit:null",
      "b2:Bash:null",
    ])
    eq(
      (yield* readers.toolCallsSince(id, at(6))).map((r) => r.call.id),
      ["e2", "e3", "b2"],
    )
    eq(all[0]?.result, { type: "tool_result", tool_use_id: "e1", content: "error: no match", is_error: true })
    eq([yield* readers.toolUse(id, "m1"), yield* readers.toolUse(id, "nope")], [{ name: "mcp__huntaway__list_tasks", input: {} }, null])
  })
  test("who wrote since a time", function* ({ readers }) {
    const { task: id } = yield* history([
      user("start", { auto: true }),
      assistant([text("ok")]),
      user("from an agent", { from_agent: true }),
      user("mine"),
      assistant([text("ok")]),
      user("merge", { auto: true }),
    ])
    const wrote = [yield* readers.userWroteSince(id, at(2)), yield* readers.userWroteSince(id, at(3))]
    const messaged = [yield* readers.userMessagedSince(id, at(5)), yield* readers.userMessagedSince(id, at(6))]
    eq([...wrote, ...messaged], [true, false, true, false])
  })
  test("a subagent's call, from what its lifecycle lines say", function* ({ readers }) {
    const { task: id } = yield* history([
      user("go"),
      assistant([
        call("ag1", "Agent", { description: "look", prompt: "look around" }),
        call("sk1", "Skill", { skill: "x" }),
        call("bg1", "Bash", { command: "sleep 9" }),
      ]),
      { _tag: "started", call: "ag1", task: "T1" },
      { _tag: "started", call: "sk1", task: "T2" },
      results(["ag1", "found it"], ["sk1", "done"], ["bg1", "started"]),
      assistant([call("codex-sub-1", "Agent", { description: "d", prompt: "p", run_in_background: true })]),
      { _tag: "started", call: "codex-sub-1", task: "thread-9" },
    ])
    const about = [
      sub("ag1"),
      sub(undefined, "T1"),
      sub("ag1", "T1"),
      sub(undefined, "T2"),
      sub("sk1"),
      sub(undefined, "T3"),
      sub("bg1"),
      sub(undefined, "thread-9"),
      sub(undefined, "nope"),
      {},
    ]
    const found = yield* Effect.forEach(about, (a) => readers.subagentCall(id, a), { concurrency: 1 })
    eq(found, ["ag1", "ag1", "ag1", null, null, null, null, "codex-sub-1", null, null])
  })
  test("a question's conversation moving on, the first user message and turns' messages", function* ({ readers }) {
    const { task: id, numbers } = yield* history([
      assistant([text("hello")]),
      user("Start", { auto: true, start: true }),
      { _tag: "question", question: "Which?" },
      assistant([text("waiting")]),
      user("Fix these", { auto: true, review_round: 2 }),
      user("A routine's prompt", { routine: true, auto: true }),
      user("[from x]\n\nmine", { user_text: "mine" }),
    ])
    const n = (i: number) => numbers[i] ?? WriteNo.make(0)
    eq([yield* readers.movedOn(id, n(2)), yield* readers.movedOn(id, n(6))], [true, false])
    eq([yield* readers.firstUserMessage(id), yield* readers.firstUserMessage((yield* history([assistant([text("x")])])).task)], [n(1), null])
    eq(yield* readers.userMessage(id, n(4)), { text: "Fix these", auto: true, review_round: 2 })
    eq(yield* readers.userMessage(id, n(5)), { text: "A routine's prompt", auto: true, routine: true })
    eq([yield* readers.userMessage(id, WriteNo.make(99999)), yield* readers.userMessage(id, n(3))], [null, null])
    eq(yield* readers.lastUserMessage(id), { text: "[from x]\n\nmine", user_text: "mine" })
  })
  test("the board's questions still waiting for an answer, and whether a call asked one", function* ({ readers, threads }) {
    const { task: id } = yield* history([
      user("go"),
      { _tag: "question", question: "Answered?" },
      { _tag: "answer", question: "Answered?", outcome: "answer" },
      { _tag: "question", question: "Open?", metadata: { call_id: "c1" } },
      { _tag: "question", question: "Replied?" },
      { _tag: "answer", question: "Replied?", outcome: "cancel" },
      { _tag: "question", question: "Merge?", metadata: { merge_approval: true } },
    ])
    yield* threads.openRequest(id, { id: "r1", type: "question", questions: [{ id: "Pick", question: "Pick" }] })
    const open = Effect.map(readers.openQuestions(id), (qs) => qs.map((q) => q.request.questions[0].question))
    eq(yield* open, ["Open?", "Merge?"])
    const [first] = yield* readers.openQuestions(id)
    yield* threads.resolveRequest(id, first?.request.id ?? "", { outcome: "cancel", message: "Answered with a message instead" })
    eq([yield* open, yield* readers.asked(id, "c1"), yield* readers.asked(id, "c2")], [["Merge?"], true, false])
  })
  test("the routines' reports the assistant hasn't read", function* ({ readers, threads }) {
    const { task: id } = yield* history([user("go")])
    yield* threads.appendFromAgent(id, [report(10, true), report(11, false)])
    eq(
      (yield* readers.unreadReports(id)).map((r) => r.text),
      ["report 11"],
    )
  })
  test("prompt analytics reads the user messages in its time range by their index, and one task's queries its own items", function* ({ readers }) {
    const sql = yield* SqlClient.SqlClient
    const { task: id } = yield* history([
      user("Do the thing, please", { auto: true, start: true }),
      user("A prompt"),
      user("From an agent", { from_agent: true }),
      assistant([text("ok")]),
      user("Review issues", { auto: true }),
    ])
    const profile = ProfileId.make("p")
    const got = (yield* readers.userMessagesBetween(profile, at(1), at(4))).map((m) => `${m.at}|${m.task_id === id}|${m.data.text}`)
    eq(got, [`${at(1)}|true|A prompt`, `${at(2)}|true|From an agent`])
    const statements: Array<readonly [string, ReadonlyArray<unknown>]> = []
    const capture: Statement.Transformer = (self) => Effect.sync(() => (statements.push(self.compile()), self))
    yield* Effect.all([readers.userMessagesBetween(profile, at(0), at(9)), readers.userMessagedSince(id, at(1))], { concurrency: 1 }).pipe(
      Effect.provideService(Statement.CurrentTransformer, capture),
    )
    const plan = ([query, params]: readonly [string, ReadonlyArray<unknown>]) =>
      Effect.map(die(sql.unsafe<{ detail: string }>(`EXPLAIN QUERY PLAN ${query}`, params)), (rows) => rows.map((r) => r.detail).join("; "))
    const [range, since] = statements.filter(([q]) => q.includes("FROM thread_items"))
    assert.match(yield* plan(range ?? ["", []]), /SEARCH i USING INDEX thread_items_user_time \(type=\? AND created_at>\? AND created_at<\?\)/)
    const own = yield* plan(since ?? ["", []])
    assert.match(own, /SEARCH thread_items USING (?:PRIMARY KEY|INDEX thread_items_pos) \(task_id=\?\)/)
    assert.notInclude(own, "thread_items_user_time")
  })
  test("attachments a thread links are referenced", function* ({ threads }) {
    const attachments = yield* Attachments
    const [a, b] = ["0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210"]
    const { task: id } = yield* history([
      user(`Look\n\nAttached files:\n- /data/attachments/${a}/shot.png`),
      assistant([call("r1", "Read", { file_path: `/data/attachments/${b}/notes.txt` })]),
    ])
    eq([...(yield* attachments.ofTask(id))].toSorted(), [a, b].toSorted())
    const asked = (yield* history([])).task
    yield* threads.openRequest(asked, {
      id: "r9",
      type: "permission",
      name: "Read",
      kind: "read",
      input: { file_path: `/data/attachments/${"a".repeat(32)}/y` },
    })
    eq([[...(yield* attachments.ofTask(asked))], (yield* attachments.referenced).has(b)], [["a".repeat(32)], true])
  })
})
