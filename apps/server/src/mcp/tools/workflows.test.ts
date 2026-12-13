import { describe, it } from "@effect/vitest"
import { Effect, Fiber, Result } from "effect"
import type { Layer, Scope } from "effect"
import { TestMcp } from "@huntaway/testing"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { readGraph } from "../../workflows/read.ts"
import { Workflows } from "../../workflows/Workflows.ts"
import { answered, asked, input, pendingApprovals } from "./tests/approvals.ts"
import { agentOn, at, boardSetup, bound, call, deep, eq, err, grant, inc, nth, ok, pick, profile, project, str, task } from "./tests/board.ts"

const MOVE_GRAPH = {
  nodes: [
    { id: "t", kind: "trigger", on: "manual" },
    { id: "m", kind: "set_status", status: "backlog" },
  ],
  edges: [{ from: "t", port: "out", to: "m" }],
}
const graphOf = (g: unknown) => {
  const read = readGraph(g)
  return Result.isSuccess(read) ? Effect.succeed(read.success) : Effect.die(read.failure)
}
type McpEnv = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
type BoardCtx = Effect.Success<ReturnType<typeof boardSetup>>
const testBoard = <E>(name: string, fn: (ctx: BoardCtx) => Effect.Effect<void, E, McpEnv>) =>
  it.effect(name, () => Effect.flatMap(boardSetup(), fn).pipe(Effect.provide(TestMcp())))

describe("workflow tools", () => {
  testBoard(
    "the assistant creates, changes, runs and deletes workflows once the user approves; regular tasks are refused",
    Effect.fnUntraced(function* ({ proj: kiw, me, m }) {
      const worker = bound(yield* agentOn(yield* task(kiw, "Caller")))
      const workflows = yield* Workflows
      const own = Effect.map(workflows.list(kiw.id), (all) => all.length)
      const args = { project_id: "KIW", name: "Park", graph: MOVE_GRAPH, reason: "Park tasks" }

      for (const [tool, a] of [
        ["list_workflows", { project_id: "KIW" }],
        ["create_workflow", args],
      ] as const) {
        inc(yield* worker.err(tool, a), "only available to the profile's assistant")
      }
      eq(yield* pendingApprovals, 0)

      let { result, approval } = yield* answered(me, "create_workflow", args, "c1", false)
      inc(err(result), `didn't approve creating the workflow "Park", so nothing was created`)
      eq(yield* own, 0)
      const shown = input(approval)
      const nodes = at(shown, "workflow", "graph", "nodes")
      deep(
        [approval.kind, approval.tool_name, ...pick(shown, "op", "reason", "workflow.name"), Array.isArray(nodes) ? nodes.length : null],
        ["workflow", "create_workflow", "create", "Park tasks", "Park", 2],
      )
      eq((yield* (yield* TaskRepo).get(me.run.task_id))?.attention_reason, "Approve a workflow?")

      const bad = { nodes: MOVE_GRAPH.nodes, edges: [...MOVE_GRAPH.edges, { from: "t", port: "nope", to: "m" }] }
      inc(yield* m.err("create_workflow", { project_id: "KIW", name: "Bad", graph: bad }, "c2"), "has no port nope")
      eq(yield* pendingApprovals, 0)

      ;({ result } = yield* answered(me, "create_workflow", args, "c3", true))
      const made = ok(result)
      deep([...pick(made, "name", "enabled"), yield* own], ["Park", true, 1])
      const listed = yield* m.ok("list_workflows", { project_id: "KIW" }, "c4")
      deep([at(listed, "project", "key"), at(nth(listed["workflows"]), "id")], ["KIW", made["id"]])
      const id = str(made, "id")

      const off = yield* m.ok("update_workflow", { project_id: "KIW", workflow_id: "park", enabled: false, name: "Parking" }, "c5")
      deep([...pick(off, "enabled", "name"), yield* pendingApprovals], [false, "Parking", 0])
      inc(yield* m.err("update_workflow", { workflow_id: id, enabled: false }, "c6"), "nothing to change")
      ;({ result, approval } = yield* answered(me, "update_workflow", { workflow_id: id, enabled: true }, "c7", false))
      inc(err(result), `didn't approve changing the workflow "Parking"`)
      deep([at(input(approval), "changes"), (yield* workflows.get(id)).enabled], [["enabled"], false])

      const target = yield* task(kiw, "Target")
      const run = yield* m.ok("run_workflow", { project_id: "KIW", workflow_id: "Parking", task_id: target.key }, "c8")
      deep([...pick(run, "state", "workflow_name", "source"), (yield* (yield* TaskRepo).get(target.id))?.status], ["done", "Parking", "manual", "backlog"])
      deep((yield* m.ok("get_task", { task_id: target.key }, "c9"))["workflows"], [
        { workflow: "Parking", state: "done", started_at: run["created_at"], steps: [] },
      ])

      const change = yield* Effect.forkChild(call(me, "update_workflow", { workflow_id: id, graph: { nodes: [MOVE_GRAPH.nodes[0]], edges: [] } }, "c10"))
      yield* asked("c10")
      yield* workflows.delete(id)
      inc(err(yield* Fiber.join(change)), "was deleted meanwhile")
      eq(yield* pendingApprovals, 0)

      const again = yield* workflows.create({ project_id: kiw.id, name: "Park", graph: yield* graphOf(MOVE_GRAPH) })
      ;({ result, approval } = yield* answered(me, "delete_workflow", { workflow_id: again.id, reason: "Not needed" }, "c11", true))
      deep([ok(result)["deleted"], ...pick(input(approval), "op", "reason"), yield* own], [true, "delete", "Not needed", 0])
    }),
  )

  testBoard(
    "the assistant only reaches workflows on boards it can use",
    Effect.fnUntraced(function* ({ proj: kiw, m }) {
      const work = yield* profile("work")
      const sec = yield* project(work, "secret", "SEC")
      const workflows = yield* Workflows
      const graph = yield* graphOf(MOVE_GRAPH)
      const theirs = yield* workflows.create({ project_id: sec.id, name: "Park", graph })
      const hidden = yield* task(sec, "Hidden")

      for (const [tool, args, what] of [
        ["list_workflows", { project_id: "SEC" }, "project SEC"],
        ["create_workflow", { project_id: "SEC", name: "x", graph: MOVE_GRAPH }, "project SEC"],
        ["update_workflow", { workflow_id: theirs.id, enabled: false }, `workflow ${theirs.id}`],
        ["delete_workflow", { workflow_id: theirs.id }, `workflow ${theirs.id}`],
        ["run_workflow", { workflow_id: theirs.id, task_id: hidden.id }, `workflow ${theirs.id}`],
      ] as const) {
        eq(yield* m.err(tool, args), `not found: ${what}`, tool)
      }
      deep([(yield* workflows.get(theirs.id)).enabled, (yield* (yield* TaskRepo).get(hidden.id))?.status], [true, "todo"])

      const ours = yield* workflows.create({ project_id: kiw.id, name: "Mine", graph })
      yield* grant(work, ["personal"])
      inc(yield* m.err("run_workflow", { workflow_id: ours.id, task_id: hidden.id }), "isn't in KIW")
    }),
  )
})
