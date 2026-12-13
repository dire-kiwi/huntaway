import { Context, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import type { ProjectId, TaskId } from "@huntaway/contracts"
import { TaskId as TaskIdSchema } from "@huntaway/contracts"
import { NullableText, rowsOf } from "../platform/columns.ts"
import { isResetDue } from "../profiles/usage/limits.ts"

export const isMerged = (task: { readonly status: string; readonly resolution: string | null }): boolean =>
  task.status === "done" && (task.resolution === null || task.resolution === "done")

const waitingRows = rowsOf(Schema.Struct({ id: TaskIdSchema, depends_on: Schema.String, limit_reset_at: NullableText }))
const depRows = rowsOf(Schema.Struct({ id: TaskIdSchema, status: Schema.String, resolution: NullableText }))
const DependsOn = Schema.fromJsonString(Schema.Array(TaskIdSchema))

export class Dependencies extends Context.Service<Dependencies>()("huntaway-server/tasks/Dependencies", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const ready = Effect.fn("Dependencies.ready")(function* (projectId: ProjectId | null, nowMs?: number) {
      const rows = yield* waitingRows(sql`SELECT id, depends_on, limit_reset_at FROM tasks
        WHERE waiting = 1 AND kind = 'task' AND (${projectId} IS NULL OR project_id = ${projectId})
          AND (project_id IS NULL OR project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL))
        ORDER BY position, created_at`)
      const out: Array<TaskId> = []
      for (const row of rows) {
        if (row.limit_reset_at !== null && (nowMs === undefined || !isResetDue(row.limit_reset_at, nowMs))) continue
        const ids = yield* Schema.decodeEffect(DependsOn)(row.depends_on).pipe(Effect.orElseSucceed((): ReadonlyArray<TaskId> => []))
        const found = ids.length === 0 ? [] : yield* depRows(sql`SELECT id, status, resolution FROM tasks WHERE ${sql.in("id", ids)}`)
        if (found.every(isMerged)) out.push(row.id)
      }
      return out
    })
    const reconcile = Effect.fn("Dependencies.reconcile")(function* (projectId: ProjectId | null) {
      const found = yield* ready(projectId)
      if (found.length > 0) yield* Effect.logInfo(`${found.length} waiting task(s) could start, once agents can run on this server`)
    })
    return { ready, reconcile }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
