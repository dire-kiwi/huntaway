import { Context, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { Timestamp } from "@huntaway/contracts"
import type { RunId, TaskId } from "@huntaway/contracts"
import { rowsOf } from "../platform/columns.ts"

export interface TurnStat {
  readonly task_id: TaskId
  readonly run_id: RunId
  readonly at: Timestamp
  readonly tokens: number
  readonly start_tokens: number | null
  readonly max_tokens: number | null
  readonly model: string | null
  readonly cost_usd: number | null
}

export interface CompactStat {
  readonly task_id: TaskId
  readonly run_id: RunId
  readonly at: Timestamp
  readonly tokens: number | null
  readonly post_tokens: number | null
  readonly max_tokens: number | null
  readonly model: string | null
  readonly source: "auto" | "idle" | "user"
  readonly duration_ms: number | null
}

const turnRows = rowsOf(Schema.Struct({ turn_start_tokens: Schema.NullOr(Schema.Int), turn_tokens: Schema.NullOr(Schema.Int) }))
const detailRows = rowsOf(Schema.Struct({ context_detail: Schema.NullOr(Schema.String) }))
const lastRows = rowsOf(Schema.Struct({ at: Schema.NullOr(Schema.String) }))

const run = <A, E>(e: Effect.Effect<A, E>) => e.pipe(Effect.asVoid, Effect.orDie)

export class ContextStatsRepo extends Context.Service<ContextStatsRepo>()("huntaway-server/agents/ContextStatsRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    return {
      turnUsage: (runId: RunId, tokens: number) =>
        run(sql`UPDATE runs SET turn_start_tokens = COALESCE(turn_start_tokens, ${tokens}), turn_tokens = ${tokens} WHERE id = ${runId}`),
      compactedTurn: (runId: RunId, tokens: number) => run(sql`UPDATE runs SET turn_tokens = ${tokens} WHERE id = ${runId} AND turn_tokens IS NOT NULL`),
      takeTurn: Effect.fnUntraced(function* (runId: RunId) {
        const [turn] = yield* turnRows(sql`SELECT turn_start_tokens, turn_tokens FROM runs WHERE id = ${runId}`)
        if (turn === undefined) return null
        yield* sql`UPDATE runs SET turn_start_tokens = NULL, turn_tokens = NULL WHERE id = ${runId}`
        return { start: turn.turn_start_tokens, end: turn.turn_tokens }
      }, Effect.orDie),
      insertTurn: (s: TurnStat) =>
        run(
          sql`INSERT INTO context_stats (task_id, run_id, kind, at, tokens, start_tokens, max_tokens, model, cost_usd)
            VALUES (${s.task_id}, ${s.run_id}, 'turn', ${s.at}, ${s.tokens}, ${s.start_tokens}, ${s.max_tokens}, ${s.model}, ${s.cost_usd})`,
        ),
      insertCompaction: (s: CompactStat) =>
        run(
          sql`INSERT INTO context_stats (task_id, run_id, kind, at, tokens, post_tokens, max_tokens, model, source, duration_ms)
            VALUES (${s.task_id}, ${s.run_id}, 'compact', ${s.at}, ${s.tokens}, ${s.post_tokens}, ${s.max_tokens}, ${s.model}, ${s.source}, ${s.duration_ms})`,
        ),
      detail: (task: TaskId) => Effect.map(detailRows(sql`SELECT context_detail FROM tasks WHERE id = ${task}`), (r) => r[0]?.context_detail ?? null),
      setDetail: (task: TaskId, text: string | null) => run(sql`UPDATE tasks SET context_detail = ${text} WHERE id = ${task}`),
      lastCompaction: (task: TaskId) =>
        Effect.map(lastRows(sql`SELECT MAX(at) AS at FROM context_stats WHERE task_id = ${task} AND kind = 'compact'`), (r) =>
          r[0]?.at != null ? Timestamp.make(r[0].at) : null,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
