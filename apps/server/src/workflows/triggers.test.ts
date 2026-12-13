import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import type { WorkflowNodeRun } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import { MergeGate } from "../merge/MergeGate.ts"
import { Workflows } from "./Workflows.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const wf = <A, E>(name: string, body: Effect.Effect<A, E, B.BoardR>) => it.effect(name, () => B.onBoard(body))

describe("what starts a run", () => {
  wf(
    "a workflow starts when its task enters its column, and not when it's off",
    Effect.gen(function* () {
      yield* B.workable({ status: "backlog" })
      const first = yield* B.make(B.g([B.trig("t", "status", { status: "in_review" }), B.setSt("m", "todo")], "t:out->m"))
      const second = yield* B.make(B.g([B.trig("t", "status", { status: "todo" }), B.setSt("m", "backlog")], "t:out->m"), "Second", false)
      yield* B.moveTo("in_review")
      eq([(yield* B.task()).status, (yield* B.latest(first)).state, yield* B.runsOf(second)], ["todo", "done", []])
      yield* B.moveTo("in_review")
      eq([(yield* B.task()).status, (yield* B.runsOf(first)).length], ["todo", 2])
      yield* (yield* Workflows).delete(first.id)
      eq(yield* B.runsOf(first), [])
    }),
  )

  wf(
    "a finished workflow holds the task in progress and moves it on",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      yield* B.agentFinishes()
      assert.strictEqual((yield* B.task()).status, "in_review")
      const w = yield* B.make(B.g([B.trig("t", "finished"), B.cond("c", "label", { value: "plan" }), B.setSt("m", "backlog")], "t:out->c, c:no->m"))
      yield* B.agentFinishes()
      const run = yield* B.latest(w)
      eq([(yield* B.task()).status, run.source, run.state, B.states(run)], ["backlog", "finished", "done", { t: "done:done", c: "done:no", m: "done" }])
      const workflows = yield* Workflows
      yield* workflows.update(w.id, { enabled: false })
      yield* B.agentFinishes()
      assert.strictEqual((yield* B.task()).status, "in_review")
      yield* workflows.update(w.id, { enabled: true })
      yield* B.setTask(B.TASK, { status: "todo" })
      yield* B.moveTo("in_progress")
      assert.strictEqual((yield* B.latest(w)).id, run.id)
    }),
  )

  wf(
    "a finished run that leaves the task where it was moves it on",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      const w = yield* B.make(B.g([B.trig("t", "finished"), B.agt("a", "Notes"), B.setSt("m", "in_review")], "t:out->a, a:done->m"))
      yield* B.agentFinishes()
      let t = yield* B.task()
      assert.strictEqual(t.status, "needs_attention")
      assert.isTrue((t.attention_reason ?? "").startsWith('The workflow "Review" failed at Notes: '), t.attention_reason ?? "")
      yield* B.updateGraph(w.id, B.g([B.col("t", "in_progress", { prompt: "" }), B.cond("c", "has_pr")], "t:done->c"))
      yield* B.agentFinishes()
      t = yield* B.task()
      eq([t.status, t.attention_reason], ["in_review", null])
    }),
  )

  wf(
    "a project that doesn't use workflows keeps the board's handling and runs them only by hand",
    Effect.gen(function* () {
      yield* B.workable({ status: "backlog" })
      yield* B.setProject({ use_workflows: 0 })
      const w = yield* B.make(B.g([B.col("ci", "in_review", { prompt: "Check it." }), B.col("out", "backlog")], "ci:done->out"))
      const [eng, t] = [yield* B.engine, yield* B.task()]
      eq([yield* eng.facts.mergeInstructions(t), yield* eng.facts.boardOpensPr(t), yield* eng.facts.finishDue(t)], [null, false, null])
      yield* B.moveTo("todo")
      yield* B.moveTo("in_review")
      eq(yield* B.runsOf(w), [])
      const run = yield* eng.run(w.id, B.TASK)
      eq([run.source, run.workflow_name], ["manual", "Review"])
    }),
  )

  wf(
    "a task held for a run that doesn't start goes to review, and deciding a merge starts its new column's workflow",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      const w = yield* B.make(B.g([B.col("work", "in_progress"), B.cond("c", "has_pr")], "work:done->c"))
      yield* B.agentFinishes()
      eq([(yield* B.task()).status, (yield* B.runsOf(w)).length], ["in_review", 1])
      yield* B.setTask(B.TASK, { status: "in_progress" })
      yield* (yield* B.engine).workDone({
        _tag: "WorkflowWorkDone",
        task: B.TASK,
        due: { workflow_id: w.id, node: "work", run_id: null },
        mergeFinished: false,
      })
      yield* B.settle
      eq([(yield* B.runsOf(w)).length, (yield* B.task()).status], [1, "in_review"])

      yield* B.setTask(B.TASK, { status: "needs_attention", merging: true, merge_approval: "pending" })
      const w2 = yield* B.make(B.g([B.trig("t", "status", { status: "in_review" }), B.cond("c", "has_pr")], "t:out->c"), "Merge")
      assert.strictEqual((yield* (yield* MergeGate).decide(B.TASK, false)).status, "in_review")
      yield* B.settle
      assert.strictEqual((yield* B.latest(w2)).state, "done")
    }),
  )

  wf(
    "a stopped finished run moves the task on unless its agent started again",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      const w = yield* B.make(B.g([B.trig("t", "finished"), B.agt("a", "Notes"), B.setSt("m", "in_review")], "t:out->a, a:done->m"))
      const thread = yield* B.stepThread("notes", "Notes (Review) of X-1")
      yield* B.stepAgent(thread)
      const steps: Readonly<Record<string, WorkflowNodeRun>> = {
        t: { state: "done", port: "done", start: true },
        a: { state: "running", thread_id: thread, after_run: "" },
      }
      let run = yield* B.runByHand(w, steps, { source: "finished" })
      const again = yield* fakeAgent({ task: B.TASK, kind: "prompt" })
      const e = yield* B.engine
      yield* e.supersede(B.TASK)
      yield* B.settle
      eq([(yield* B.latest(w)).state, (yield* B.task()).status], ["stopped", "in_progress"])
      yield* (yield* SqlClient.SqlClient)`UPDATE runs SET status = 'exited' WHERE task_id = ${B.TASK}`.pipe(Effect.orDie)
      run = yield* B.runByHand(w, steps, { source: "finished", task_run: again.run.id })
      eq(yield* e.stopTask(B.TASK), { stopped: true })
      yield* B.settle
      const t = yield* B.task()
      eq([(yield* B.latest(w)).id, t.status], [run.id, "needs_attention"])
      assert.isTrue((t.attention_reason ?? "").startsWith('The workflow "Review" was stopped before it moved the task'), t.attention_reason ?? "")
    }),
  )

  wf(
    "an unfinished todo list holds the task and asks for finish_work in In progress or another column",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      const w = yield* B.make(B.g([B.col("work", "in_progress", { done_when: "finish" }), B.col("out", "backlog")], "work:done->out"))
      yield* B.agentFinishes({ finished: true, todos: [{ text: "Add tests", status: "pending" }] })
      eq(yield* B.runsOf(w), [])
      let asked = yield* B.lastSent()
      assert.isTrue(asked.startsWith("Your todo list still has unfinished items"), asked)
      assert.include(asked, "call `finish_work`")
      assert.include(asked, "The board then moves the task to Backlog")
      yield* B.agentFinishes({ finished: true, todos: [] })
      eq([(yield* B.task()).status, (yield* B.task()).project_id], ["backlog", B.PROJECT])

      yield* B.updateGraph(w.id, B.g([B.col("ci", "in_review", { prompt: "Check the CI.", done_when: "finish" }), B.col("out", "backlog")], "ci:done->out"))
      yield* B.setTask(B.TASK, { status: "todo", session_id: "sess" })
      yield* B.moveTo("in_review")
      const note =
        "call `finish_work`, then end your turn with a summary of what you did. A turn that ends without it leaves the task in Needs attention. The board then moves the task to Backlog."
      assert.include(yield* B.lastSent(), note)
      assert.strictEqual((yield* B.latest(w)).state, "running")
      yield* B.agentFinishes({ finished: true, todos: [{ text: "Fix CI", status: "pending" }] })
      asked = yield* B.lastSent()
      assert.isTrue(asked.startsWith("Your todo list still has unfinished items"), asked)
      assert.include(asked, note)
      assert.strictEqual((yield* B.latest(w)).state, "running")
      yield* B.agentFinishes({ finished: true, todos: [] })
      eq([(yield* B.task()).status, (yield* B.latest(w)).state], ["backlog", "done"])
    }),
  )
})
