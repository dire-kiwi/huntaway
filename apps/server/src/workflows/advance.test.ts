import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import type { WorkflowNodeRun } from "@huntaway/contracts"
import { MAX_CHAIN } from "./engine/start.ts"
import { plan, runNode, withNode } from "./graph.ts"
import type { RunState } from "./graph.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const wf = <A, E>(name: string, body: Effect.Effect<A, E, B.BoardR>) => it.effect(name, () => B.onBoard(body))

describe("advancing a run", () => {
  it.effect("a node runs when its inputs are taken, and is skipped otherwise", () =>
    Effect.gen(function* () {
      const parsed = yield* B.graphOf(
        B.g(
          [
            B.trig("t", "manual"),
            B.agt("a", "A", { output: "verdict" }),
            B.agt("b", "B", { output: "verdict" }),
            { id: "any", kind: "send_to_task" },
            B.agt("all", "Summary", { join: "all" }),
            B.setSt("after", "todo"),
          ],
          "t:out->a, t:out->b, a:issues->any, b:issues->any, a:pass->all, b:pass->all, all:done->after",
        ),
      )
      let run: Pick<RunState, "nodes" | "graph"> = { graph: parsed, nodes: { t: { state: "done", port: "out" } } }
      const step = () => {
        const planned = plan(run, B.AT)
        run = planned.run
        return planned.ready
      }
      const end = (id: string, port: string) => {
        run = withNode(run, id, (r): WorkflowNodeRun => ({ ...r, state: "done", port }))
      }
      eq([step().toSorted(), step()], [["a", "b"], []])
      end("a", "pass")
      eq(step(), [])
      end("b", "issues")
      eq([step(), runNode(run, "all").state, runNode(run, "after").state], [["any"], "skipped", "skipped"])
    }),
  )

  wf(
    "the agent working again stops the run and its steps",
    Effect.gen(function* () {
      yield* B.workable()
      const [w, thread, e] = [yield* B.make(B.REVIEW), yield* B.stepThread("rv"), yield* B.engine]
      const agent = yield* B.stepAgent(thread)
      const run = yield* B.runByHand(w, {
        start: { state: "done", port: "done", start: true },
        changed: { state: "done", port: "yes" },
        review: { state: "running", thread_id: thread, after_run: "" },
      })
      yield* e.supersede(B.TASK)
      yield* B.settle
      let stopped = yield* B.latest(w)
      eq(
        [stopped.id, stopped.state, stopped.nodes["review"]?.state, stopped.nodes["fix"]?.state, stopped.nodes["summary"]?.state],
        [run.id, "stopped", "stopped", "skipped", "skipped"],
      )
      assert.strictEqual((yield* Effect.flip(e.submit(yield* B.task(thread), agent.run.id, { verdict: "pass", serious_issues: [] })))._tag, "WorkflowRefused")
      yield* B.ends(agent)
      stopped = yield* B.latest(w)
      eq([stopped.state, stopped.nodes["review"]?.state], ["stopped", "stopped"])

      yield* B.setTask(B.TASK, { status: "todo" })
      yield* B.moveTo("in_review")
      const again = yield* B.latest(w)
      assert.notStrictEqual(again.id, run.id)
      eq([again.nodes["changed"]?.port, again.nodes["review"]?.state], ["yes", "failed"])

      yield* B.runByHand(w, { start: { state: "done", port: "done", start: true }, changed: { state: "done", port: "yes" }, review: { state: "running" } })
      eq([yield* e.stopTask(B.TASK), yield* e.stopTask(B.TASK), (yield* B.latest(w)).state], [{ stopped: true }, { stopped: false }, "stopped"])
    }),
  )

  wf(
    "a restart fails interrupted board steps and unstarted agent steps, leaving running ones; wire omits task_run",
    Effect.gen(function* () {
      yield* B.workable()
      const e = yield* B.engine
      const wMove = yield* B.make(
        B.g([B.trig("t", "manual"), B.setSt("m", "todo"), B.setSt("after", "backlog"), B.setSt("if_failed", "needs_attention")], "t:out->m, m:out->after"),
      )
      yield* B.runByHand(wMove, { t: { state: "done", port: "out", start: true }, m: { state: "running" } })
      yield* e.resume
      yield* B.settle
      const done = yield* B.latest(wMove)
      eq(
        [done.state, done.nodes["m"]?.state, done.nodes["m"]?.port, done.nodes["after"]?.state, done.nodes["if_failed"]?.state, (yield* B.task()).status],
        ["done", "failed", "failed", "skipped", "skipped", "in_review"],
      )
      assert.match(done.nodes["m"]?.text ?? "", /Interrupted/)

      const wire = yield* e.run(wMove.id, B.TASK)
      eq([wire.workflow_name, wire.rounds, "task_run" in wire], ["Review", {}, false])
      yield* B.settle

      const wAgents = yield* B.make(
        B.g(
          [B.trig("t", "manual"), B.agt("a", "A", { output: "text" }), B.agt("b", "B", { output: "text" }), B.agt("c", "C", { output: "text" })],
          "t:out->a, t:out->b, t:out->c",
        ),
        "Agents",
      )
      const [working, idle] = [yield* B.stepThread("working", "C (Review) of X-1"), yield* B.stepThread("idle", "B (Review) of X-1")]
      const agent = yield* B.stepAgent(working)
      yield* B.runByHand(wAgents, {
        t: { state: "done", port: "out", start: true },
        a: { state: "running" },
        b: { state: "running", thread_id: idle, after_run: "" },
        c: { state: "running", thread_id: working, after_run: "" },
      })
      yield* e.resume
      yield* B.settle
      let r = yield* B.latest(wAgents)
      eq([r.state, r.nodes["a"]?.state, r.nodes["b"]?.state, r.nodes["c"]?.state], ["running", "failed", "failed", "running"])
      assert.match(r.nodes["a"]?.text ?? "", /Interrupted/)
      yield* (yield* SqlClient.SqlClient)`UPDATE runs SET status = 'exited' WHERE id = ${agent.run.id}`.pipe(Effect.orDie)
      yield* e.resume
      yield* B.settle
      r = yield* B.latest(wAgents)
      eq([r.state, r.nodes["c"]?.state], ["done", "failed"])
    }),
  )

  wf(
    "a workflow that moves a task from column to column and back stops after a few runs in a row",
    Effect.gen(function* () {
      yield* B.workable({ status: "backlog" })
      const w = yield* B.make(B.g([B.col("review", "in_review"), B.col("todo", "todo")], "review:done->todo, todo:done->review"))
      const warned = Effect.map(B.notices(), (all) => all.filter((n) => /moved the task \d+ times in a row/.test(n)).length)
      yield* B.moveTo("in_review")
      eq([yield* warned, (yield* B.runsOf(w)).length, (yield* B.latest(w)).state], [1, MAX_CHAIN, "done"])
      yield* B.moveTo((yield* B.task()).status === "todo" ? "in_review" : "todo")
      eq([(yield* B.runsOf(w)).length, yield* warned], [2 * MAX_CHAIN, 2])
    }),
  )
})
