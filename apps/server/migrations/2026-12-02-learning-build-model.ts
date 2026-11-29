import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-134 (docs/plan/16-learning.md, "Two models"): the model a subject's guide and questions are built on, by its
// thread's `learning-builder` subagent; null for the thread's own. (The thread's own model is its task's, `tasks.model`.)
// After HE-135's migration, which makes `learning_subjects` again from a list of its columns, and so would leave this
// one out. Only where the column isn't there: this migration was named `2026-12-01-learning-build-model` before it
// was merged, and a database that ran it under that name, after HE-135's, has the column already.
export default migration({
  after: ["2026-12-01-learning-without-project"],
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const columns = yield* sql<{ readonly name: string }>`SELECT name FROM pragma_table_info('learning_subjects')`
    if (!columns.some((c) => c.name === "build_model")) yield* sql`ALTER TABLE learning_subjects ADD COLUMN build_model TEXT`
  }),
})
