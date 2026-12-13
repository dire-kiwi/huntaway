import { assert, describe } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { itLiveHttp, mcpCaller, seedMcpRun, startServer } from "./helpers.ts"

const RUN = "e2e-run-tools"
const Summary = Schema.fromJsonString(Schema.Struct({ key: Schema.String, title: Schema.String, status: Schema.String, profile: Schema.String }))
const Summaries = Schema.fromJsonString(Schema.Array(Schema.Struct({ key: Schema.String, title: Schema.String })))

describe("the board's tools on a whole server", () => {
  itLiveHttp(
    "a run lists the board's tools, creates a task without starting it, and lists it",
    Effect.gen(function* () {
      const s = yield* startServer(["--no-agents"])
      yield* seedMcpRun(s.dataDir, RUN, { taskType: "scratch" })
      const mcp = yield* mcpCaller(s, RUN)

      const names = ((yield* mcp.send("tools/list", {})).result.tools ?? []).map((t) => t.name)
      assert.deepStrictEqual(names.slice(0, 8), [
        "request_user_input",
        "finish_work",
        "wait",
        "background_wait",
        "list_projects",
        "list_tasks",
        "get_task",
        "get_task_field",
      ])
      for (const hidden of ["update_project", "create_project", "create_automation", "create_workflow"]) assert.isFalse(names.includes(hidden))

      const createdRes = yield* mcp.call("create_task", { title: "From an agent", type: "scratch", start: false })
      assert.isFalse(createdRes.error, createdRes.text)
      const created = yield* Schema.decodeEffect(Summary)(createdRes.text)
      assert.deepStrictEqual([created.key, created.title, created.status, created.profile], ["S-2", "From an agent", "todo", "e2e"])

      const listRes = yield* mcp.call("list_tasks", {})
      assert.isFalse(listRes.error, listRes.text)
      const all = yield* Schema.decodeEffect(Summaries)(listRes.text)
      assert.deepStrictEqual(
        all.map((t) => [t.key, t.title]).toSorted((a, b) => (a[0] ?? "").localeCompare(b[0] ?? "")),
        [
          ["S-1", "The caller"],
          ["S-2", "From an agent"],
        ],
      )
    }),
  )
})
