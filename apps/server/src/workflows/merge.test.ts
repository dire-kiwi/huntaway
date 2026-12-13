import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import { Merges } from "../merge/Merges.ts"
import { Actor } from "../platform/Changes.ts"
import { toJson } from "../platform/columns.ts"
import { isMerged } from "../tasks/checks.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Workflows } from "./Workflows.ts"
import * as B from "./tests/board.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const wf = <A, E>(name: string, body: Effect.Effect<A, E, B.BoardR>) => it.effect(name, () => B.onBoard(body))

const mergeEnds = (said: boolean, id: TaskId = B.TASK) =>
  Effect.gen(function* () {
    yield* B.setTask(id, { status: "ready_for_merge", merging: true, running: true })
    const agent = yield* fakeAgent({ task: id, kind: "prompt" })
    if (said) yield* (yield* SqlClient.SqlClient)`UPDATE runs SET finished = 1 WHERE id = ${agent.run.id}`.pipe(Effect.orDie)
    yield* B.ends(agent)
  })

const toDone = B.g([B.col("merge", "ready_for_merge"), B.col("done", "done")], "merge:done->done")
const fourColumns = (edges: string) =>
  B.g([B.col("review", "in_review"), B.col("merge", "ready_for_merge"), B.cond("c", "has_pr"), B.col("done", "done")], edges)

describe("merges in a workflow", () => {
  wf(
    "a merge goes on from Ready for merge",
    Effect.gen(function* () {
      yield* B.workable()
      const w = yield* B.make(B.g([B.col("merge", "ready_for_merge"), B.cond("c", "has_pr")], "merge:done->c"))
      const tasks = yield* Tasks
      yield* tasks.update(B.TASK, { status: "done", resolution: "wont_fix" }, Actor.user)
      yield* B.settle
      eq(yield* B.runsOf(w), [])
      yield* tasks.update(B.TASK, { status: "in_review" }, Actor.user)
      yield* tasks.update(B.TASK, { status: "done", resolution: "done" }, Actor.user)
      yield* B.settle
      const run = yield* B.latest(w)
      eq([run.source, run.state, run.nodes["c"]?.port], ["merged", "done", "no"])
    }),
  )

  wf(
    "a merge the agent says is done is moved to Done by the workflow",
    Effect.gen(function* () {
      yield* B.workable()
      const [workflows, facts] = [yield* Workflows, (yield* B.engine).facts]
      for (const edges of ["review:done->done", "review:done->c, c:yes->done", "review:done->c, merge:done->c, c:no->done"]) {
        const refused = yield* Effect.flip(
          workflows.create({ project_id: B.PROJECT, name: "Review", graph: yield* B.graphOf(fourColumns(edges)), enabled: true }),
        )
        assert.include(refused._tag === "Invalid" ? refused.reason : refused._tag, "only Ready for merge's done")
      }
      const w = yield* B.make(fourColumns("merge:done->c"))
      assert.isNull(yield* facts.mergeFinish(yield* B.task()))
      yield* B.updateGraph(w.id, fourColumns("merge:done->c, c:no->done"))
      const finish = (yield* facts.mergeFinish(yield* B.task())) ?? ""
      assert.isTrue(
        finish.startsWith("Once it is merged, call `finish_work`, then end your turn with a summary of what you did: the board then moves the task to Done."),
        finish,
      )

      yield* mergeEnds(true)
      let t = yield* B.task()
      eq([t.status, t.merging, isMerged(t), (yield* B.runsOf(w)).filter((r) => r.source === "merged").map((r) => r.state)], ["done", false, true, ["done"]])
      yield* mergeEnds(false)
      t = yield* B.task()
      eq([t.status, t.attention_reason], ["needs_attention", "The agent finished without saying the task is merged (with finish_work)"])

      yield* B.setTask(B.TASK, { status: "ready_for_merge", merging: true, attention_reason: null })
      const byHand = yield* (yield* B.engine).run(w.id, B.TASK)
      yield* B.settle
      const ran = yield* B.latest(w)
      t = yield* B.task()
      eq(
        [ran.id, ran.nodes["done"]?.state, ran.nodes["done"]?.text, t.status, t.merging],
        [byHand.id, "failed", "only the run after a merge can move the task to Done", "ready_for_merge", true],
      )

      yield* workflows.update(w.id, { enabled: false })
      yield* mergeEnds(true)
      assert.strictEqual((yield* B.task()).attention_reason, "The agent finished without marking the task merged")
    }),
  )

  wf(
    "a merge its workflow moves to Done holds the slot until it does",
    Effect.gen(function* () {
      const dir = yield* B.workable()
      yield* B.make(toDone)
      const b = TaskId.make("t2")
      const sql = yield* SqlClient.SqlClient
      const b1 = {
        id: b,
        profile_id: "p",
        project_id: B.PROJECT,
        number: 2,
        title: "Stacked on it",
        description: "",
        status: "ready_for_merge",
        use_worktree: 1,
      }
      const b2 = {
        worktree_state: "ready",
        worktree_path: dir,
        branch: "ia/x-2",
        base_branch: "ia/x-1",
        start_from: yield* toJson({ type: "task", task_id: B.TASK }),
      }
      yield* sql`INSERT INTO tasks ${sql.insert({ ...b1, ...b2, merging: 1, position: 1e9, last_activity_at: B.AT, created_at: B.AT, updated_at: B.AT })}`.pipe(
        Effect.orDie,
      )
      yield* mergeEnds(true)
      assert.strictEqual((yield* B.task()).status, "done")
      const asked = yield* B.sent(b)
      assert.strictEqual(asked.length, 1, asked.join("\n---\n"))
      assert.include(asked[0] ?? "", "which is merged already, so merge it into `main`")
      assert.notInclude(asked[0] ?? "", "isn't merged yet")
    }),
  )

  wf(
    "a task made in Ready for merge doesn't hold the merge slot, and handed merges resume on restart",
    Effect.gen(function* () {
      yield* B.workable()
      const a = yield* (yield* Tasks).create({ project_id: B.PROJECT, title: "Made there", status: "ready_for_merge" }, Actor.user)
      eq([a.status, a.merging], ["ready_for_merge", false])
      yield* B.setTask(B.TASK, { status: "ready_for_merge", merging: true })
      yield* (yield* Merges).reconcileLane(B.PROJECT)
      yield* B.settle
      assert.isTrue(((yield* B.sent())[0] ?? "").startsWith('The user moved this task to "Ready for merge"'))

      const [w, sql, eng] = [yield* B.make(toDone), yield* SqlClient.SqlClient, yield* B.engine]
      const handed = Effect.gen(function* () {
        const agent = yield* fakeAgent({ task: B.TASK, kind: "prompt" })
        yield* sql`UPDATE runs SET status = 'exited', finished = 1 WHERE id = ${agent.run.id}`.pipe(Effect.orDie)
        yield* B.setTask(B.TASK, { status: "ready_for_merge", merging: false, running: false, attention_reason: null })
      })
      yield* handed
      yield* eng.resume
      yield* B.settle
      let t = yield* B.task()
      eq([t.status, isMerged(t)], ["done", true])
      yield* (yield* Workflows).delete(w.id)
      yield* handed
      yield* eng.resume
      yield* B.settle
      t = yield* B.task()
      eq([t.status, t.attention_reason], ["needs_attention", "The agent said the task is merged, but no workflow that's on moves it to Done now"])
    }),
  )
})
