import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer, Option } from "effect"
import { SqlClient } from "effect/sql"
import type { TaskId } from "@huntaway/contracts"
import { TestBoard, TestMcp, TestMcpOver, TestTools } from "@huntaway/testing"
import { RunRepo } from "../../runs/RunRepo.ts"
import { Runs } from "../../runs/Runs.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { Threads } from "../../threads/Threads.ts"
import { NOT_STARTED } from "./tasks.ts"
import { agentOf, agentOn, assistant, boardSetup, bound, deep, eq, idOf, profile, setTask, task } from "./tests/board.ts"

const started = (id: TaskId) =>
  Effect.gen(function* () {
    const latest = yield* (yield* RunRepo).latest(id)
    if (Option.isSome(latest)) yield* (yield* Runs).launched(id)
    return Option.isSome(latest)
  })
const userMessages = (id: TaskId) =>
  Effect.map(
    Effect.flatMap(Threads, (threads) => threads.stored(id)),
    (s) => s.entries.filter((e) => e.item.type === "user_message"),
  )
const noAgents = TestMcpOver().pipe(Layer.provideMerge(TestTools.layer), Layer.provideMerge(TestBoard({ noAgents: true })))

describe("starting agents and send_to_task", () => {
  it.effect("create_task and update_task start eligible tasks, and send_to_task wakes another task only", () =>
    Effect.gen(function* () {
      const { p, proj: kiw } = yield* boardSetup()
      const me = yield* agentOn(yield* task(kiw, "Me"))
      const m = bound(me)
      const tasks = yield* Tasks
      const create = (args: Readonly<Record<string, unknown>>) =>
        Effect.gen(function* () {
          const v = yield* m.ok("create_task", args)
          assert.isUndefined(v["note"])
          return yield* tasks.get(idOf(v))
        })

      const go = yield* create({ title: "Go" })
      deep([yield* started(go.id), (yield* tasks.get(go.id)).status], [true, "in_progress"])
      const [first] = yield* userMessages(go.id)
      assert.isTrue(first?.meta.start === true && first.meta.auto === true)

      const later = yield* create({ title: "Later", start: false })
      deep([later.status, yield* started(later.id), (yield* userMessages(later.id)).length], ["todo", false, 0])
      for (const [args, status, didStart] of [
        [{ title: "Todo", status: "todo" }, "in_progress", true],
        [{ title: "Someday", status: "backlog" }, "backlog", false],
        [{ title: "Finished", status: "done" }, "done", false],
        [{ title: "Now", status: "backlog", start: true }, "in_progress", true],
        [{ title: "Look into it", type: "scratch" }, "in_progress", true],
      ] as const) {
        const created = yield* create(args)
        deep([yield* started(created.id), (yield* tasks.get(created.id)).status], [didStart, status], args.title)
      }
      const after = yield* create({ title: "After", depends_on: [later.key] })
      deep([after.status, after.waiting, yield* started(after.id)], ["in_progress", true, false])

      for (const [title, setup, patch, expectedStatus, didStart] of [
        ["Waiting", null, { status: "in_progress" }, "in_progress", true],
        ["Someday2", { status: "backlog" }, { status: "in_progress" }, "in_progress", true],
        ["Reviewed", { status: "in_review" }, { status: "in_progress" }, "in_progress", false],
        ["Parked", { session_id: "an-earlier-session" }, { status: "in_progress" }, "in_progress", false],
        ["Other", null, { title: "Renamed" }, "todo", false],
      ] as const) {
        const t = yield* task(kiw, title)
        if (setup !== null) yield* setTask(t.id, setup)
        yield* m.ok("update_task", { task_id: t.id, ...patch })
        deep([(yield* tasks.get(t.id)).status, yield* started(t.id)], [expectedStatus, didStart], title)
      }
      yield* setTask(me.run.task_id, { status: "todo" })
      yield* m.ok("update_task", { task_id: me.run.task_id, status: "in_progress" })
      const sql = yield* SqlClient.SqlClient
      eq((yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM runs WHERE task_id = ${me.run.task_id}`.pipe(Effect.orDie))[0]?.n, 1)

      const target = yield* task(kiw, "Target")
      const sent = yield* m.ok("send_to_task", { task_id: target.key, message: "Have a look at this" })
      deep([sent["key"], sent["running"], yield* started(target.id)], [target.key, true, true])
      const said = (yield* userMessages(target.id)).find((e) => e.item.type === "user_message" && e.item.text.includes("Have a look at this"))
      assert.isTrue(said?.meta.from_agent === true)
      eq(yield* m.err("send_to_task", { task_id: "KIW-1", message: "hi" }), "cannot send a message to your own task")

      const work = yield* profile("work", ["personal"])
      yield* sql`INSERT INTO tasks (id, profile_id, project_id, kind, parent_id, title, status, last_activity_at, created_at, updated_at)
        VALUES ('review-thread', ${p.id}, ${kiw.id}, 'review', ${target.id}, 'review', 'todo', '', '', '')`.pipe(Effect.orDie)
      const theirs = yield* assistant(work)
      const asst = bound(yield* agentOf(p))
      eq(yield* asst.err("send_to_task", { task_id: "review-thread", message: "Approve it" }), "not found: task review-thread")
      for (const r of ["work:A-1", theirs]) yield* asst.err("send_to_task", { task_id: r, message: "hi" })
      assert.isFalse(yield* started(theirs))
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("on a host that can't run agents, create_task makes the task and says it wasn't started", () =>
    Effect.gen(function* () {
      const { proj: kiw } = yield* boardSetup()
      const m = bound(yield* agentOn(yield* task(kiw, "Me")))
      const v = yield* m.ok("create_task", { title: "Nowhere to run" })
      const t = yield* (yield* Tasks).get(idOf(v))
      deep([v["note"], t.status, yield* started(t.id)], [NOT_STARTED, "todo", false])
      eq((yield* (yield* Tasks).list({ _tag: "ByProject", project_id: kiw.id })).filter((x) => x.title === "Nowhere to run").length, 1)
      eq((yield* m.ok("update_task", { task_id: t.id, status: "in_progress" }))["status"], "in_progress")
    }).pipe(Effect.provide(noAgents)),
  )
})
