import { Context, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { TaskId } from "@huntaway/contracts"
import { rowsOf } from "../platform/columns.ts"

const inputRows = rowsOf(Schema.Struct({ id: TaskId, stack_input: Schema.NullOr(Schema.String) }))
const idRows = rowsOf(Schema.Struct({ id: TaskId }))

export class StackTitleRepo extends Context.Service<StackTitleRepo>()("huntaway-server/agents/StackTitleRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    return {
      inputs: (ids: ReadonlyArray<TaskId>) =>
        ids.length === 0
          ? Effect.succeed(new Map<TaskId, string>())
          : Effect.map(
              inputRows(sql`SELECT id, stack_input FROM tasks WHERE ${sql.in("id", ids)} AND stack_input IS NOT NULL`),
              (rows) => new Map(rows.flatMap((r) => (r.stack_input === null ? [] : [[r.id, r.stack_input] as const]))),
            ),
      setInput: (id: TaskId, input: string | null) => sql`UPDATE tasks SET stack_input = ${input} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      openLevels: Effect.map(
        idRows(sql`SELECT id FROM tasks WHERE kind = 'task' AND status != 'done' AND merges_into IS NULL AND start_from IS NOT NULL
          AND json_valid(start_from) AND json_extract(start_from, '$.type') = 'task' ORDER BY created_at`),
        (rows) => rows.map((r) => r.id),
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
