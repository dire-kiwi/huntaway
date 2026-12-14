import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, Option, Result, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SUGGESTIONS_CODE, TaskId, TaskSuggestions } from "@huntaway/contracts"
import type { Status } from "@huntaway/contracts"
import { fakeAgent, TestMcp } from "@huntaway/testing"
import { Actor } from "../platform/Changes.ts"
import { POSTED } from "../mcp/tools/suggestions.ts"
import { agentOf, agentOn, call, err, ok, profile, project, setTask, task } from "../mcp/tools/tests/board.ts"
import { Questions, SETTLED } from "../permissions/Questions.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { cardText, DEFAULT_REMIND, suggestionRow } from "./suggestionText.ts"
import { Suggestions } from "./Suggestions.ts"
import { eq, inc, insertRoutine, is, tag } from "./tests/helpers.ts"

const cards = (thread: TaskId) =>
  Effect.flatMap(Threads, (t) =>
    Effect.map(t.stored(thread), (stored) =>
      stored.entries.flatMap(({ item }) => {
        if (item.type !== "notice" || item.code !== SUGGESTIONS_CODE) return []
        const card = Schema.decodeUnknownOption(TaskSuggestions)(item.metadata)
        return Option.isSome(card) ? [{ id: item.id, text: item.text, card: card.value }] : []
      }),
    ),
  )
const taskOf = (id: string) => Effect.flatMap(TaskRepo, (r) => r.get(TaskId.make(id))).pipe(Effect.map((t) => t ?? assert.fail("no task")))
const one = (s: Readonly<Record<string, unknown>>) => ({ suggestions: [{ task: "HA-1", reason: "Why", actions: ["done"], ...s }] })
const sug = (key: string, reason: string, actions: ReadonlyArray<string>, extra: Readonly<Record<string, unknown>> = {}) => ({
  task: key,
  reason,
  actions,
  ...extra,
})

type Env = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
const makeCtx = Effect.gen(function* () {
  const p = yield* profile("personal")
  const ha = yield* project(p, "huntaway", "HA")
  const suggestions = yield* Suggestions
  return { p, ha, suggestions }
})
const test = <A>(name: string, f: (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>) =>
  it.effect(name, () => Effect.flatMap(makeCtx, (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.provide(TestMcp())))

describe("suggest_task_actions", () => {
  test("puts a card of tasks in the assistant's thread; each row does what the user picks, once", function* ({ p, ha, suggestions }) {
    const [merged, stale, later, gone] = [
      yield* task(ha, "Merged on GitHub"),
      yield* task(ha, "Stale idea"),
      yield* task(ha, "Come back to"),
      yield* task(ha, "Duplicate"),
    ]
    const me = yield* agentOf(p)
    const thread = me.run.task_id
    const body = {
      title: "  Tidy the board  ",
      suggestions: [
        sug("HA-1", "Its pull request was merged 3 days ago", ["done", "merge"]),
        sug("HA-2", "No activity for a month", ["backlog", "wont_fix"]),
        sug("HA-3", "Waits on the release", ["remind"], { remind_at: "3d" }),
        sug("HA-4", "Same as HA-1", ["delete", "remind"]),
      ],
    }
    eq(ok(yield* call(me, "suggest_task_actions", body)), { ok: true, count: 4, note: POSTED })
    const [posted] = yield* cards(thread)
    const card = posted?.card ?? assert.fail("no card")
    eq([card.title, posted?.text], ["Tidy the board", cardText(card)])
    const rows = card.suggestions.map((s) => `${s.task_id}|${s.key}|${s.title}|${s.actions.join(",")}|${s.remind_at}|${s.outcome === null}`)
    eq(rows, [
      `${merged.id}|HA-1|Merged on GitHub|done,merge|null|true`,
      `${stale.id}|HA-2|Stale idea|backlog,wont_fix|null|true`,
      `${later.id}|HA-3|Come back to|remind|3d|true`,
      `${gone.id}|HA-4|Duplicate|delete,remind|${DEFAULT_REMIND}|true`,
    ])
    const item = posted?.id ?? ""
    const act = (i: number, choice: Parameters<typeof suggestions.act>[3], extra: Partial<Parameters<typeof suggestions.act>[4]> = {}) =>
      suggestions.act(thread, item, i, choice, { by: Actor.user, ...extra })
    const moves: Array<[string, Status]> = []
    yield* act(0, "done", { beforeMove: (id, status) => Effect.sync(() => void moves.push([id, status])) })
    const done = yield* taskOf(merged.id)
    eq([done.status, done.resolution, moves], ["done", "done", [[merged.id, "done"]]])
    is(yield* tag(act(0, "merge")), "SuggestionClosed")
    is(yield* tag(act(1, "done")), "Invalid")
    is(yield* tag(act(9, "keep")), "SuggestionNotFound")
    is(yield* tag(suggestions.act(thread, "legacy:999999", 0, "keep", { by: Actor.user })), "SuggestionNotFound")
    yield* act(1, "wont_fix")
    const staleNow = yield* taskOf(stale.id)
    eq([staleNow.status, staleNow.resolution], ["done", "wont_fix"])
    const before = yield* DateTime.now
    yield* act(2, "remind")
    const reminded = yield* taskOf(later.id)
    eq([reminded.reminder, reminded.remind_at], ["Waits on the release", DateTime.formatIso(DateTime.add(before, { days: 3 }))])
    yield* act(3, "keep")
    is((yield* taskOf(gone.id)).status, "todo")
    const outcomes = (yield* cards(thread))[0]?.card.suggestions.map((s) => `${s.outcome?.choice}:${s.outcome?.remind_at}`)
    eq(outcomes, ["done:undefined", "wont_fix:undefined", `remind:${reminded.remind_at}`, "keep:undefined"])
  })
  test("merges, moves to the backlog, sends a message (as the board's send does) and deletes, as the board's buttons do", function* ({ p, ha, suggestions }) {
    const [a, b, c, d, busy] = [
      yield* task(ha, "To merge"),
      yield* task(ha, "Later"),
      yield* task(ha, "Ask"),
      yield* task(ha, "Delete me"),
      yield* task(ha, "Half done"),
    ]
    yield* setTask(busy.id, { status: "in_progress", todos: '[{"text": "Write it", "status": "completed"}, {"text": "Test it", "status": "in_progress"}]' })
    const me = yield* agentOf(p)
    const thread = me.run.task_id
    const list = [
      sug("HA-1", "Approved", ["merge"]),
      sug("HA-2", "Not now", ["backlog"]),
      sug("HA-3", "Needs a rebase", ["message"], { message: "Please rebase onto main" }),
      sug("HA-4", "A duplicate", ["delete"]),
      sug("HA-5", "Stalled", ["backlog"]),
    ]
    ok(yield* call(me, "suggest_task_actions", { suggestions: list }))
    const [posted] = yield* cards(thread)
    is(posted?.card.title, "Tasks to tidy up")
    const item = posted?.id ?? ""
    const act = (i: number, choice: Parameters<typeof suggestions.act>[3], extra: Partial<Parameters<typeof suggestions.act>[4]> = {}) =>
      suggestions.act(thread, item, i, choice, { by: Actor.user, ...extra })
    yield* act(0, "merge")
    assert.include(["ready_for_merge", "done"], (yield* taskOf(a.id)).status)
    yield* act(1, "backlog")
    is((yield* taskOf(b.id)).status, "backlog")
    yield* (yield* Questions).ask(c.id, "q1", { question: "Which base?", options: [], multi_select: false, allow_other: true })
    yield* act(2, "message")
    const cStored = yield* (yield* Threads).stored(c.id)
    eq(cStored.requests.at(-1)?.resolution, { outcome: "cancel", message: SETTLED.replied })
    assert.isDefined(cStored.entries.find((e) => e.item.type === "user_message" && e.item.text === "Please rebase onto main"))
    assert.isTrue((yield* taskOf(c.id)).running)
    yield* act(3, "delete")
    assert.isNull(yield* (yield* TaskRepo).get(d.id))
    eq(
      [yield* tag(act(4, "backlog")), (yield* taskOf(busy.id)).status, (yield* cards(thread))[0]?.card.suggestions[4]?.outcome],
      ["Conflict", "in_progress", null],
    )
    yield* act(4, "backlog", { todosOverride: true })
    is((yield* taskOf(busy.id)).status, "backlog")
  })
  test("is the assistant's and its routines' (whose cards go in the assistant's thread), and checks what it's given", function* ({ p, ha }) {
    yield* task(ha, "One")
    const a = yield* agentOf(p)
    const worker = yield* agentOn(yield* task(ha, "Worker"))
    inc(err(yield* call(worker, "suggest_task_actions", one({}))), "only available to the profile's assistant")
    const invalid: ReadonlyArray<readonly [Record<string, unknown>, string]> = [
      [one({ actions: ["archive"] }), "schema"],
      [one({ actions: ["done", "merge", "backlog", "remind", "delete"] }), "schema"],
      [{ suggestions: [] }, "schema"],
      [one({ task: "HA-99" }), "not on a board on this host"],
      [one({ reason: " " }), "needs a reason"],
      [one({ actions: ["done", "done"] }), "an action twice"],
      [one({ actions: ["message"] }), "give the message"],
      [one({ actions: ["remind"], remind_at: "soon" }), "remind_at must be"],
      [{ suggestions: [one({}).suggestions[0], sug("HA-1", "Again", ["backlog"])] }, "suggested twice"],
    ]
    for (const [args, msg] of invalid) inc(err(yield* call(a, "suggest_task_actions", args)), msg)
    eq(yield* cards(a.run.task_id), [])
    const routine = yield* insertRoutine(p.id, a.run.task_id, "Tidy")
    ok(yield* call(yield* fakeAgent({ task: routine }), "suggest_task_actions", one({})))
    eq([(yield* cards(a.run.task_id)).length, yield* cards(routine)], [1, []])
  })
})

describe("suggestionRow", () => {
  const now = DateTime.makeUnsafe("2026-11-19T00:00:00.000Z")
  const zone = DateTime.zoneMakeOffset(0)
  const row = (s: Partial<Parameters<typeof suggestionRow>[0]>) =>
    suggestionRow({ task_id: "t", key: "HA-1", title: "One", reason: "Why", actions: ["done"], ...s }, now, zone)
  it("keeps what the actions use, trimmed, and nothing they don't", () => {
    const r = row({ reason: "  Why  ", actions: ["remind", "message"], remind_at: " 2w ", message: " Rebase " })
    const want = { task_id: "t", key: "HA-1", title: "One", reason: "Why", actions: ["remind", "message"], remind_at: "2w", message: "Rebase", outcome: null }
    eq(Result.getOrUndefined(r), want)
    const plain = Result.getOrUndefined(row({ remind_at: "2w", message: "Rebase" }))
    eq([plain?.remind_at, plain?.message, Result.isFailure(row({ reason: "x".repeat(501) }))], [null, null, true])
  })
})
