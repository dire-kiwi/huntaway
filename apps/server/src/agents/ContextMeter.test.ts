import { assert, layer } from "@effect/vitest"
import { DateTime, Effect, Layer, Result } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { RunId, Timestamp } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { fakeTask, TestBoard } from "@huntaway/testing"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { decodeLine } from "./claude/lines.ts"
import { jsonText } from "./claude/tools.ts"
import { ContextMeter } from "./ContextMeter.ts"
import type { RunRef } from "./ContextMeter.ts"
import { ContextStatsRepo } from "./ContextStatsRepo.ts"

const TestLive = ContextMeter.layer.pipe(Layer.provideMerge(ContextStatsRepo.layer), Layer.provideMerge(TestBoard()))
type StatRow = {
  readonly run_id: string
  readonly kind: string
  readonly tokens: number | null
  readonly post_tokens: number | null
  readonly source: string | null
  readonly cost_usd: number | null
  readonly start_tokens: number | null
}

const newRun = (task: TaskId, kind: RunRef["kind"] = "prompt") =>
  Effect.gen(function* () {
    const id = RunId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const at = Timestamp.make(DateTime.formatIso(yield* DateTime.now))
    yield* (yield* SqlClient.SqlClient)`INSERT INTO runs (id, task_id, kind, status, created_at) VALUES (${id}, ${task}, ${kind}, 'running', ${at})`
    return { id, task_id: task, kind, created_at: at } satisfies RunRef
  }).pipe(Effect.orDie)

const feed = (r: RunRef, lines: ReadonlyArray<unknown>, input: Array<string>) =>
  Effect.gen(function* () {
    const meter = yield* ContextMeter
    for (const value of lines) {
      const decoded = decodeLine(jsonText(value))
      if (Result.isFailure(decoded)) {
        assert.fail(`not a line: ${jsonText(decoded.failure)}`)
        continue
      }
      const line = decoded.success
      if (line.type === "assistant") yield* meter.onAssistant(r, line)
      else if (line.type === "result") {
        yield* meter.onResult(r.task_id, line)
        input.push(yield* meter.requestLine)
        yield* meter.recordTurn(r, line.total_cost_usd ?? null)
      } else if (line.type === "control_response") yield* meter.onControlResponse(r.task_id, line)
      else if (line.type === "system" && line.subtype === "compact_boundary") yield* meter.onCompacted(r, line.compact_metadata)
    }
  })

const res = (subtype: string, total_cost_usd: number, more: Record<string, unknown> = {}) => ({
  type: "result",
  subtype,
  is_error: subtype !== "success",
  session_id: "s",
  total_cost_usd,
  ...more,
})
const reply = (parent_tool_use_id: string | null, written: number, withOutput = true) => ({
  type: "assistant",
  parent_tool_use_id,
  message: {
    model: "claude-x",
    content: [{ type: "text", text: "hi" }],
    usage: { input_tokens: 2, cache_creation_input_tokens: written, cache_read_input_tokens: 1000, ...(withOutput ? { output_tokens: 50 } : {}) },
  },
})
const short = (written: number) => reply(null, written, false)
const lastReq = (input: ReadonlyArray<string>) => {
  const decoded = decodeLine(input.at(-1) ?? "")
  return Result.isFailure(decoded) || decoded.success.type !== "control_request" ? assert.fail("no control request") : decoded.success
}
const compacted = (compact_metadata: Record<string, unknown>) => ({ type: "system", subtype: "compact_boundary", compact_metadata })
const ctrlResp = (request_id: string, response: unknown) => ({ type: "control_response", response: { subtype: "success", request_id, response } })

layer(TestLive)("ContextMeter", (it) => {
  it.effect("follows context fullness, records turns/compactions, and handles consecutive same-size starts (HE-8)", () =>
    Effect.gen(function* () {
      const meter = yield* ContextMeter
      const sql = yield* SqlClient.SqlClient
      const task = yield* fakeTask
      const r = yield* newRun(task)
      const input: Array<string> = []
      const ctx = Effect.map((yield* TaskRepo).get(task), (t) => t?.context ?? assert.fail("no context"))

      yield* feed(r, [reply(null, 500), reply("toolu_sub", 90_000)], input)
      assert.deepStrictEqual([(yield* ctx).tokens, (yield* ctx).max_tokens], [1502, null])
      yield* feed(r, [res("success", 0.1, { modelUsage: { "claude-haiku": { contextWindow: 1000 }, "claude-x": { contextWindow: 200_000 } } })], input)
      const ask = lastReq(input)
      assert.deepStrictEqual([(yield* ctx).max_tokens, ask.request.subtype, (yield* ctx).detail_at], [200_000, "get_context_usage", null])
      assert.include(input.at(-1) ?? "", '"detail":"summary"')

      yield* feed(r, [ctrlResp("stop-1", { totalTokens: 5 })], input)
      assert.strictEqual((yield* ctx).tokens, 1502)
      const breakdown = {
        categories: [{ id: "messages", name: "Messages", tokens: 600, kind: "used" }],
        totalTokens: 1600,
        maxTokens: 1_000_000,
        autoCompactThreshold: 967_000,
        isAutoCompactEnabled: true,
        model: "claude-x",
        gridRows: [[{ color: "x" }]],
      }
      yield* feed(r, [ctrlResp(ask.request_id, breakdown)], input)
      const c = yield* ctx
      assert.deepStrictEqual([c.tokens, c.max_tokens, c.compact_at, c.model, c.detail_at !== null], [1600, 1_000_000, 967_000, "claude-x", true])
      const detail = jsonText((yield* meter.get(task)).detail)
      assert.isTrue(detail.includes('"tokens":600') && !detail.includes("gridRows"))
      yield* feed(r, [compacted({ trigger: "auto", pre_tokens: 1600, post_tokens: 300 })], input)
      assert.deepStrictEqual([(yield* ctx).tokens, (yield* ctx).max_tokens], [300, 1_000_000])
      yield* meter.clear(task)
      assert.deepStrictEqual(yield* meter.get(task), { context: null, detail: null })

      const t2 = yield* fakeTask
      const r2 = yield* newRun(t2)
      const stats = () =>
        sql<StatRow>`SELECT run_id, kind, tokens, post_tokens, source, cost_usd, start_tokens FROM context_stats WHERE task_id = ${t2} ORDER BY id`
      const rows = Effect.map(stats(), (all) => all.map((s) => [s.run_id, s.kind, s.tokens, s.post_tokens, s.source, s.cost_usd]))
      const starts = Effect.map(stats(), (all) => all.filter((s) => s.kind === "turn").map((s) => s.start_tokens))

      yield* feed(r2, [short(100), short(500), res("success", 0.25)], input)
      assert.deepStrictEqual([yield* rows, yield* starts], [[[r2.id, "turn", 1502, null, null, 0.25]], [1102]])
      yield* feed(
        r2,
        [ctrlResp(lastReq(input).request_id, { totalTokens: 1600, maxTokens: 200_000, model: "claude-x" }), res("error_during_execution", 0.25)],
        input,
      )
      assert.strictEqual((yield* rows).length, 1)
      yield* feed(r2, [short(10), res("success", 0.3)], input)
      assert.deepStrictEqual(
        [(yield* rows).map((s) => s[2]), yield* starts],
        [
          [1502, 1012],
          [1102, 1012],
        ],
      )
      yield* feed(r2, [compacted({ trigger: "auto", pre_tokens: 1600, post_tokens: 300 }), res("success", 0.0)], input)
      assert.deepStrictEqual([(yield* rows)[2], (yield* rows).length], [[r2.id, "compact", 1600, 300, "auto", null], 3])

      const manual = { trigger: "manual", pre_tokens: 300, post_tokens: 100 }
      const [idle, user] = [yield* newRun(t2, "compact"), yield* newRun(t2, "compact")]
      yield* meter.onCompacted(idle, manual)
      yield* (yield* Threads).userMessage(t2, "/compact", {})
      yield* meter.onCompacted(user, manual)
      yield* meter.onCompacted(user, { trigger: "manual" })
      assert.deepStrictEqual(
        (yield* rows).slice(3).map((s) => `${s[0]}:${s[2]}:${s[4]}`),
        [`${idle.id}:300:idle`, `${user.id}:300:user`, `${user.id}:100:user`],
      )
      yield* meter.recordTurn(user, 0.01)
      assert.strictEqual((yield* rows).length, 6)

      const r3 = yield* newRun(yield* fakeTask)
      yield* feed(r3, [short(100), short(100), short(100), res("success", 0.1), short(100), short(200), res("success", 0.1)], input)
      const s3 = yield* sql<{
        readonly start_tokens: number | null
        readonly tokens: number | null
      }>`SELECT start_tokens, tokens FROM context_stats WHERE run_id = ${r3.id} AND kind = 'turn' ORDER BY id`
      assert.deepStrictEqual(
        s3.map((s) => `${s.start_tokens}:${s.tokens}`),
        ["1102:1102", "1102:1202"],
      )
    }),
  )
})
