import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { TestMcp } from "@huntaway/testing"
import { Projects } from "../projects/Projects.ts"
import { agentOf, boardSetup, call, deep, eq, grant, inc, keys, list, ok, profile, project, str, task } from "./tools/tests/board.ts"

const sorted = (xs: ReadonlyArray<string>) => xs.toSorted()

describe("resolve", () => {
  it.effect("filters archived projects, resolves renamed keys and task numbers, ignores review threads and colons in names", () =>
    Effect.gen(function* () {
      const { p, proj: ia, m } = yield* boardSetup("IA", "ia")
      const [old, os, web, api] = [
        yield* project(p, "old", "OLD"),
        yield* project(p, "os", "OS"),
        yield* project(p, "web", "WEB"),
        yield* project(p, "api", "API"),
      ]
      const reviewed = yield* task(ia, "live")
      yield* task(old, "shelved")
      yield* task(os, "Sandbox")
      const projects = yield* Projects
      yield* projects.update(old.id, { archived: true })
      deep(keys(yield* m.list("list_projects", {}), "key"), ["personal:API", "personal:IA", "personal:OS", "personal:WEB"])
      deep(sorted(keys(yield* m.list("list_tasks", { project_id: "all" }), "key")), ["personal:IA-1", "personal:OS-1"])
      deep([(yield* m.ok("get_project", { project_id: "OLD" }))["archived"], (yield* m.ok("get_project", { project_id: "IA" }))["archived"]], [true, false])
      inc(yield* m.err("create_task", { project_id: "OLD", title: "more", start: false }), "is archived")

      yield* projects.update(os.id, { key: "OMS" })
      deep(
        [
          (yield* m.ok("get_task", { task_id: "OMS-1" }))["key"],
          (yield* m.ok("get_task", { task_id: "os-1" }))["key"],
          (yield* m.ok("get_project", { project_id: "OS" }))["key"],
        ],
        ["OMS-1", "OMS-1", "OMS"],
      )
      const sql = yield* SqlClient.SqlClient
      yield* sql`UPDATE projects SET former_keys = '["OS"]' WHERE id = ${web.id}`.pipe(Effect.orDie)
      for (const title of ["One", "Two"]) yield* m.ok("create_task", { title, project_id: "WEB", start: false })
      yield* task(api, "Elsewhere")
      for (const [id, title] of [
        ["WEB-2", "Two"],
        ["web-1", "One"],
        ["API-1", "Elsewhere"],
      ] as const)
        eq((yield* m.ok("get_task", { task_id: id }))["title"], title)
      for (const key of ["WEB-0", "WEB-3"]) eq(yield* m.err("get_task", { task_id: key }), `not found: task ${key}`)
      const dup = yield* m.err("get_task", { task_id: "OS-1" })
      assert.isTrue(dup.includes("more than one task") && dup.includes("Sandbox (id ") && dup.includes("in web)"), dup)

      yield* sql`INSERT INTO tasks (id, profile_id, project_id, kind, parent_id, title, status, last_activity_at, created_at, updated_at)
        VALUES ('review-thread', ${p.id}, ${ia.id}, 'review', ${reviewed.id}, 'review', 'todo', '', '', '')`.pipe(Effect.orDie)
      eq(yield* m.err("get_task", { task_id: "review-thread" }), "not found: task review-thread")
      eq((yield* m.ok("get_task", { task_id: reviewed.id }))["title"], "live")

      yield* projects.update(ia.id, { name: "Ops: infra" })
      deep(
        [(yield* m.ok("get_project", { project_id: "Ops: infra" }))["key"], (yield* m.ok("get_project", { project_id: "personal:IA" }))["key"]],
        ["IA", "IA"],
      )
      const ops = yield* profile("ops")
      eq((yield* m.ok("get_project", { project_id: "Ops: infra" }))["key"], "IA")
      inc(yield* m.err("get_project", { project_id: "ops:IA" }), "doesn't let agents in profile personal")
      yield* grant(ops, ["personal"])
      eq((yield* m.ok("get_project", { project_id: "Ops: infra" }))["key"], "IA")
    }).pipe(Effect.provide(TestMcp())),
  )

  it.effect("enforces one-way and wildcard profile access, disambiguates duplicate keys, and isolates assistants", () =>
    Effect.gen(function* () {
      const { p: personal, proj: ia, me, m } = yield* boardSetup("IA", "ia-personal")
      const [work, lab] = [yield* profile("work"), yield* profile("lab")]
      const sdWork = yield* project(work, "sd-work", "SD")
      yield* task(sdWork, "sd-work")

      deep(keys(yield* m.list("list_projects", {}), "key"), ["personal:IA"])
      inc(yield* m.err("get_task", { task_id: "SD-1" }), "task SD-1")
      inc(yield* m.err("list_tasks", { profile: "work", project_id: "all" }), "Settings → Profiles")

      yield* grant(work, ["personal"])
      deep(keys(yield* m.list("list_projects", {}), "key"), ["personal:IA", "work:SD"])
      deep(keys(yield* m.list("list_projects", { profile: "work" }), "key"), ["work:SD"])
      eq((yield* m.list("list_tasks", { project_id: "all" })).length, 0)
      deep(keys(yield* m.list("list_tasks", { project_id: "all", profile: "all" }), "key"), ["work:SD-1"])
      deep(keys(yield* m.list("list_tasks", { project_id: "SD" }), "key"), ["work:SD-1"])
      eq((yield* m.ok("get_task", { task_id: "SD-1" }))["title"], "sd-work")
      const workAgent = yield* agentOf(work)
      deep(keys(list(yield* call(workAgent, "list_projects", {})), "key"), ["work:SD"])

      yield* grant(personal, ["*"])
      deep(keys(list(yield* call(yield* agentOf(lab), "list_projects", {})), "key"), ["personal:IA"])

      yield* grant(lab, ["personal"])
      for (const proj of [ia, yield* project(work, "ia-work", "IA"), yield* project(lab, "sd-lab", "SD")]) yield* task(proj, proj.name)
      const title = (args: unknown) => Effect.map(m.ok("get_task", args), (r) => str(r, "title"))
      for (const [args, expected] of [
        [{ task_id: "IA-1" }, "ia-personal"],
        [{ task_id: "work:IA-1" }, "ia-work"],
        [{ task_id: "lab:SD-1" }, "sd-lab"],
        [{ task_id: "SD-1", profile: "work" }, "sd-work"],
      ] as const)
        eq(yield* title(args), expected)
      const amb = yield* m.err("get_task", { task_id: "SD-1" })
      assert.isTrue(amb.includes("work:SD-1") && amb.includes("lab:SD-1"), amb)
      eq(yield* title({ task_id: str((yield* m.list("list_tasks", { project_id: "lab:SD" }))[0] ?? {}, "id") }), "sd-lab")
      inc(yield* m.err("list_tasks", { project_id: "SD" }), "work:SD")
      deep(keys(yield* m.list("list_tasks", { project_id: "sd-work" }), "title"), ["work:sd-work"])

      const [mine, theirs] = [me.run.task_id, workAgent.run.task_id]
      deep(keys(yield* m.list("list_tasks", { project_id: "all" }), "key"), ["personal:IA-1"])
      const all = yield* m.list("list_tasks", { project_id: "all", include_assistant: true })
      deep([sorted(keys(all, "key")), all.find((t) => t["key"] === "A-1")?.["type"]], [["personal:A-1", "personal:IA-1"], "assistant"])
      deep(sorted(keys(yield* m.list("list_tasks", { project_id: "all", profile: "all", include_assistant: true }), "key")), [
        "lab:SD-1",
        "personal:A-1",
        "personal:IA-1",
        "work:IA-1",
        "work:SD-1",
      ])
      deep([(yield* m.ok("get_task", { task_id: "A-1" }))["id"], (yield* m.ok("get_task", { task_id: mine }))["key"]], [mine, "A-1"])
      for (const r of ["work:A-1", theirs]) {
        yield* m.err("get_task", { task_id: r })
        yield* m.err("update_task", { task_id: r, title: "Mine now" })
      }
      yield* m.err("get_task", { task_id: "A-1", profile: "work" })
      eq(ok(yield* call(workAgent, "get_task", { task_id: "A-1" }))["id"], theirs)
    }).pipe(Effect.provide(TestMcp())),
  )
})
