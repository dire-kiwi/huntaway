import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { TestMcp } from "@huntaway/testing"
import { PenRepo } from "../../tasks/PenRepo.ts"
import { Pens } from "../../tasks/Pens.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { agentOn, boardSetup, bound, deep, eq, inc, pick, profile, setTask, task } from "./tests/board.ts"

describe("pen tools", () => {
  it.effect("agents make, change, colour, isolate, and delete pens", () =>
    Effect.gen(function* () {
      const { p, proj: web, m } = yield* boardSetup("WEB", "web")
      const t = yield* task(web, "Web thing")
      const made = yield* m.ok("create_pen", { name: "Today" })
      deep(pick(made, "name", "index", "active", "tasks", "profile"), ["Today", 0, true, [], "personal"])
      yield* m.call("update_task", { task_id: "WEB-1", pen: "today" })
      yield* m.call("create_pen", { name: "Parked" })

      const parked = yield* m.ok("update_pen", { pen: "parked", active: false, name: "Later on", index: 0 })
      deep(pick(parked, "active", "name", "index"), [false, "Later on", 0])
      deep(
        (yield* m.list("list_pens", {})).map((x) => [x["name"], x["index"], x["active"]]),
        [
          ["Later on", 0, false],
          ["Today", 1, true],
        ],
      )
      deep(
        [(yield* m.ok("update_pen", { pen: "Later on", active: true }))["active"], (yield* (yield* PenRepo).get(String(parked["id"])))?.name],
        [true, "Later on"],
      )
      assert.isFalse((yield* m.ok("create_pen", { name: "Someday", active: false }))["active"])
      inc(yield* m.err("create_pen", { name: "Bad", active: "no" }), "create_pen's arguments don't fit its schema")
      yield* m.call("delete_pen", { pen: "Someday" })
      inc(yield* m.err("update_pen", { pen: "Today", name: "later ON" }), "already")
      assert.isTrue((yield* m.err("create_pen", { name: "  " })).length > 0)

      eq((yield* m.ok("update_pen", { pen: "today", color: "red" }))["color"], "red")
      eq((yield* m.list("list_pens", {})).find((x) => x["name"] === "Today")?.["color"], "red")
      eq((yield* m.ok("create_pen", { name: "Teal", color: "teal" }))["color"], "teal")
      inc(yield* m.err("update_pen", { pen: "today", color: "mauve" }), "update_pen's arguments don't fit its schema")

      deep(yield* m.ok("delete_pen", { pen: "Today" }), { deleted: "Today", tasks_left_in_no_pen: 1 })
      assert.isNull((yield* (yield* TaskRepo).get(t.id))?.pen_id)
      inc(yield* m.err("delete_pen", { pen: "Today" }), "pen Today")

      const pens = yield* Pens
      const theirs = yield* pens.create({ profile_id: (yield* profile("work")).id, name: "Secret" })
      eq(yield* m.err("update_pen", { pen: theirs.id, active: false }), `not found: pen ${theirs.id}`)
      eq(yield* m.err("delete_pen", { pen: "Secret" }), "not found: pen Secret")

      const today = yield* pens.create({ profile_id: p.id, name: "Today" })
      const thread = yield* task(web, "Pen thread")
      yield* setTask(thread.id, { task_type: "pen", project_id: null, pen_id: today.id })
      yield* (yield* SqlClient.SqlClient)`UPDATE pens SET thread_id = ${thread.id} WHERE id = ${today.id}`.pipe(Effect.orDie)
      inc(yield* bound(yield* agentOn(thread)).err("delete_pen", { pen: "Today" }), "can't delete its pen")
      assert.isNotNull(yield* (yield* PenRepo).get(today.id))
      yield* m.call("delete_pen", { pen: "Today" })
      assert.isNull(yield* (yield* PenRepo).get(today.id))
      const bare = yield* m.ok("create_pen", { name: "Bare" })
      deep(yield* m.ok("delete_pen", { pen: String(bare["id"]) }), { deleted: "Bare", tasks_left_in_no_pen: 0 })
    }).pipe(Effect.provide(TestMcp())),
  )
})
