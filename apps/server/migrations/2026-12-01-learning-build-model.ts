import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-134 (docs/plan/16-learning.md, "Two models"): the model a subject's guide and questions are built on, by its
// thread's `learning-builder` subagent; null for the thread's own. (The thread's own model is its task's, `tasks.model`.)
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE learning_subjects ADD COLUMN build_model TEXT`
  }),
})
