import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-173 (docs/plan/07-agents.md, Hops between agents): the project's agents may wake one another past `MAX_HOPS` without
// the user. Off unless the user turns it on.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE projects ADD COLUMN unlimited_agent_messages INTEGER NOT NULL DEFAULT 0`
  }),
})
