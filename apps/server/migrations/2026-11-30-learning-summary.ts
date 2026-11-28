import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// Learning's board tools (HE-128; docs/plan/16-learning.md): `learning_finish` keeps the agent's summary of what the
// user knows (or, paused, where the sitting left them) on the subject, for its Learn page.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE learning_subjects ADD COLUMN summary TEXT`
  }),
})
