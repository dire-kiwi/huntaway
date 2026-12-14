import { assert, describe, it } from "@effect/vitest"
import { Clock, Effect, Layer, Queue, Ref, Schema } from "effect"
import type { FileSystem, Scope } from "effect"
import { HttpClient, HttpClientError } from "effect/http"
import { TestClock } from "effect/testing"
import { AgentConfigId } from "@huntaway/contracts"
import type { UsageLimit } from "@huntaway/contracts"
import { tempDir, TestPlatform } from "@huntaway/testing"
import { Db } from "../platform/Db.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../profiles/AgentConfigRepo.ts"
import { Usage } from "../profiles/Usage.ts"
import { rfc3339 } from "../profiles/usage/limits.ts"
import { CodexQueries } from "./CodexQueries.ts"
import { SideCalls } from "./SideCalls.ts"
import { newWatch, UsageWindow, windowOf } from "./UsageWindow.ts"
import { WindowPrompt, WindowPromptFailed } from "./WindowPrompt.ts"

const MIN = 60_000
const HOUR = 60 * MIN
const NOW = 1_794_441_600_000
const secs = (t: number) => Math.floor(t / 1000)
const json = (value: unknown) => Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))(value).pipe(Effect.orDie)

type Output = { readonly ok: string } | { readonly err: string }
interface Script {
  readonly outputs: Ref.Ref<ReadonlyArray<Output>>
  readonly pings: Queue.Queue<AgentConfigId>
}
type CallRow = {
  readonly purpose: string
  readonly config_id: string
  readonly task_id: string | null
  readonly model: string
  readonly output_tokens: number
  readonly cache_write_tokens: number
}

const fakePrompt = (script: Script) =>
  Layer.succeed(
    WindowPrompt,
    WindowPrompt.of({
      send: (cfg: AgentConfigRow) =>
        Effect.gen(function* () {
          const [out, ...rest] = yield* Ref.get(script.outputs)
          if (out === undefined) return yield* new WindowPromptFailed({ reason: "no prompt in tests" })
          yield* Ref.set(script.outputs, rest)
          yield* Queue.offer(script.pings, cfg.id)
          return "err" in out ? yield* new WindowPromptFailed({ reason: out.err }) : { stdout: out.ok, error: null }
        }),
    }),
  )
const noNetwork = HttpClient.make((request) =>
  Effect.fail(new HttpClientError.HttpClientError({ reason: new HttpClientError.TransportError({ request, description: "no network in tests" }) })),
)
const test = <A, E>(body: (script: Script) => Effect.Effect<A, E, UsageWindow | Usage | Db | FileSystem.FileSystem | Scope.Scope>) =>
  Effect.gen(function* () {
    const script: Script = { outputs: yield* Ref.make<ReadonlyArray<Output>>([]), pings: yield* Queue.unbounded<AgentConfigId>() }
    const layer = UsageWindow.layer.pipe(
      Layer.provideMerge(Layer.mergeAll(fakePrompt(script), CodexQueries.layerTest, Usage.layer, SideCalls.layer)),
      Layer.provideMerge(Layer.mergeAll(AgentConfigRepo.layer, Layer.succeed(HttpClient.HttpClient, noNetwork))),
      Layer.provideMerge(TestPlatform()),
    )
    yield* TestClock.setTime(NOW)
    return yield* body(script).pipe(Effect.provide(layer))
  }).pipe(Effect.scoped)

let made = 0
const config = Effect.gen(function* () {
  const { sql } = yield* Db
  const id = AgentConfigId.make(`cfg-${++made}`)
  yield* sql`INSERT INTO agent_configs ${sql.insert({ id, name: "work", config_dir: `${yield* tempDir}/claude`, created_at: "2026-01-01T00:00:00.000Z", restart_window: 1 })}`
  return id
}).pipe(Effect.orDie)

const session = (id: AgentConfigId, resetsAt: number | null) =>
  Effect.flatMap(Usage, (u) =>
    u.setLimits(id, [{ id: "session", label: "Session", percent: 40.0, resets_at: resetsAt !== null ? rfc3339(secs(resetsAt)) : null }], null),
  )
const event = (unifiedWindows: unknown) => json({ type: "rate_limit_event", rate_limit_info: { status: "allowed", unifiedWindows } })
const fiveHour = (resets: number) =>
  event({ five_hour: { utilization: 0.01, resetsAt: secs(resets) }, seven_day: { utilization: 0.3, resetsAt: secs(resets) + 86400 } })
const tickAt = (at: number) => TestClock.setTime(at).pipe(Effect.andThen(Effect.flatMap(UsageWindow, (w) => w.tick)))
const pushTick = (script: Script, out: Output, at: number) => Ref.update(script.outputs, (o) => [...o, out]).pipe(Effect.andThen(tickAt(at)))
const checkPings = (script: Script, at: number, want: number) =>
  tickAt(at).pipe(
    Effect.andThen(Queue.size(script.pings)),
    Effect.map((n) => assert.strictEqual(n, want)),
  )
const watchOf = (id: AgentConfigId) => Effect.flatMap(UsageWindow, (w) => w.watch(id)).pipe(Effect.map((w) => w ?? newWatch))

describe("UsageWindow", () => {
  it.effect("restarts ended windows, records tokens, skips non-window/rate-limited plans, and backs off on failures/stale reports", () =>
    test((script) =>
      Effect.gen(function* () {
        const usage = yield* Usage
        const c = yield* config
        yield* session(c, NOW + HOUR)
        const weekly: UsageLimit = { id: "weekly", label: "Weekly", percent: 30.0, resets_at: rfc3339(secs(NOW + 3 * 24 * HOUR)) }
        yield* usage.setLimits(yield* config, [weekly], null)
        yield* config
        const limited = yield* config
        yield* session(limited, NOW - 5 * MIN)
        yield* usage.onRateLimit(limited, { rate_limit_info: { status: "rejected", resetsAt: secs(NOW + 24 * HOUR) } })

        yield* checkPings(script, NOW, 0)
        yield* checkPings(script, NOW + HOUR + 30_000, 0)

        const later = NOW + HOUR + 2 * MIN
        const next = later + 5 * HOUR
        const result = {
          type: "result",
          modelUsage: { "claude-haiku-5-5": { inputTokens: 3, outputTokens: 2, cacheCreationInputTokens: 600, costUSD: 0.0002 } },
        }
        yield* pushTick(script, { ok: `${yield* fiveHour(next)}\n${yield* json(result)}\n` }, later)
        const kept = yield* (yield* Db).sql<CallRow>`SELECT purpose, config_id, task_id, model, output_tokens, cache_write_tokens FROM call_usage`.pipe(
          Effect.orDie,
        )
        assert.deepStrictEqual([yield* Queue.size(script.pings), yield* usage.sessionReset(c)], [1, { _tag: "At", at: secs(next) * 1000 }])
        assert.deepStrictEqual(
          kept.map((k) => `${k.purpose}:${k.config_id}:${k.task_id}:${k.model}:${k.output_tokens}:${k.cache_write_tokens}`),
          [`window:${c}:null:claude-haiku-5-5:2:600`],
        )
        yield* checkPings(script, later + MIN, 1)

        const retry = yield* config
        const t0 = later + 10 * MIN
        yield* session(retry, t0 - 5 * MIN)
        yield* pushTick(script, { err: "claude exited with 1" }, t0)
        assert.deepStrictEqual([yield* Queue.size(script.pings), (yield* watchOf(retry)).failures], [2, 1])
        yield* checkPings(script, t0 + 4 * MIN, 2)
        yield* pushTick(script, { ok: '{"type":"result"}' }, t0 + 5 * MIN)
        let w = yield* watchOf(retry)
        assert.deepStrictEqual([yield* Queue.size(script.pings), w.failures, w.retry_at], [3, 2, t0 + 15 * MIN])
        yield* pushTick(script, { ok: yield* fiveHour(t0 + 5 * HOUR) }, t0 + 15 * MIN)
        w = yield* watchOf(retry)
        assert.deepStrictEqual([yield* Queue.size(script.pings), w.failures, w.retry_at], [4, 0, null])

        const noWin = yield* config
        yield* session(noWin, t0)
        yield* pushTick(script, { ok: yield* event({ seven_day: { utilization: 0.3, resetsAt: secs(t0 + 3 * 24 * HOUR) } }) }, t0 + 16 * MIN)
        assert.isTrue((yield* watchOf(noWin)).no_window)
        yield* checkPings(script, t0 + 2 * HOUR, 5)

        const staleCfg = yield* config
        const ended = t0 + 2 * HOUR - MIN
        yield* session(staleCfg, ended)
        const stale = {
          type: "rate_limit_event",
          rate_limit_info: {
            status: "allowed",
            resetsAt: secs(ended),
            rateLimitType: "five_hour",
            unifiedWindows: { seven_day: { utilization: 0.3, resetsAt: secs(t0 + 3 * 24 * HOUR) }, seven_day_overage_included: { utilization: 0.1 } },
          },
        }
        yield* pushTick(script, { ok: yield* json(stale) }, t0 + 2 * HOUR + MIN)
        w = yield* watchOf(staleCfg)
        assert.deepStrictEqual([w.no_window, yield* Queue.size(script.pings), w.failures], [false, 6, 1])
        const next2 = t0 + 7 * HOUR
        yield* pushTick(script, { ok: yield* fiveHour(next2) }, t0 + 2 * HOUR + 6 * MIN)
        w = yield* watchOf(staleCfg)
        assert.deepStrictEqual(
          [yield* Queue.size(script.pings), w.failures, w.no_window, windowOf(yield* usage.sessionReset(staleCfg), w, t0 + 2 * HOUR + 6 * MIN)[0]],
          [7, 0, false, { _tag: "Open", at: secs(next2) * 1000 }],
        )
      }),
    ),
  )

  it.effect("remembers a seen window across missing resets and ticks every 30 seconds", () =>
    Effect.gen(function* () {
      const [ended, seen] = windowOf({ _tag: "At", at: NOW - HOUR }, newWatch, NOW)
      assert.deepStrictEqual(
        [
          ended._tag,
          windowOf({ _tag: "None" }, seen, NOW)[0]._tag,
          windowOf({ _tag: "None" }, newWatch, NOW)[0]._tag,
          windowOf({ _tag: "Unknown" }, newWatch, NOW)[0]._tag,
        ],
        ["Ended", "Ended", "None", "Ended"],
      )

      const ticks = yield* Queue.unbounded<number>()
      const counted = Layer.succeed(
        UsageWindow,
        UsageWindow.of({ tick: Effect.flatMap(Clock.currentTimeMillis, (at) => Queue.offer(ticks, at)), watch: () => Effect.succeed(null) }),
      )
      yield* TestClock.setTime(NOW)
      yield* Effect.gen(function* () {
        assert.strictEqual(yield* Queue.take(ticks), NOW)
        yield* TestClock.adjust("29 seconds")
        assert.strictEqual(yield* Queue.size(ticks), 0)
        yield* TestClock.adjust("1 second")
        assert.strictEqual(yield* Queue.take(ticks), NOW + 30_000)
        yield* TestClock.adjust("30 seconds")
        assert.strictEqual(yield* Queue.take(ticks), NOW + 60_000)
      }).pipe(Effect.provide(UsageWindow.loop.pipe(Layer.provideMerge(counted))))
    }).pipe(Effect.scoped),
  )
})
