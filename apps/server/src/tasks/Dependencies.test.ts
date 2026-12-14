import { describe, it as vit, layer } from "@effect/vitest"
import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { ProjectId, TaskId } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Dependencies, isMerged } from "./Dependencies.ts"
import { AT, deq, eq } from "./tests/helpers.ts"

const seed = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient
  yield* sql`INSERT INTO profiles (id, name, created_at) VALUES ('pr', 'p', ${AT})`
  for (const [id, archived] of [
    ["p1", null],
    ["p2", AT],
  ] as const)
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at, archived_at) VALUES (${id}, 'pr', ${id}, ${id.toUpperCase()}, '/nonexistent', '/nonexistent', '/nonexistent', ${AT}, ${archived})`
  for (const [id, project, status, resolution, dependsOn, waiting] of [
    ["merged", "p1", "done", "done", [], 0],
    ["wontfix", "p1", "done", "wont_fix", [], 0],
    ["open", "p1", "todo", null, [], 0],
    ["ready", "p1", "in_progress", null, ["merged", "deleted"], 1],
    ["blocked", "p1", "in_progress", null, ["merged", "open"], 1],
    ["notMerged", "p1", "in_progress", null, ["wontfix"], 1],
    ["archived", "p2", "in_progress", null, [], 1],
  ] as ReadonlyArray<readonly [string, string, string, string | null, ReadonlyArray<string>, number]>)
    yield* sql`INSERT INTO tasks (id, profile_id, project_id, title, status, resolution, depends_on, waiting, last_activity_at, created_at, updated_at) VALUES (${id}, 'pr', ${project}, ${id}, ${status}, ${resolution}, ${`[${dependsOn.map((d) => `"${d}"`).join(",")}]`}, ${waiting}, ${AT}, ${AT}, ${AT})`
})

layer(TestBoard())("Dependencies", (it) => {
  it.effect("finds waiting tasks whose dependencies are all merged (deleted ones don't count), not in archived projects", () =>
    Effect.gen(function* () {
      yield* seed
      const dependencies = yield* Dependencies
      deq(yield* dependencies.ready(ProjectId.make("p1")), [TaskId.make("ready")])
      deq(yield* dependencies.ready(null), [TaskId.make("ready")])
      yield* dependencies.reconcile(null)
    }),
  )
})

describe("isMerged", () => {
  vit("is done with no resolution or a done one", () => {
    for (const [status, resolution, want] of [
      ["done", null, true],
      ["done", "done", true],
      ["done", "wont_fix", false],
      ["in_review", null, false],
    ] as const)
      eq(isMerged({ status, resolution }), want)
  })
})
