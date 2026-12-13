import { Clock, Context, DateTime, Duration, Effect, Layer, Ref } from "effect"
import { Timestamp } from "@huntaway/contracts"
import type { EventLoopReport } from "@huntaway/contracts"
import { ServerConfig } from "./ServerConfig.ts"

export const TICK_MS = 20
const STALLS = 50

export interface Histogram {
  readonly counts: ReadonlyMap<number, number>
  readonly count: number
  readonly sum: number
  readonly min: number
  readonly max: number
}

export const emptyHistogram: Histogram = { counts: new Map(), count: 0, sum: 0, min: 0, max: 0 }

export const record = (h: Histogram, ms: number): Histogram => {
  const key = Math.round(ms * 10)
  const counts = new Map(h.counts)
  counts.set(key, (counts.get(key) ?? 0) + 1)
  return { counts, count: h.count + 1, sum: h.sum + ms, min: h.count === 0 ? ms : Math.min(h.min, ms), max: Math.max(h.max, ms) }
}

export const percentile = (h: Histogram, p: number): number => {
  if (h.count === 0) return 0
  const rank = Math.max(1, Math.ceil((p / 100) * h.count))
  let seen = 0
  for (const key of [...h.counts.keys()].toSorted((a, b) => a - b)) {
    seen += h.counts.get(key) ?? 0
    if (seen >= rank) return key / 10
  }
  return h.max
}

const round = (n: number) => Math.round(n * 10) / 10
interface State {
  readonly since: string
  readonly all: Histogram
  readonly minute: Histogram
  readonly stalls: ReadonlyArray<{ readonly at: string; readonly ms: number }>
}

export class Lag extends Context.Service<Lag>()("huntaway-server/platform/Lag", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const now = Effect.map(DateTime.now, DateTime.formatIso)
    const state = yield* Ref.make<State>({ since: yield* now, all: emptyHistogram, minute: emptyHistogram, stalls: [] })

    const tick = Effect.fnUntraced(function* (ms: number) {
      const late = Math.max(0, ms)
      const stalled = config.lagLogMs > 0 && late >= config.lagLogMs
      const at = yield* now
      yield* Ref.update(state, (s) => ({
        ...s,
        all: record(s.all, late),
        minute: record(s.minute, late),
        stalls: stalled ? [...s.stalls, { at, ms: Math.round(late) }].slice(-STALLS) : s.stalls,
      }))
      if (stalled) yield* Effect.logWarning(`the event loop was blocked for ${Math.round(late)} ms`)
    })

    const report = Effect.map(Ref.get(state), (s): EventLoopReport => {
      const h = s.all
      return {
        since: Timestamp.make(s.since),
        stall_log_ms: config.lagLogMs,
        delay_ms:
          h.count === 0
            ? null
            : {
                count: h.count,
                min: round(h.min),
                mean: round(h.sum / h.count),
                p50: round(percentile(h, 50)),
                p90: round(percentile(h, 90)),
                p99: round(percentile(h, 99)),
                max: round(h.max),
              },
        stalls: s.stalls.toReversed().map((x) => ({ at: Timestamp.make(x.at), ms: x.ms })),
      }
    })

    return {
      tick,
      report,
      reset: Effect.flatMap(now, (since) => Ref.update(state, (s) => ({ ...s, since, all: emptyHistogram, stalls: [] }))),
      takeMinute: Ref.modify(state, (s) => {
        const h = s.minute
        return [h.count === 0 ? null : { p50: percentile(h, 50), p99: percentile(h, 99), max: h.max }, { ...s, minute: emptyHistogram }] as const
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly ticker = Layer.effectDiscard(
    Effect.gen(function* () {
      const lag = yield* Lag
      const loop = Effect.gen(function* () {
        const before = yield* Clock.currentTimeNanos
        yield* Effect.sleep(Duration.millis(TICK_MS))
        const after = yield* Clock.currentTimeNanos
        yield* lag.tick(Number(after - before) / 1e6 - TICK_MS)
      })
      yield* loop.pipe(Effect.forever, Effect.forkScoped)
    }),
  )
}
