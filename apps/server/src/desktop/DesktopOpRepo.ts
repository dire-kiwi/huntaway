import { Context, Effect, Layer, Schema } from "effect"
import { DesktopOpStatus, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { DesktopOp } from "@huntaway/contracts"
import { exec, NullableText, NullableTime, rowsOf, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"

export const OpRow = Schema.Struct({
  id: Schema.String,
  task_id: TaskId,
  run_id: Schema.NullOr(RunId),
  op_id: NullableText,
  tool: Schema.Literals(["act", "launch", "clipboard"]),
  summary: Schema.String,
  status: DesktopOpStatus,
  result: NullableText,
  boot: Schema.String,
  created_at: Timestamp,
  finished_at: NullableTime,
})
const readOps = rowsOf(OpRow)

export type NewOp = {
  readonly id: string
  readonly task_id: TaskId
  readonly run_id: RunId | null
  readonly op_id: string | null
  readonly tool: DesktopOp["tool"]
  readonly summary: string
  readonly args: unknown
  readonly now: Timestamp
}

export class DesktopOpRepo extends Context.Service<DesktopOpRepo>()("huntaway-server/desktop/DesktopOpRepo", {
  make: Effect.gen(function* () {
    const { sql, tx } = yield* Db
    const { boot } = yield* Events
    const fromRow = ({ boot: stamp, ...row }: typeof OpRow.Type): DesktopOp =>
      row.status === "running" && stamp !== boot ? { ...row, status: "interrupted" } : row
    const find = (task: TaskId, opId: string) =>
      Effect.map(readOps(sql`SELECT * FROM desktop_ops WHERE task_id = ${task} AND op_id = ${opId}`), (rows) => (rows[0] ? fromRow(rows[0]) : null))
    return {
      start: (op: NewOp) =>
        tx(
          Effect.gen(function* () {
            if (op.op_id !== null) {
              const there = yield* find(op.task_id, op.op_id)
              if (there !== null) return { started: false, op: there }
            }
            const { now, args, ...rest } = op
            yield* exec(sql`INSERT INTO desktop_ops ${sql.insert({ ...rest, args: yield* toJson(args ?? null), status: "running", boot, created_at: now })}`)
            return { started: true, op: { ...rest, status: "running", result: null, created_at: now, finished_at: null } satisfies DesktopOp }
          }),
        ),
      finish: (id: string, status: "ok" | "failed", result: string, now: Timestamp) =>
        exec(sql`UPDATE desktop_ops SET status = ${status}, result = ${result}, finished_at = ${now} WHERE id = ${id}`),
      find,
      ofTask: (task: TaskId, limit = 50) =>
        Effect.map(readOps(sql`SELECT * FROM desktop_ops WHERE task_id = ${task} ORDER BY created_at DESC, rowid DESC LIMIT ${limit}`), (rows) =>
          rows.map(fromRow),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
