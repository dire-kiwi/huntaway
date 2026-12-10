import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-163: a project's own assistant is the profile's kind of assistant (`task_type` `assistant`, in no project, off every
// board), with the project it's for here. It goes with its project. A profile still has one assistant of its own, and a
// project one at most.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE tasks ADD COLUMN assistant_project_id TEXT REFERENCES projects(id) ON DELETE CASCADE`
    yield* sql`DROP INDEX tasks_one_assistant`
    yield* sql`CREATE UNIQUE INDEX tasks_one_assistant ON tasks(profile_id) WHERE task_type = 'assistant' AND assistant_project_id IS NULL`
    yield* sql`CREATE UNIQUE INDEX tasks_one_project_assistant ON tasks(assistant_project_id) WHERE task_type = 'assistant' AND assistant_project_id IS NOT NULL`
  }),
})
