import { Context, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { AgentConfigId } from "@huntaway/contracts"
import { rowsOf, toJson } from "../platform/columns.ts"
import type { Counted } from "./tokens/count.ts"
import { sorted, splitColumns } from "./tokens/counts.ts"

export const PendingRun = Schema.Struct({ id: RunId, task_id: TaskId, seq: Schema.Int, cost_usd: Schema.Finite, created_at: Timestamp })
export type PendingRun = typeof PendingRun.Type

const Saved = Schema.Struct({ usage_session: Schema.NullOr(Schema.String), usage_snapshot: Schema.String, usage_tail: Schema.NullOr(Schema.String) })
export type Saved = typeof Saved.Type

export const RunFacts = Schema.Struct({
  kind: Schema.String,
  created_at: Schema.String,
  ended_at: Schema.NullOr(Schema.String),
  result_error: Schema.NullOr(Schema.String),
  saw_result: Schema.Int,
  attention: Schema.NullOr(Schema.String),
  stop: Schema.String,
  finished: Schema.Int,
})
export type RunFacts = typeof RunFacts.Type

const pendingRows = rowsOf(PendingRun)
const savedRows = rowsOf(Saved)
const modelRows = rowsOf(Schema.Struct({ model: Schema.String }))
const agentRows = rowsOf(Schema.Struct({ agent: Schema.String }))
const factRows = rowsOf(RunFacts)

export const savedFor = (saved: ReadonlyArray<Saved>, key: string): Saved | null =>
  saved.find((s) => s.usage_session === key || (s.usage_session === null && s.usage_snapshot.includes(`"${key}"`))) ?? null

export class TokenRepo extends Context.Service<TokenRepo>()("huntaway-server/agents/TokenRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    return {
      pending: (task: TaskId | null) =>
        pendingRows(
          sql`SELECT id, task_id, seq, cost_usd, created_at FROM runs WHERE status = 'exited' AND usage_at IS NULL
            AND (${task} IS NULL OR task_id = ${task}) ORDER BY task_id, seq`,
        ),
      savedBefore: (task: TaskId, seq: number) =>
        savedRows(
          sql`SELECT usage_session, usage_snapshot, usage_tail FROM runs WHERE task_id = ${task} AND seq < ${seq} AND usage_snapshot IS NOT NULL ORDER BY seq DESC`,
        ),
      markCounted: (run: RunId, at: Timestamp) => sql`UPDATE runs SET usage_at = ${at} WHERE id = ${run}`.pipe(Effect.asVoid, Effect.orDie),
      save: Effect.fnUntraced(function* (run: RunId, counted: Counted, at: Timestamp) {
        const open = yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM runs WHERE id = ${run} AND usage_at IS NULL`
        if ((open[0]?.n ?? 0) === 0) return false
        for (const [model, n] of Object.entries(counted.models)) {
          const [oneHour, fiveMinutes] = splitColumns(counted.runtime, n)
          yield* sql`INSERT OR REPLACE INTO token_usage (run_id, model, runtime, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
              reasoning_tokens, cost_usd, estimated, cache_write_1h_tokens, cache_write_5m_tokens)
            VALUES (${run}, ${model}, ${counted.runtime}, ${n.input}, ${n.output}, ${n.cache_read}, ${n.cache_write}, ${n.reasoning},
              ${counted.runtime === "claude" ? n.cost : null}, ${counted.estimated ? 1 : 0}, ${oneHour}, ${fiveMinutes})`
        }
        const snapshot = Object.keys(counted.snapshot).length === 0 ? null : yield* toJson(sorted(counted.snapshot))
        const tail = Object.keys(counted.tail).length === 0 ? null : yield* toJson(sorted(counted.tail))
        yield* sql`UPDATE runs SET usage_at = ${at}, usage_session = ${counted.session}, usage_snapshot = ${snapshot}, usage_tail = ${tail} WHERE id = ${run}`
        return true
      }, Effect.orDie),
      runModel: (run: RunId) =>
        Effect.map(
          modelRows(sql`SELECT model FROM context_stats WHERE run_id = ${run} AND model IS NOT NULL ORDER BY id DESC LIMIT 1`),
          (r) => r[0]?.model ?? null,
        ),
      configAgent: (config: AgentConfigId) => Effect.map(agentRows(sql`SELECT agent FROM agent_configs WHERE id = ${config}`), (r) => r[0]?.agent ?? null),
      runFacts: (run: RunId) =>
        Effect.map(
          factRows(sql`SELECT kind, created_at, ended_at, result_error, saw_result, attention, stop, finished FROM runs WHERE id = ${run}`),
          (r) => r[0] ?? null,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
