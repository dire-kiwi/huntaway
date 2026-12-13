import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import type { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { AgentConfigId, TaskId } from "@huntaway/contracts"
import { fakeTask, TestBoard } from "@huntaway/testing"
import { SideCalls } from "./SideCalls.ts"
import type { Spent } from "./tokens/calls.ts"
import { counts } from "./tokens/counts.ts"

const run = <A, E>(effect: Effect.Effect<A, E, SideCalls | SqlClient.SqlClient | SecureRandom.SecureRandom>) =>
  effect.pipe(Effect.provide(SideCalls.layer.pipe(Layer.provideMerge(TestBoard()))))
const spent = (output: number): Spent => ({ runtime: "claude", models: { haiku: counts({ output, cost: 0.01 }) } })
type Row = {
  readonly purpose: string
  readonly task_id: string | null
  readonly config_id: string | null
  readonly output_tokens: number
  readonly cost_usd: number | null
}

describe("SideCalls", () => {
  it.effect("records one row per model sharing call_id, skips empty/deleted tasks, and cascades on task delete", () =>
    run(
      Effect.gen(function* () {
        const calls = yield* SideCalls
        const sql = yield* SqlClient.SqlClient
        const task = yield* fakeTask
        const [cfg, other] = [AgentConfigId.make("a"), AgentConfigId.make("b")]
        yield* calls.record("title", task, cfg, spent(1))
        yield* calls.record("window", null, cfg, spent(2))
        yield* calls.record("window", null, other, spent(4))
        yield* calls.record("window", null, cfg, { runtime: "claude", models: { haiku: counts() } })
        yield* calls.record("title", TaskId.make("gone"), null, spent(16))
        const two: Spent = { runtime: "claude", models: { haiku: counts({ output: 32 }), opus: counts({ output: 64 }) } }
        yield* calls.record("window", null, other, two)
        yield* calls.record("window", null, other, two)

        const twice = yield* sql<{ readonly call_id: string }>`SELECT call_id FROM call_usage WHERE output_tokens >= 32`
        assert.deepStrictEqual([twice.length, new Set(twice.map((r) => r.call_id)).size], [4, 2])
        yield* sql`DELETE FROM call_usage WHERE output_tokens >= 32`
        const rows = () =>
          sql<Row>`SELECT purpose, task_id, config_id, output_tokens, cost_usd FROM call_usage ORDER BY output_tokens`.pipe(
            Effect.map((all) => all.map((r) => [r.purpose, r.task_id, r.config_id, r.output_tokens, r.cost_usd])),
          )
        assert.deepStrictEqual(yield* rows(), [
          ["title", task, "a", 1, 0.01],
          ["window", null, "a", 2, 0.01],
          ["window", null, "b", 4, 0.01],
        ])
        yield* sql`DELETE FROM tasks WHERE id = ${task}`
        assert.deepStrictEqual(
          (yield* rows()).map((r) => r[3]),
          [2, 4],
        )
      }),
    ),
  )
})
