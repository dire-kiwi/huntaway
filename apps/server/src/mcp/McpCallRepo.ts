import { Context, Effect, Layer, Option, Schema } from "effect"
import { SqlSchema } from "effect/sql"
import type { SqlError } from "effect/sql"
import { CallId, RunId } from "@huntaway/contracts"
import type { Timestamp } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"

export const CallRow = Schema.Struct({
  run_id: Schema.String,
  task_id: Schema.String,
  tool: Schema.String,
  args: Schema.String,
  status: Schema.String,
  result: Schema.NullOr(Schema.String),
  error: Schema.NullOr(Schema.String),
})
export type CallRow = typeof CallRow.Type
export const OpenCall = Schema.Struct({ id: CallId, run_id: RunId, tool: Schema.String, args: Schema.String })
export type OpenCall = typeof OpenCall.Type
export interface NewCall {
  readonly id: CallId
  readonly run_id: string
  readonly task_id: string
  readonly tool: string
  readonly args: string
  readonly created_at: Timestamp
}
export const CONTROL_PREFIX = "stdio:"

const decodeStatuses = Schema.decodeUnknownEffect(Schema.Array(Schema.Struct({ status: Schema.String })))
const statusOf = (query: Effect.Effect<ReadonlyArray<unknown>, SqlError.SqlError>) =>
  query.pipe(
    Effect.flatMap((rows) => Effect.map(decodeStatuses(rows), (found) => Option.fromNullishOr(found[0]?.status))),
    Effect.orDie,
  )

export class McpCallRepo extends Context.Service<McpCallRepo>()("huntaway-server/mcp/McpCallRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const findRow = SqlSchema.findOneOption({
      Request: CallId,
      Result: CallRow,
      execute: (id) => sql`SELECT run_id, task_id, tool, args, status, result, error FROM mcp_calls WHERE id = ${id}`,
    })
    const open = SqlSchema.findAll({
      Request: Schema.NullOr(RunId),
      Result: OpenCall,
      execute: (run) => sql`
        SELECT m.id, m.run_id, m.tool, m.args FROM mcp_calls m JOIN runs r ON r.id = m.run_id
        WHERE m.status = 'executing' AND substr(m.id, 1, ${CONTROL_PREFIX.length}) = ${CONTROL_PREFIX} AND r.status != 'exited'
          AND (${run} IS NULL OR m.run_id = ${run})
        ORDER BY m.created_at, m.id`,
    })
    const write = (call: NewCall, status: "executing" | "done", result: string | null, error: string | null) =>
      sql`INSERT INTO mcp_calls (id, run_id, task_id, tool, args, status, result, error, created_at)
        VALUES (${call.id}, ${call.run_id}, ${call.task_id}, ${call.tool}, ${call.args}, ${status}, ${result}, ${error}, ${call.created_at})
        ON CONFLICT(id) DO UPDATE SET status = excluded.status, result = excluded.result, error = excluded.error`.pipe(Effect.asVoid)

    return {
      find: (id: CallId) => findRow(id).pipe(Effect.catchTag("SchemaError", (e) => Effect.die(e))),
      begin: (call: NewCall) => write(call, "executing", null, null),
      finish: (call: NewCall, outcome: { readonly result: string | null; readonly error: string | null }) => write(call, "done", outcome.result, outcome.error),
      openOnOutput: (run?: RunId) => open(run ?? null).pipe(Effect.orDie),
      ruledPrompt: (id: CallId) => statusOf(sql`SELECT status FROM permission_requests WHERE call_id = ${id} AND kind = 'tool' AND rule IS NOT NULL LIMIT 1`),
      approval: (id: CallId, kind: string) => statusOf(sql`SELECT status FROM permission_requests WHERE call_id = ${id} AND kind = ${kind} LIMIT 1`),
      prune: (before: Timestamp, batch: number) =>
        sql<{ readonly id: string }>`
          DELETE FROM mcp_calls WHERE rowid IN (
            SELECT m.rowid FROM mcp_calls m LEFT JOIN runs r ON r.id = m.run_id
            WHERE m.created_at < ${before} AND (r.id IS NULL OR (r.status = 'exited' AND COALESCE(r.ended_at, r.created_at) < ${before}))
            LIMIT ${batch})
          RETURNING id`.pipe(
          Effect.map((rows) => rows.length),
          Effect.orDie,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(McpCallRepo, McpCallRepo.make)
}
