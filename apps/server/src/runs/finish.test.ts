import { assert, describe, it } from "@effect/vitest"
import { Timestamp } from "@huntaway/contracts"
import type { Todo } from "@huntaway/contracts"
import { APPROVAL, decideFinish, nudged, outcomeOf, PLAN_READY, reviewDue, todoReason } from "./finish.ts"
import type { FinishDecision, FinishFacts } from "./finish.ts"
import { Outcome } from "./Run.ts"

const baseTask: FinishFacts["task"] = {
  kind: "task",
  status: "in_progress",
  merging: false,
  remerge: false,
  merge_approval: null,
  task_type: null,
  project_id: null,
  todos: [],
  limit_reset_at: null,
}
const promptRun = (over: Partial<FinishFacts["run"]> = {}): FinishFacts["run"] => ({ kind: "prompt", attention: null, finished: false, ...over })
const decide = (over: Partial<FinishFacts> = {}) =>
  decideFinish({
    outcome: Outcome.ok,
    run: promptRun(),
    task: baseTask,
    limitAhead: false,
    limitWait: false,
    configName: "Work",
    mergeHeld: null,
    mergesToDone: false,
    finishDue: null,
    planOnly: false,
    nudged: false,
    endOfMergeQueue: 9,
    reviewDue: false,
    ...over,
  })
const todo = (text: string, status: Todo["status"]): Todo => ({ text, status })
type Columns = FinishDecision["columns"]
const att = (attention_reason: string, more: Columns = {}): Columns => ({ running: false, attention_reason, status: "needs_attention", ...more })
const cleared = (more: Columns = {}): Columns => ({ running: false, attention_reason: null, ...more })

describe("outcomeOf", () => {
  it("a stop is cancelled; the last turn's error fails it; exit 0 after a result is ok; else how it exited, with err.log", () => {
    const r = { stop: "none", result_error: null, saw_result: true } as const
    const ok = { code: 0, signal: null }
    assert.deepStrictEqual(outcomeOf({ ...r, stop: "interrupted" }, ok, ""), Outcome.cancelled)
    assert.deepStrictEqual(outcomeOf({ ...r, result_error: "boom" }, ok, ""), Outcome.failed("boom"))
    assert.deepStrictEqual(outcomeOf(r, ok, ""), Outcome.ok)
    assert.deepStrictEqual(outcomeOf({ ...r, saw_result: false }, ok, ""), Outcome.failed("the agent exited with code 0"))
    assert.deepStrictEqual(outcomeOf(r, { code: null, signal: 9 }, " oops \n"), Outcome.failed("the agent was killed by signal 9\noops"))
    assert.deepStrictEqual(
      outcomeOf(r, { code: null, signal: null, error: "the run's folder was removed" }, ""),
      Outcome.failed("the run's folder was removed"),
    )
  })
})

describe("decideFinish", () => {
  it("cancelled, failed, a question, done", () => {
    const stopped = decide({ outcome: Outcome.cancelled })
    assert.deepStrictEqual([stopped.columns, stopped.notices], [att("Stopped by user"), [{ level: "warning", text: "Run stopped" }]])
    const failed = decide({ outcome: Outcome.failed("no login\nmore") })
    assert.deepStrictEqual([failed.columns, failed.notices], [att("Run failed: no login"), [{ level: "error", text: "Run failed", detail: "no login\nmore" }]])
    assert.deepStrictEqual(decide({ run: promptRun({ attention: "Which one?" }) }).columns, att("Which one?"))
    assert.deepStrictEqual(decide({ task: { ...baseTask, status: "done" } }).columns, cleared())
  })

  it("out of usage: waits for the reset (the profile's setting) or needs attention, and keeps what is queued", () => {
    const out = {
      outcome: Outcome.failed("You've hit your limit · resets 5pm"),
      limitAhead: true,
      task: { ...baseTask, limit_reset_at: Timestamp.make("2026-11-12T17:00:00.000Z") },
    } as const
    const waits = decide({ ...out, limitWait: true })
    assert.deepStrictEqual(waits.columns, cleared({ waiting: true, status: "in_progress" }))
    assert.deepStrictEqual(
      waits.notices.map((n) => n.text),
      ["Work is out of usage", "Waiting for Work's usage limit to reset"],
    )
    assert.isFalse(waits.sendQueued)
    assert.deepStrictEqual(decide(out).columns, att("You've hit your limit · resets 5pm"))
    assert.strictEqual(decide({ ...out, limitWait: true, task: { ...out.task, merging: true } }).columns.status, "needs_attention")
  })

  it("merging: the approval, a merge said to be finished, one not; stepping out rejoins the queue at its end", () => {
    const merging = { ...baseTask, merging: true }
    assert.strictEqual(decide({ task: { ...merging, merge_approval: "pending" } }).columns.attention_reason, APPROVAL)
    assert.deepStrictEqual(decide({ task: merging, mergesToDone: true, run: promptRun({ finished: true }) }).columns, cleared({ merging: false }))
    assert.strictEqual(decide({ task: merging }).columns.attention_reason, "The agent finished without marking the task merged")
    const back = decide({ task: { ...baseTask, remerge: true } })
    assert.deepStrictEqual(back.columns, cleared({ status: "ready_for_merge", merging: true, remerge: false, position: 9 }))
    assert.deepStrictEqual(back.notices, [{ level: "info", text: "Back in the merge queue" }])
    assert.deepStrictEqual(
      decide({ task: merging, mergeHeld: "WEB-3 was closed: choose where it merges now" }).columns,
      att("WEB-3 was closed: choose where it merges now", { merging: false, remerge: false, merge_approval: null }),
    )
  })

  it("the assistant and the pens wait for the next message, a routine is done, a task goes to review or its plan waits", () => {
    assert.deepStrictEqual(
      (["assistant", "pen", "routine", null] as const).map((task_type) => decide({ task: { ...baseTask, task_type } }).columns.status),
      ["todo", "todo", "done", "in_review"],
    )
    assert.deepStrictEqual(decide({ planOnly: true }).columns, att(PLAN_READY))
    assert.deepStrictEqual(decide({ task: { ...baseTask, kind: "review" } }).columns, cleared())
  })

  it("an unfinished todo list holds the task in progress and asks its agent once, then it needs attention", () => {
    const todos = [todo("one", "completed"), todo("two", "in_progress"), todo("three", "pending")]
    const first = decide({ task: { ...baseTask, todos } })
    assert.deepStrictEqual([first.columns, first.nudge?.map((x) => x.text)], [cleared(), ["two", "three"]])
    const again = decide({ task: { ...baseTask, todos }, nudged: true })
    assert.deepStrictEqual([again.columns, again.nudge], [att(todoReason([todos[1] ?? todo("", "pending"), todos[2] ?? todo("", "pending")])), null])
    assert.isNull(decide({ task: { ...baseTask, todos, task_type: "assistant" } }).nudge)
    assert.isNull(decide({ task: { ...baseTask, todos }, outcome: Outcome.cancelled }).nudge)
    assert.deepStrictEqual(
      [
        nudged({ text: "Your todo list still has unfinished items, so…", auto: true }),
        nudged({ text: "Your todo list still has unfinished items", auto: false }),
      ],
      [true, false],
    )
  })

  it("a compaction never moves the card, and says when it stopped or failed", () => {
    const compact = promptRun({ kind: "compact" })
    assert.deepStrictEqual(decide({ run: compact }), {
      notices: [],
      columns: { running: false },
      sendQueued: true,
      nudge: null,
      workDone: false,
      mergeFinished: false,
      review: false,
    })
    assert.deepStrictEqual(decide({ run: compact, outcome: Outcome.failed("x") }).notices, [{ level: "error", text: "Compacting failed", detail: "x" }])
    assert.deepStrictEqual(decide({ run: compact, outcome: Outcome.cancelled }).notices, [{ level: "warning", text: "Compacting stopped" }])
  })

  it("a workflow column holds the task for its run, or needs attention when the agent didn't say its work was done", () => {
    const due = { status: "in_progress" as const, asksFinish: false }
    const asks = { ...due, asksFinish: true }
    const held = decide({ finishDue: due })
    assert.deepStrictEqual([held.columns.status, held.columns.attention_reason, held.workDone], [undefined, null, true])
    const unfinished = decide({ finishDue: asks })
    assert.deepStrictEqual(
      [unfinished.columns.status, unfinished.columns.attention_reason, unfinished.workDone],
      ["needs_attention", "The agent ended its turn without saying its work in In progress is done (with finish_work)", false],
    )
    assert.isTrue(decide({ finishDue: asks, run: promptRun({ finished: true }) }).workDone)
    const plan = decide({ finishDue: asks, planOnly: true })
    assert.deepStrictEqual([plan.columns.status, plan.columns.attention_reason, plan.workDone], ["needs_attention", PLAN_READY, false])
    const todos = decide({ finishDue: due, task: { ...baseTask, todos: [todo("Add tests", "pending")] } })
    assert.deepStrictEqual([todos.columns.status, todos.workDone, todos.nudge?.length], [undefined, false, 1])
    assert.isFalse(decide({ finishDue: due, outcome: Outcome.failed("x") }).workDone)
    assert.isFalse(decide({ finishDue: due, run: promptRun({ attention: "Which one?" }) }).workDone)
  })

  it("a merge its workflow moves to Done: finished leaves the queue for it; not said, it needs attention", () => {
    const merging = { ...baseTask, status: "ready_for_merge" as const, merging: true }
    const said = decide({ task: merging, mergesToDone: true, run: promptRun({ finished: true }) })
    assert.deepStrictEqual([said.columns.status, said.columns.merging, said.mergeFinished], [undefined, false, true])
    const not = decide({ task: merging, mergesToDone: true })
    assert.deepStrictEqual(
      [not.columns.status, not.columns.attention_reason, not.mergeFinished],
      ["needs_attention", "The agent finished without saying the task is merged (with finish_work)", false],
    )
  })

  it("a task its project reviews stays in In progress for its review (HE-66), but not one going elsewhere", () => {
    const reviewed = decide({ reviewDue: true })
    assert.deepStrictEqual([reviewed.columns.status, reviewed.columns.attention_reason, reviewed.review], ["in_progress", null, true])
    assert.deepStrictEqual([decide().columns.status, decide().review], ["in_review", false])
    for (const over of [
      { outcome: Outcome.failed("x") },
      { run: promptRun({ attention: "Which one?" }) },
      { planOnly: true },
      { task: { ...baseTask, remerge: true } },
      { task: { ...baseTask, todos: [todo("Add tests", "pending")] } },
      { finishDue: { status: "in_progress" as const, asksFinish: false } },
    ]) {
      assert.isFalse(decide({ reviewDue: true, ...over }).review)
    }
  })

  it("reviewDue: a task with a ready worktree on a branch, in a project that reviews automatically, where agents run", () => {
    const t = { kind: "task" as const, worktree_state: "ready" as const, worktree_path: "/w", branch: "b" }
    const p = { auto_review: true, use_workflows: false }
    assert.deepStrictEqual(
      [
        reviewDue(t, p, false),
        reviewDue(t, p, true),
        reviewDue(t, null, false),
        reviewDue(t, { ...p, auto_review: false }, false),
        reviewDue(t, { ...p, use_workflows: true }, false),
        reviewDue({ ...t, worktree_state: "none" }, p, false),
        reviewDue({ ...t, branch: null }, p, false),
        reviewDue({ ...t, kind: "review" }, p, false),
      ],
      [true, false, false, false, false, false, false, false],
    )
  })
})
