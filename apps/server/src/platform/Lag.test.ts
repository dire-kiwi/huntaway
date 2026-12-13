import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { Lag, percentile, record, emptyHistogram } from "./Lag.ts"
import { ServerConfig } from "./ServerConfig.ts"

const withLag = (lagLogMs: number) => Lag.layer.pipe(Layer.provide(ServerConfig.layerTest({ dataDir: "/nonexistent", lagLogMs })))

describe("Lag", () => {
  it.effect("computes histogram percentiles, logs stalls past threshold, resets, and skips logging when threshold is 0", () =>
    Effect.gen(function* () {
      let h = emptyHistogram
      for (const ms of [1, 1, 2, 3, 100]) h = record(h, ms)
      assert.deepStrictEqual([percentile(h, 50), percentile(h, 99), h.max, percentile(emptyHistogram, 50)], [2, 100, 100, 0])
      const lag = yield* Lag
      for (const ms of [0.4, 150, 2]) yield* lag.tick(ms)
      const r = yield* lag.report
      assert.deepStrictEqual([r.stall_log_ms, r.stalls.map((s) => s.ms), r.delay_ms?.count, r.delay_ms?.max, r.delay_ms?.p50], [60, [150], 3, 150, 2])
      assert.deepStrictEqual([(yield* lag.takeMinute)?.max, yield* lag.takeMinute], [150, null])
      yield* lag.reset
      const after = yield* lag.report
      assert.deepStrictEqual([after.delay_ms, after.stalls], [null, []])
    }).pipe(
      Effect.provide(withLag(60)),
      Effect.andThen(
        Effect.flatMap(Lag, (lag) =>
          Effect.andThen(
            lag.tick(10_000),
            Effect.map(lag.report, (r) => assert.deepStrictEqual(r.stalls, [])),
          ),
        ).pipe(Effect.provide(withLag(0))),
      ),
    ),
  )
})
