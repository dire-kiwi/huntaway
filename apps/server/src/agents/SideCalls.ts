import { Context, DateTime, Effect, Layer } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import type { AgentConfigId, TaskId } from "@huntaway/contracts"
import { Telemetry } from "../platform/Telemetry.ts"
import type { Spent } from "./tokens/calls.ts"
import { sorted, splitColumns, total } from "./tokens/counts.ts"

export type SideCallPurpose = "title" | "window"

export class SideCalls extends Context.Service<SideCalls>()("huntaway-server/agents/SideCalls", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const random = yield* SecureRandom.SecureRandom
    const telemetry = yield* Telemetry

    const record = Effect.fn("SideCalls.record")(function* (purpose: SideCallPurpose, task: TaskId | null, config: AgentConfigId | null, spent: Spent) {
      const at = DateTime.formatIso(yield* DateTime.now)
      const callId = yield* random.uuidV4()
      for (const [model, n] of Object.entries(sorted(spent.models))) {
        if (!(total(n) > 0 || n.cost > 0)) continue
        const [oneHour, fiveMinutes] = splitColumns(spent.runtime, n)
        yield* sql`INSERT INTO call_usage (at, purpose, task_id, config_id, model, runtime, input_tokens, output_tokens, cache_read_tokens,
            cache_write_tokens, reasoning_tokens, cost_usd, call_id, cache_write_1h_tokens, cache_write_5m_tokens)
          SELECT ${at}, ${purpose}, ${task}, ${config}, ${model}, ${spent.runtime}, ${n.input}, ${n.output}, ${n.cache_read}, ${n.cache_write},
            ${n.reasoning}, ${spent.runtime === "claude" ? n.cost : null}, ${callId}, ${oneHour}, ${fiveMinutes}
          WHERE ${task} IS NULL OR EXISTS (SELECT 1 FROM tasks WHERE id = ${task})`.pipe(
          Effect.catchCause((cause) => Effect.logWarning(`tokens: purpose=${purpose} keeping a model call's tokens`, cause)),
        )
        const row = {
          ts: at,
          event: "side_call",
          kind: purpose,
          runtime: spent.runtime,
          model,
          input_tokens: n.input,
          output_tokens: n.output,
          cache_read_tokens: n.cache_read,
          cache_write_tokens: n.cache_write,
          reasoning_tokens: n.reasoning,
          cost_usd: spent.runtime === "claude" ? n.cost : 0,
        }
        if (task !== null) yield* telemetry.taskEvent(task, row)
        else if (config !== null) yield* telemetry.configEvent(config, row)
      }
    })

    return { record }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
