import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { COLUMN_ROUNDS, Timestamp } from "@huntaway/contracts"
import { Workflows } from "./Workflows.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const wf = <A, E>(name: string, body: Effect.Effect<A, E, B.BoardR>) => it.effect(name, () => B.onBoard(body))
const workLoop = (work: object = {}) =>
  B.g([B.col("work", "in_progress", work), B.col("review", "in_review"), B.cond("c", "has_pr")], "work:done->review, review:done->c, c:no->work")

describe("column nodes", () => {
  wf(
    "an edge into a column moves the task, and the next run starts from there",
    Effect.gen(function* () {
      yield* B.workable({ status: "backlog" })
      const w = yield* B.make(B.g([B.col("todo", "todo"), B.col("review", "in_review"), B.cond("has_pr", "has_pr")], "todo:done->review, review:done->has_pr"))
      yield* B.moveTo("todo")
      assert.strictEqual((yield* B.task()).status, "in_review")
      const runs = yield* B.runsOf(w)
      const [r2, r1] = runs
      eq(
        [runs.length, r1?.nodes["todo"]?.start, r1?.nodes["review"]?.state, r1?.nodes["review"]?.port, r1?.nodes["has_pr"]?.state],
        [2, true, "done", undefined, "skipped"],
      )
      eq([r2?.nodes["review"]?.start, r2?.nodes["has_pr"]?.port, r2?.nodes["todo"]?.state, r1?.state, r2?.state], [true, "no", "skipped", "done", "done"])
    }),
  )

  wf(
    "a column's prompt is the start prompt, and says what the board does next",
    Effect.gen(function* () {
      yield* B.workable()
      const [facts, p] = [(yield* B.engine).facts, yield* B.project]
      let t = yield* B.task()
      assert.isNull(yield* facts.startInstructions(t, p))
      const w = yield* B.make(B.lifecycle())
      const text = (yield* facts.startInstructions(t, p)) ?? ""
      assert.isTrue(text.startsWith("Build Fix the thing."), text)
      assert.include(text, "end your turn with a summary of what you did. The board then pushes your branch and opens its pull request")
      assert.include(text, "and moves the task to In review.")
      eq([yield* facts.boardOpensPr(t), yield* facts.mergeInstructions(t)], [true, "Squash it into X-1."])
      yield* B.updateGraph(w.id, B.lifecycle({ work: { prompt: "", done_when: "finish" } }))
      const blank = (yield* facts.startInstructions(t, p)) ?? ""
      assert.isTrue(blank.startsWith("Start working on this task.\n\nWhen the work you were asked for here is complete, call `finish_work`"), blank)
      yield* (yield* Workflows).update(w.id, { enabled: false })
      t = yield* B.task()
      eq([yield* facts.startInstructions(t, p), yield* facts.mergeInstructions(t), yield* facts.boardOpensPr(t)], [null, null, false])
    }),
  )

  wf(
    "a finish_work column needs attention when the agent doesn't say its work is done",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress" })
      const w = yield* B.make(B.g([B.col("work", "in_progress", { done_when: "finish" }), B.col("out", "backlog")], "work:done->out"))
      yield* B.agentFinishes()
      const t = yield* B.task()
      eq(
        [t.status, t.attention_reason, yield* B.runsOf(w)],
        ["needs_attention", "The agent ended its turn without saying its work in In progress is done (with finish_work)", []],
      )
      yield* B.agentFinishes({ finished: true })
      assert.strictEqual((yield* B.task()).status, "backlog")
    }),
  )

  wf(
    "a column with a prompt sends it, waits for the agent, stops if moved, and doesn't re-run with nothing after",
    Effect.gen(function* () {
      yield* B.workable({ status: "todo", task: { session_id: "sess" } })
      const w = yield* B.make(B.g([B.col("ci", "in_review", { prompt: "Check the CI of {{branch}}." }), B.col("out", "backlog")], "ci:done->out"))
      yield* B.moveTo("in_review")
      const waiting = yield* B.latest(w)
      eq([waiting.state, waiting.nodes["ci"]?.state, (yield* B.task()).status], ["running", "running", "needs_attention"])
      assert.strictEqual(
        yield* B.lastSent(),
        "Check the CI of ia/x-1.\n\nWhen you're done, end your turn with a summary of what you did. The board then moves the task to Backlog.",
      )
      yield* B.agentFinishes()
      const run = yield* B.latest(w)
      eq(
        [(yield* B.task()).status, run.id, run.state, run.source, run.nodes["ci"]?.port, run.nodes["out"]?.state],
        ["backlog", waiting.id, "done", "finished", "done", "done"],
      )
      yield* B.setTask(B.TASK, { status: "todo" })
      yield* B.moveTo("in_review")
      const again = yield* B.latest(w)
      assert.strictEqual(again.state, "running")
      yield* B.moveTo("todo")
      const stopped = yield* B.latest(w)
      eq([stopped.id, stopped.state, stopped.detail], [again.id, "stopped", "Stopped because the task left In review."])

      yield* B.updateGraph(w.id, B.g([B.col("ci", "in_review", { prompt: "Check the CI." })]))
      yield* B.moveTo("in_review")
      assert.strictEqual((yield* B.latest(w)).state, "running")
      yield* B.agentFinishes()
      eq(
        [(yield* B.task()).status, (yield* B.latest(w)).state, (yield* B.sent()).filter((m) => m.startsWith("Check the CI.")).length],
        ["in_review", "done", 1],
      )
    }),
  )

  wf(
    "an edge into In progress gives the agent the column's prompt, and a blank In progress gives the start prompt",
    Effect.gen(function* () {
      yield* B.workable({ task: { session_id: "sess" } })
      const w = yield* B.make(
        B.g(
          [B.col("review", "in_review"), B.cond("has_pr", "has_pr"), B.col("work", "in_progress", { prompt: "Open a PR for {{task.key}} after all." })],
          "review:done->has_pr, has_pr:no->work",
        ),
      )
      const run = yield* (yield* B.engine).run(w.id, B.TASK)
      eq([run.state, run.nodes["work"]?.state, run.rounds], ["done", "done", { work: 1 }])
      assert.isTrue((yield* B.lastSent()).startsWith("Open a PR for X-1 after all."))
      yield* B.settle
      const t = yield* B.task()
      assert.strictEqual(t.status, "needs_attention")
      assert.isTrue((t.attention_reason ?? "").startsWith("Run failed"), t.attention_reason ?? "")

      yield* B.setProject({ start_prompt: "Read the CONTRIBUTING file first." })
      yield* (yield* Workflows).delete(w.id)
      const w2 = yield* B.make(workLoop())
      yield* B.setTask(B.TASK, { status: "todo", attention_reason: null })
      yield* B.moveTo("in_review")
      const r2 = yield* B.latest(w2)
      eq([r2.state, r2.nodes["work"]?.state, r2.rounds], ["done", "done", { work: 1 }])
      const msg = yield* B.lastSent()
      assert.isTrue(msg.startsWith("Read the CONTRIBUTING file first.\n\nWhen you're done"), msg)
      assert.include(msg, "moves the task to In review")
    }),
  )

  wf(
    "a column with nothing after it runs nothing, and tabs keep each step's last output",
    Effect.gen(function* () {
      yield* B.workable()
      const w = yield* B.make(
        B.g(
          [B.col("review", "in_review"), B.agt("reviewer", "Reviewer", { output: "verdict", tab: "Review" }), B.col("attention", "needs_attention")],
          "review:done->reviewer, reviewer:failed->attention",
        ),
      )
      yield* B.moveTo("needs_attention")
      eq(yield* B.runsOf(w), [])
      const reviewed = yield* B.runByHand(
        w,
        { review: { state: "done", port: "done", start: true }, reviewer: { state: "done", port: "pass", text: "Looks good." } },
        { state: "done", created_at: Timestamp.make("2026-11-07T00:00:01.000Z") },
      )
      const skipped = yield* B.runByHand(
        w,
        { review: { state: "done", port: "done", start: true }, reviewer: { state: "skipped" } },
        { state: "done", created_at: Timestamp.make("2026-11-07T00:00:02.000Z") },
      )
      const e = yield* B.engine
      eq([(yield* e.latestRuns(B.TASK)).map((r) => r.id), (yield* e.runsOfTask(B.TASK)).runs.map((r) => r.id)], [[skipped.id], [skipped.id, reviewed.id]])
    }),
  )

  wf(
    "rounds of review and fixes through In progress end once they're used up",
    Effect.gen(function* () {
      yield* B.workable({ status: "todo", task: { session_id: "sess" } })
      const w = yield* B.make(
        B.g(
          [
            B.col("work", "in_progress"),
            B.col("review", "in_review"),
            B.cond("changed", "changed"),
            B.cond("has_pr", "has_pr"),
            { id: "fix", kind: "send_to_task", message: "Open its pull request.", max_rounds: 1 },
          ],
          "work:done->review, review:done->changed, changed:yes->has_pr, has_pr:no->fix",
        ),
      )
      yield* B.moveTo("in_review")
      const r1 = yield* B.latest(w)
      eq([r1.nodes["fix"]?.port, r1.rounds], ["sent", { fix: 1 }])
      yield* B.agentFinishes()
      const runs = yield* B.runsOf(w)
      const [r3, r2] = runs
      eq([r2?.source, r2?.state, r2?.nodes["fix"]?.state, r2?.rounds], ["finished", "done", "skipped", { fix: 1 }])
      eq([r3?.source, r3?.nodes["changed"]?.port, r3?.nodes["fix"]?.port, runs.length], ["status", "yes", "exhausted", 3])
      const t = yield* B.task()
      assert.strictEqual(t.status, "needs_attention")
      assert.include(t.attention_reason ?? "", "is out of rounds")
    }),
  )

  wf(
    "finish_work is asked of the runs that are told about it, and a merge pushes its own work",
    Effect.gen(function* () {
      yield* B.workable({ status: "in_progress", task: { task_type: "scratch" } })
      const w = yield* B.make(
        B.g(
          [
            B.col("work", "in_progress", { done_when: "finish" }),
            { id: "pr", kind: "open_pr" },
            B.trig("start", "manual"),
            { id: "fix", kind: "send_to_task", message: "Fix the thing again.", max_rounds: 2 },
          ],
          "work:done->pr, start:out->fix",
        ),
      )
      yield* B.agentFinishes()
      const t = yield* B.task()
      assert.strictEqual(t.status, "needs_attention")
      assert.isTrue((t.attention_reason ?? "").startsWith('The workflow "Review" failed at Open a pull request'), t.attention_reason ?? "")
      yield* B.setTask(B.TASK, { task_type: null, session_id: "sess", status: "in_review", attention_reason: null })
      yield* (yield* B.engine).run(w.id, B.TASK)
      const message = yield* B.lastSent()
      assert.isTrue(message.startsWith("Fix the thing again.\n\nWhen the work you were asked for here is complete, call `finish_work`"), message)
      assert.include(message, "The board then pushes your branch and opens its pull request")
      yield* B.settle
      const facts = (yield* B.engine).facts
      assert.isTrue(yield* facts.boardOpensPr(yield* B.task()))
      yield* B.setTask(B.TASK, { merging: true })
      assert.isFalse(yield* facts.boardOpensPr(yield* B.task()))
      yield* B.setTask(B.TASK, { merging: false, remerge: true })
      assert.isFalse(yield* facts.boardOpensPr(yield* B.task()))
    }),
  )

  wf(
    "a line back into In progress ends in Needs attention once its rounds are used up",
    Effect.gen(function* () {
      yield* B.workable({ status: "todo", task: { session_id: "sess" } })
      const w = yield* B.make(workLoop({ prompt: "Work on {{task.key}}." }))
      yield* B.moveTo("in_review")
      let run = yield* B.latest(w)
      for (let round = 1; round <= COLUMN_ROUNDS; round++) {
        eq([run.source, run.nodes["work"]?.state, run.rounds], ["status", "done", { work: round }], `round ${round}`)
        assert.isTrue((yield* B.lastSent()).startsWith("Work on X-1."))
        yield* B.agentFinishes()
        run = yield* B.latest(w)
      }
      const t = yield* B.task()
      eq([run.nodes["work"]?.state, t.status, (yield* B.runsOf(w)).length], ["failed", "needs_attention", 2 * COLUMN_ROUNDS + 1])
      assert.include(t.attention_reason ?? "", `gave the agent its work ${COLUMN_ROUNDS} times in a row`)
      yield* B.setTask(B.TASK, { pr_url: "https://github.com/o/r/pull/1" })
      yield* B.moveTo("in_review")
      run = yield* B.latest(w)
      eq([run.nodes["c"]?.port, run.rounds], ["yes", {}])
    }),
  )
})
