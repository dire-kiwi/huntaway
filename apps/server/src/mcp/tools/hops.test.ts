import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import { CallId } from "@huntaway/contracts"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { fakeAgent, TestMcp, TestMcpOver } from "@huntaway/testing"
import { nowTimestamp } from "../../platform/columns.ts"
import { Projects } from "../../projects/Projects.ts"
import type { Run } from "../../runs/Run.ts"
import { RunInput } from "../../runs/RunInput.ts"
import { RunRepo } from "../../runs/RunRepo.ts"
import { Runs } from "../../runs/Runs.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { ToolCalls } from "../ToolCalls.ts"
import { MAX_HOPS } from "./common.ts"
import { agentOf, agentOn, deep, eq, err, idOf, inc, ok, profile, project, setTask, settingsCall, task } from "./tests/board.ts"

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
const unlimited = (p: Project, on = true) => Effect.flatMap(Projects, (projects) => projects.update(p.id, { unlimited_agent_messages: on }))
/** An agent on `t` in a turn so many hops from the user: as many as the limit lets go, if not said. */
const agentAt = (t: Pick<Task, "id">, hops = MAX_HOPS) =>
  Effect.gen(function* () {
    const { run } = yield* fakeAgent({ task: t.id })
    yield* (yield* RunRepo).update(run.id, { hops })
    return run
  })
const HELD = "agents have been waking one another without the user"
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

  it.effect("a project with the limit off lets its agents go on waking each other and starting tasks (HE-173)", () =>
    Effect.gen(function* () {
      const kiw = yield* project(yield* profile("personal"), "kiwicd", "KIW")
      eq(kiw.unlimited_agent_messages, false)
      eq((yield* unlimited(kiw)).unlimited_agent_messages, true)
      const [a, b, todo] = [yield* task(kiw, "A"), yield* task(kiw, "B"), yield* task(kiw, "Later")]
      ok(yield* sendAndEnd(yield* agentAt(a), b.key))
      const woken = yield* latest(b.id)
      eq(woken.hops, MAX_HOPS + 1)
      yield* (yield* RunRepo).end(woken.id, yield* nowTimestamp)

      const run = yield* agentAt(b, woken.hops)
      ok(yield* callAs(run, "send_to_task", { task_id: a.key, message: "and back" }))
      const made = ok(yield* callAs(run, "create_task", { title: "Another" }))
      eq(made["note"], undefined)
      eq(ok(yield* callAs(run, "update_task", { task_id: todo.key, status: "in_progress" }))["note"], undefined)
      deep([(yield* latest(a.id)).hops, (yield* latest(idOf(made))).hops, (yield* latest(todo.id)).hops], Array(3).fill(MAX_HOPS + 2))

      yield* unlimited(kiw, false)
      inc(err(yield* callAs(run, "send_to_task", { task_id: a.key, message: "and again" })), HELD)
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("across projects and profiles, the limit goes only when both projects have it off (HE-173)", () =>
    Effect.gen(function* () {
      const personal = yield* profile("personal")
      const [kiw, web] = [yield* project(personal, "kiwicd", "KIW"), yield* project(personal, "web", "WEB")]
      const job = yield* project(yield* profile("work", ["personal"]), "job", "JOB")
      const [a, w, j] = [yield* task(kiw, "A"), yield* task(web, "W"), yield* task(job, "J")]
      const run = yield* agentAt(a)
      const send = (to: Task) => callAs(run, "send_to_task", { task_id: to.key, message: "hi" })
      const create = (to: Project) => Effect.map(callAs(run, "create_task", { title: "More", project_id: to.id }), ok)

      for (const [ours, theirs] of [
        [false, false],
        [true, false],
        [false, true],
      ] as const) {
        yield* unlimited(kiw, ours)
        for (const [p, t] of [
          [web, w],
          [job, j],
        ] as const) {
          yield* unlimited(p, theirs)
          inc(err(yield* send(t)), HELD, `${p.key} ${ours} ${theirs}`)
          inc(String((yield* create(p))["note"]), HELD)
        }
      }
      yield* unlimited(kiw)
      for (const t of [w, j]) {
        ok(yield* send(t))
        eq((yield* latest(t.id)).hops, MAX_HOPS + 1)
      }
      eq((yield* create(job))["note"], undefined)
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("a project's assistant follows its project, the profile's keeps the limit, and agents can't change it (HE-173)", () =>
    Effect.gen(function* () {
      const personal = yield* profile("personal")
      const kiw = yield* project(personal, "kiwicd", "KIW")
      yield* unlimited(kiw)
      const a = yield* task(kiw, "A")
      const me = yield* agentOf(personal)
      yield* (yield* RunRepo).update(me.run.id, { hops: MAX_HOPS })
      const send = callAs(me.run, "send_to_task", { task_id: a.key, message: "hi" })
      inc(err(yield* send), HELD)
      inc(err(yield* settingsCall(me, "update_project", { project_id: "KIW", unlimited_agent_messages: false })), "no argument")
      eq(ok(yield* settingsCall(me, "get_project", { project_id: "KIW" }))["unlimited_agent_messages"], true)
      yield* setTask(me.run.task_id, { assistant_project_id: kiw.id })
      ok(yield* send)
    }).pipe(Effect.provide(TestMcp())),
  )
})
