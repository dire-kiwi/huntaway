import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-138 (docs/plan/16-learning.md, "Other projects"): the other projects of its profile whose repositories a subject's
// thread reads too, a JSON array of their ids in the order given. A project deleted or archived later is left out where
// it's read (`TaskRepo.learningProjects`). After HE-135's migration, which makes `learning_subjects` again from a list
// of its columns, and so would leave this one out.
export default migration({
  after: ["2026-12-01-learning-without-project"],
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE learning_subjects ADD COLUMN projects TEXT NOT NULL DEFAULT '[]'`
  }),
})
