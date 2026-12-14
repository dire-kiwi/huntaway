import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId, Timestamp } from "@huntaway/contracts"
import { fakeAgent, TestMcp } from "@huntaway/testing"
import { effectiveStatus, MAX_ITEMS, MAX_TITLE } from "../../assistant/trackedList.ts"
import { toJson } from "../../platform/columns.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { agentOn, at, boardSetup, bound, call, deep, eq, inc, ok, pick, setTask, task } from "./tests/board.ts"

const items = (v: unknown): ReadonlyArray<Readonly<Record<string, unknown>>> => {
  const l = at(v, "items")
  return Array.isArray(l) ? l : assert.fail("no items")
}
const stored = (id: string) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (r) => r.get(id)),
    (t) => t?.tracked ?? [],
  )

describe("tracked work", () => {
  it.effect("tracks, updates, follows task status, untracks, and validates assistant/routine access", () =>
    Effect.gen(function* () {
      const { p, proj: ha, me: a, m } = yield* boardSetup("HA", "huntaway")
      const followed = yield* task(ha, "Add tracked work")
      const item = at(yield* m.ok("track_work", { title: "Add tracked work", task: "HA-1", status: "waiting_task", note: "its agent is on it" }), "item")
      deep(pick(item, "title", "status", "note", "task_id", "task_key"), ["Add tracked work", "waiting_task", "its agent is on it", followed.id, "HA-1"])
      deep([...pick(item, "task.key", "task.status", "task.title"), String(at(item, "id")).length], ["HA-1", "todo", "Add tracked work", 8])

      const doc = at(yield* m.ok("track_work", { title: "Research hosting", url: "https://docs.example/hosting" }), "item")
      deep(pick(doc, "status", "url", "task_id"), ["working", "https://docs.example/hosting", null])
      deep(
        (yield* stored(a.run.task_id)).map((i) => i.title),
        ["Add tracked work", "Research hosting"],
      )

      const changed = at(yield* m.ok("track_work", { id: at(doc, "id"), status: "waiting_user", note: "the plan is up for review", url: "" }), "item")
      deep(pick(changed, "title", "status", "note", "url", "created_at"), [
        "Research hosting",
        "waiting_user",
        "the plan is up for review",
        null,
        at(doc, "created_at"),
      ])
      deep(
        items(yield* m.ok("list_tracked_work", {})).map((i) => [i["title"], i["status"]]),
        [
          ["Add tracked work", "waiting_task"],
          ["Research hosting", "waiting_user"],
        ],
      )

      yield* setTask(followed.id, { status: "done", resolution: "done" })
      let [shown] = items(yield* m.ok("list_tracked_work", {}))
      deep(pick(shown, "status", "own_status", "task.status", "task.resolution"), ["done", "waiting_task", "done", "done"])
      yield* m.call("track_work", { id: at(item, "id"), status: "failed" })
      eq(items(yield* m.ok("list_tracked_work", {}))[0]?.["status"], "failed")
      deep(
        [
          effectiveStatus({ status: "working" }, { status: "done" }),
          effectiveStatus({ status: "working" }, null),
          effectiveStatus({ status: "waiting_task" }, { status: "in_review" }),
        ],
        ["done", "working", "waiting_user"],
      )

      const x = at(yield* m.ok("track_work", { title: "x" }), "item")
      yield* m.call("track_work", { title: "y", status: "done" })
      yield* m.call("track_work", { id: at(item, "id"), status: "working" })
      yield* m.call("untrack_work", { ids: [at(doc, "id")] })
      deep(yield* m.ok("untrack_work", { done: true }), { removed: 2, left: 1 })
      deep(yield* m.ok("untrack_work", { ids: [at(x, "id"), "nope"] }), { removed: 1, left: 0 })
      inc(yield* m.err("untrack_work", {}), "give the ids")

      const other = yield* task(ha, "Gone")
      yield* m.call("track_work", { title: "Gone", task: other.id })
      const sql = yield* SqlClient.SqlClient
      yield* sql`DELETE FROM tasks WHERE id = ${other.id}`.pipe(Effect.orDie)
      ;[shown] = items(yield* m.ok("list_tracked_work", {}))
      deep(pick(shown, "status", "task_key", "task"), ["working", "HA-2", null])

      for (const [args, why] of [
        [{}, "title is required"],
        [{ title: "x", status: "busy" }, "track_work's arguments don't fit its schema"],
        [{ title: "x", url: "file:///etc/passwd" }, "http(s) URL"],
        [{ title: "x".repeat(MAX_TITLE + 1) }, "too long"],
        [{ id: "nope", status: "done" }, "no tracked item nope"],
        [{ title: "x", task: "HA-9" }, "task HA-9"],
      ] as const)
        inc(yield* m.err("track_work", args), why)

      const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
      const full = Array.from({ length: MAX_ITEMS }, (_, i) => ({
        id: `i${i}`,
        title: `item ${i}`,
        note: null,
        status: "working",
        task_id: null,
        task_key: null,
        url: null,
        created_at: AT,
        updated_at: AT,
      }))
      yield* sql`UPDATE tasks SET tracked = ${yield* toJson(full)} WHERE id = ${a.run.task_id}`.pipe(Effect.orDie)
      inc(yield* m.err("track_work", { title: "one more" }), "the most it keeps")

      const worker = yield* task(ha, "Worker")
      const w = bound(yield* agentOn(worker))
      inc(yield* w.err("list_tracked_work", {}), "only available to the profile's assistant")
      inc(yield* w.err("track_work", { title: "x" }), "only available to the profile's assistant")
      deep(yield* stored(worker.id), [])

      const routine = TaskId.make("routine-1")
      yield* sql`INSERT INTO tasks (id, profile_id, parent_id, title, status, task_type, kind, number, last_activity_at, created_at, updated_at)
        VALUES (${routine}, ${p.id}, ${a.run.task_id}, 'Inbox', 'todo', 'routine', 'task', 2, ${AT}, ${AT}, ${AT})`.pipe(Effect.orDie)
      deep(ok(yield* call(yield* fakeAgent({ task: routine }), "untrack_work", { ids: ["i0"] })), { removed: 1, left: MAX_ITEMS - 1 })
      eq((yield* stored(a.run.task_id)).length, MAX_ITEMS - 1)
    }).pipe(Effect.provide(TestMcp())),
  )
})
