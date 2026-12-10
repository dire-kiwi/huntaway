import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-162: the model and effort a profile's assistant and its routines start a conversation with, picked for the agent
// its assistant config runs (Claude Code, Codex or an ACP agent). Null for the defaults, as before.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE profiles ADD COLUMN assistant_model TEXT`
    yield* sql`ALTER TABLE profiles ADD COLUMN assistant_effort TEXT`
  }),
})
