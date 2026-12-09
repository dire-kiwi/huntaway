import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-160: whether a task has been settled out of the thread-first inbox, independently of its kanban status.
// Archived done tasks (done for at least two days) start settled so an existing board's history does not flood the inbox.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE tasks ADD COLUMN settled_at TEXT`
    yield* sql`UPDATE tasks SET settled_at = COALESCE(done_at, updated_at) WHERE status = 'done' AND done_at IS NOT NULL AND datetime(done_at) <= datetime('now', '-2 days')`
  }),
})
