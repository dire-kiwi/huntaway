import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import { CallId } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { fakeAgent, TestMcp, TestMcpOver } from "@huntaway/testing"
import { nowTimestamp } from "../../platform/columns.ts"
import type { Run } from "../../runs/Run.ts"
import { RunInput } from "../../runs/RunInput.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { Runs } from "../../runs/Runs.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { ToolCalls } from "../ToolCalls.ts"
import { MAX_HOPS } from "./common.ts"
import { agentOn, deep, eq, err, idOf, ok, profile, project, task } from "./tests/board.ts"

const latest = (id: TaskId) =>
  Effect.gen(function* () {
    yield* (yield* Runs).launched(id)
    const run = yield* (yield* RunRepo).latest(id)
    return Option.isSome(run) ? run.value : assert.fail("no run")
  })
const onlySteer = (id: TaskId, run: Run) =>
  Effect.flatMap(TaskRepo, (repo) => repo.steers(id, run.id)).pipe(
    Effect.map((rows) => (rows.length === 1 && rows[0] !== undefined ? rows[0] : assert.fail(`${rows.length} steers`))),
  )
const callAs = (run: Run, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    return yield* (yield* ToolCalls).call({ call_id: id, run: run.id, server: "huntaway", tool, args })
  })
const sendAndEnd = (run: Run, to: string) =>
  Effect.gen(function* () {
    const sent = yield* callAs(run, "send_to_task", { task_id: to, message: `from ${run.task_id}` })
    yield* (yield* RunRepo).end(run.id, yield* nowTimestamp)
    return sent
  })
const twoTasks = Effect.gen(function* () {
  const kiw = yield* project(yield* profile("personal"), "kiwicd", "KIW")
  const [a, b] = [yield* task(kiw, "A"), yield* task(kiw, "B")]
  return { a, b, first: (yield* agentOn(a)).run }
})

describe("hops between agents", () => {
  it.effect("a chain A→B→A→B hits MAX_HOPS, user resets the count, and create_task counts as a hop", () =>
    Effect.gen(function* () {
      const { a, b, first } = yield* twoTasks
      eq(first.hops, 0)
      const child = ok(yield* callAs(first, "create_task", { title: "Child" }))
      eq((yield* latest(idOf(child))).hops, 1)

      ok(yield* sendAndEnd(first, "KIW-2"))
      const b1 = yield* latest(b.id)
      ok(yield* sendAndEnd(b1, "KIW-1"))
      const a2 = yield* latest(a.id)
      ok(yield* sendAndEnd(a2, "KIW-2"))
      const b3 = yield* latest(b.id)
      deep([b1.hops, a2.hops, b3.hops], [1, 2, MAX_HOPS])
      const e = err(yield* callAs(b3, "send_to_task", { task_id: "KIW-1", message: "and back" }))
      assert.isTrue(e.startsWith("The message wasn't sent: agents have been waking one another without the user") && e.includes("report to the user"), e)
      eq((yield* latest(a.id)).id, a2.id)
      const made = ok(yield* callAs(b3, "create_task", { title: "Another" }))
      assert.isTrue(String(made["note"]).startsWith("The task was made, but its agent wasn't started"), String(made["note"]))
      eq(made["running"], false)

      yield* (yield* RunRepo).end(b3.id, yield* nowTimestamp)
      yield* (yield* Runs).send(b.id, { text: "Ask A again", source: "user" })
      const b4 = yield* latest(b.id)
      eq(b4.hops, 0)
      ok(yield* sendAndEnd(b4, "KIW-1"))
      eq((yield* latest(a.id)).hops, 1)
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("steered messages count once ingested, user resets, and restarts keep queued/run counts", () =>
    Effect.gen(function* () {
      const { a, b, first } = yield* twoTasks
      const input = yield* RunInput
      const working = yield* agentOn(b)
      ok(yield* callAs(first, "send_to_task", { task_id: "KIW-2", message: "Have a look" }))
      const fromA = yield* onlySteer(b.id, working.run)
      deep([fromA.hops, (yield* working.row).hops], [1, 0])
      yield* input.steered(yield* working.row, fromA.id)
      eq((yield* working.row).hops, 1)
      yield* (yield* Runs).send(b.id, { text: "Thanks, carry on", source: "user" })
      yield* input.steered(yield* working.row, (yield* onlySteer(b.id, working.run)).id)
      eq((yield* working.row).hops, 0)
      yield* (yield* RunRepo).end(working.run.id, yield* nowTimestamp)

      const busy = yield* fakeAgent({ task: b.id, input: false })
      ok(yield* sendAndEnd(first, "KIW-2"))
      deep(
        (yield* (yield* TaskRepo).queued(b.id)).map((q) => q.hops),
        [1],
      )
      yield* Effect.gen(function* () {
        yield* (yield* RunRepo).end(busy.run.id, yield* nowTimestamp)
        yield* (yield* Runs).sendQueued(b.id)
        const b1 = yield* latest(b.id)
        eq(b1.hops, 1)
        ok(yield* sendAndEnd(b1, "KIW-1"))
      }).pipe(Effect.provide(Layer.fresh(TestMcpOver())))
      yield* Effect.gen(function* () {
        const a2 = yield* latest(a.id)
        eq(a2.hops, 2)
        ok(yield* sendAndEnd(a2, "KIW-2"))
        const b3 = yield* latest(b.id)
        eq(b3.hops, MAX_HOPS)
        err(yield* callAs(b3, "send_to_task", { task_id: "KIW-1", message: "and back" }))
      }).pipe(Effect.provide(Layer.fresh(TestMcpOver())))
    }).pipe(Effect.provide(TestMcp())),
  )
})
