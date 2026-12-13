import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import type { TaskId, WorkflowNodeRun, WorkflowRun } from "@huntaway/contracts"
import { git } from "@huntaway/testing"
import { ReviewRepo } from "../review/ReviewRepo.ts"
import { upstream } from "./graph.ts"
import type { RunState } from "./graph.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const wf = <A, E>(name: string, body: Effect.Effect<A, E, B.BoardR>) => it.effect(name, () => B.onBoard(body))
const keeping = (keep: boolean) => B.g([B.trig("t", "manual"), B.agt("review", "Reviewer", { output: "text", keep_conversation: keep })], "t:out->review")
const threadOf = (run: Pick<WorkflowRun | RunState, "nodes">, id: string): TaskId => run.nodes[id]?.thread_id ?? assert.fail(`${id} has no thread`)
const running = (thread: TaskId): WorkflowNodeRun => ({ state: "running", thread_id: thread, after_run: "" })
const intoReview = Effect.andThen(B.setTask(B.TASK, { status: "todo", running: false }), B.moveTo("in_review"))

describe("agent steps", () => {
  wf(
    "a review workflow sends its issues, then summarises once it passes",
    Effect.gen(function* () {
      const dir = yield* B.workable()
      const [w, eng, head] = [yield* B.make(B.REVIEW), yield* B.engine, yield* git(dir, ["rev-parse", "HEAD"])]
      const byHand = (nodes: Readonly<Record<string, WorkflowNodeRun>>, over: Partial<RunState> = {}) =>
        Effect.flatMap(ReviewRepo, (r) =>
          Effect.flatMap(r.latestRun(B.TASK), (taskRun) =>
            B.runByHand(
              w,
              { start: { state: "done", port: "done", start: true }, changed: { state: "done", port: "yes" }, ...nodes },
              { source: "status", head, task_run: taskRun, ...over },
            ),
          ),
        )
      const reviews = (thread: TaskId, verdict: "pass" | "needs_fixes", summary: string | undefined, issues: ReadonlyArray<string>) =>
        Effect.gen(function* () {
          const agent = yield* B.stepAgent(thread)
          yield* eng.submit(yield* B.task(thread), agent.run.id, { verdict, summary, serious_issues: issues })
          yield* B.ends(agent)
        })

      let run: WorkflowRun = yield* eng.run(w.id, B.TASK)
      eq([run.nodes["changed"]?.port, run.nodes["review"]?.state], ["yes", "running"])
      const reviewer = threadOf(run, "review")
      const thread = yield* B.task(reviewer)
      eq([thread.kind, thread.task_type, thread.parent_id], ["review", "workflow", B.TASK])
      let asked = yield* B.lastSent(reviewer)
      assert.isTrue(asked.includes('You are "Reviewer", a step of the workflow "Review", for task X-1') && asked.includes("call `submit_review` once"), asked)
      yield* B.settle
      assert.strictEqual((yield* B.latest(w)).nodes["review"]?.state, "failed")

      const first = yield* byHand({ review: running(reviewer) })
      yield* reviews(reviewer, "needs_fixes", "One bug.", ["the bug"])
      let done = yield* B.latest(w)
      eq([done.id, done.state, done.nodes["fix"]?.port, done.nodes["summary"]?.state, done.rounds["fix"]], [first.id, "done", "sent", "skipped", 1])
      const fixes = yield* B.lastSent(B.TASK)
      assert.isTrue(fixes.includes('The workflow "Review" found a serious issue') && fixes.includes("1. the bug"), fixes)

      yield* intoReview
      done = yield* B.latest(w)
      eq([done.source, done.nodes["changed"]?.port, threadOf(done, "review")], ["status", "yes", reviewer])
      assert.include(yield* B.lastSent(reviewer), "Check that they're fixed:\n\n- the bug")
      yield* byHand({ review: running(reviewer) }, { rounds: { fix: 1 } })
      yield* reviews(reviewer, "needs_fixes", undefined, ["the bug"])
      const t = yield* B.task()
      eq([(yield* B.latest(w)).nodes["fix"]?.port, t.status], ["exhausted", "needs_attention"])
      assert.include(t.attention_reason ?? "", "after a round of fixes")

      yield* B.setTask(B.TASK, { status: "in_review" })
      run = yield* eng.run(w.id, B.TASK)
      eq(run.rounds, {})
      yield* B.settle
      yield* byHand({ review: running(reviewer) }, { source: "manual" })
      yield* reviews(reviewer, "pass", "Good.", [])
      const summarizer = threadOf(yield* B.latest(w), "summary")
      asked = yield* B.lastSent(summarizer)
      assert.isTrue(
        asked.includes("Summarise X-1.") && asked.includes('The step "Reviewer" before you said:\n\n> Good.') && !asked.includes("submit_review"),
        asked,
      )

      yield* byHand({ review: { state: "done", port: "pass", verdict: "pass", text: "Good." }, summary: running(summarizer) })
      const writer = yield* B.stepAgent(summarizer)
      const refused = yield* Effect.flip(eng.submit(yield* B.task(summarizer), writer.run.id, { verdict: "pass", serious_issues: [] }))
      assert.include(refused.reason, "reports with its last message")
      yield* B.ends(writer, "It fixes the thing.")
      done = yield* B.latest(w)
      eq([done.state, done.nodes["summary"]?.text, done.nodes["review"]?.text, done.nodes["fix"]?.state], ["done", "It fixes the thing.", "Good.", "skipped"])

      yield* intoReview
      done = yield* B.latest(w)
      eq([done.state, done.nodes["changed"]?.port, done.nodes["review"]?.state], ["done", "no", "skipped"])
    }),
  )

  wf(
    "an agent step gets only the output of the steps before it",
    Effect.gen(function* () {
      const parsed = B.readGraphSync(
        B.g(
          [B.trig("t", "manual"), B.agt("a", "A"), B.agt("side", "Aside"), B.cond("c", "has_pr"), B.agt("b", "B")],
          "t:out->a, t:out->side, a:done->c, c:no->b",
        ),
      )
      eq(
        upstream(parsed, "b").map((n) => n.id),
        ["a"],
      )

      yield* B.workable()
      const w = yield* B.make(
        B.g(
          [
            B.trig("t", "manual"),
            B.agt("summary", "Summary", { prompt: "Summarise it." }),
            B.agt("post", "Post", { prompt: "Turn it into a post.", skills: ["tldr"], input_only: true, disabled_mcp_servers: ["docs"] }),
          ],
          "t:out->summary, summary:done->post",
        ),
      )
      const summary = threadOf(yield* (yield* B.engine).run(w.id, B.TASK), "summary")
      assert.include(yield* B.lastSent(summary), "checked out in your working directory")
      yield* B.settle
      yield* B.runByHand(w, { t: { state: "done", port: "out", start: true }, summary: running(summary) })
      yield* B.ends(yield* B.stepAgent(summary), "It fixes the thing.")
      const post = threadOf(yield* B.latest(w), "post")
      const asked = yield* B.lastSent(post)
      assert.include(asked, 'The step "Summary" before you said:\n\n> It fixes the thing.')
      assert.isTrue(asked.includes("Turn it into a post.") && asked.includes("`/tldr`"), asked)
      assert.isTrue(!asked.includes("checked out in your working directory") && !asked.includes("Make it work."))
      const sql = yield* SqlClient.SqlClient
      const off = (thread: TaskId) =>
        Effect.map(
          sql<{ readonly disabled_mcp_servers: string }>`SELECT disabled_mcp_servers FROM thread_tools WHERE task_id = ${thread}`.pipe(Effect.orDie),
          (r) => r[0]?.disabled_mcp_servers ?? "[]",
        )
      eq([yield* off(post), yield* off(summary)], ['["docs"]', "[]"])
    }),
  )

  wf(
    "an agent step can keep its conversation from one run to the next",
    Effect.gen(function* () {
      yield* B.workable()
      const [w, eng] = [yield* B.make(keeping(true)), yield* B.engine]
      const step = w.graph.nodes[1]
      assert.isTrue(step?.kind === "agent" && step.keep_conversation === true)
      const thread = threadOf(yield* eng.run(w.id, B.TASK), "review")
      assert.notInclude(yield* B.lastSent(thread), "goes on from your conversation")
      yield* B.settle
      yield* B.setTask(thread, { session_id: "s1" })
      yield* B.runByHand(w, { t: { state: "done", port: "out", start: true }, review: running(thread) })
      yield* B.ends(yield* B.stepAgent(thread), "Looks fine.")
      assert.strictEqual((yield* B.latest(w)).nodes["review"]?.text, "Looks fine.")
      eq([threadOf(yield* eng.run(w.id, B.TASK), "review"), (yield* B.task(thread)).session_id], [thread, "s1"])
      assert.include(yield* B.lastSent(thread), "This goes on from your conversation the last time this step ran")
      yield* B.settle
      yield* B.updateGraph(w.id, keeping(false))
      eq([threadOf(yield* eng.run(w.id, B.TASK), "review"), (yield* B.task(thread)).session_id], [thread, null])
      assert.notInclude(yield* B.lastSent(thread), "goes on from your conversation")
    }),
  )
})
