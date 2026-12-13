import { assert, layer } from "@effect/vitest"
import { Effect, FileSystem, Layer } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { RunId } from "@huntaway/contracts"
import type { TaskId } from "@huntaway/contracts"
import { fakeTask, TestBoard } from "@huntaway/testing"
import { DataDir } from "../platform/DataDir.ts"
import { jsonText } from "./claude/tools.ts"
import {
  assistantReply as reply,
  codexUsage as usage,
  initLine as init,
  near,
  opusSplitUsage as opusSplit,
  opusUsage as opus,
  tokenResult as result,
} from "./tests/helpers.ts"
import { TokenRepo } from "./TokenRepo.ts"
import { Tokens } from "./Tokens.ts"

const TestLive = Tokens.layer.pipe(Layer.provideMerge(TokenRepo.layer), Layer.provideMerge(TestBoard()))
const OP = "claude-opus-5-5"
const HK = "claude-haiku-5-5"
const op = (i: number, o: number, r: number, c: number, s = "s1") => result(s, { [OP]: opus(i, o, r, c) })

interface RunOptions {
  readonly lines?: ReadonlyArray<string>
  readonly exited?: boolean
  readonly cost?: number
  readonly codex?: boolean
  readonly acp?: boolean
}

const newRun = (task: TaskId, o: RunOptions = {}) =>
  Effect.gen(function* () {
    const id = RunId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    yield* (yield* SqlClient.SqlClient)`INSERT INTO runs (id, task_id, status, cost_usd, created_at) VALUES (${id}, ${task}, ${o.exited === false ? "running" : "exited"}, ${o.cost ?? 0}, '2026-11-12T00:00:00.000Z')`
    if (o.lines !== undefined) {
      const dir = (yield* DataDir).runDir(id)
      const fs = yield* FileSystem.FileSystem
      yield* fs.makeDirectory(dir, { recursive: true })
      yield* fs.writeFileString(`${dir}/out.jsonl`, o.lines.join("\n"))
      if (o.codex === true) yield* fs.writeFileString(`${dir}/codex.json`, jsonText({ model: "gpt-6.1-sol" }))
      if (o.acp === true) yield* fs.writeFileString(`${dir}/acp.json`, jsonText({ model: null }))
    }
    return id
  }).pipe(Effect.orDie)

const rows = (id: RunId) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) =>
    sql<{ readonly model: string; readonly output_tokens: number; readonly cost_usd: number | null; readonly estimated: number }>`
      SELECT model, output_tokens, cost_usd, estimated FROM token_usage WHERE run_id = ${id} ORDER BY model`.pipe(
      Effect.map((all) => all.map((r) => [r.model, r.output_tokens, r.cost_usd, r.estimated !== 0] as const)),
      Effect.orDie,
    ),
  )

const countedInDb = (outs: ReadonlyArray<ReadonlyArray<string>>, cost: number) =>
  Effect.gen(function* () {
    const task = yield* fakeTask
    const ids: Array<RunId> = []
    for (const [i, lines] of outs.entries()) ids.push(yield* newRun(task, { lines, ...(i === outs.length - 1 ? { cost } : {}) }))
    yield* (yield* Tokens).countPending(null)
    const out: Array<string> = []
    for (const id of ids) {
      const r = yield* rows(id)
      out.push(`${r.reduce((s, x) => s + x[1], 0)}:${r.some((x) => x[3])}`)
    }
    return out
  })

layer(TestLive)("Tokens", (it) => {
  it.effect("counts runs once from output or cost, scales unknown-history runs, and marks failed counts", () =>
    Effect.gen(function* () {
      const tokens = yield* Tokens
      const sql = yield* SqlClient.SqlClient
      const task = yield* fakeTask
      yield* sql`UPDATE tasks SET model = 'opus' WHERE id = ${task}`
      const first = yield* newRun(task, { lines: [op(5, 100, 1000, 1.0)] })
      const second = yield* newRun(task, { lines: [op(6, 160, 1500, 1.25)], cost: 0.25, exited: false })
      const third = yield* newRun(task, { cost: 0.75 })

      assert.strictEqual(yield* tokens.countPending(null), 2)
      yield* sql`UPDATE runs SET status = 'exited' WHERE id = ${second}`
      assert.deepStrictEqual([yield* tokens.countPending(task), yield* tokens.countPending(null)], [1, 0])
      assert.deepStrictEqual(yield* rows(first), [[OP, 100, 1.0, false]])
      assert.deepStrictEqual(yield* rows(second), [[OP, 60, 0.25, false]])
      assert.deepStrictEqual(yield* rows(third), [["opus", 0, 0.75, true]])

      const scaled = yield* newRun(yield* fakeTask, { lines: [op(10, 400, 4000, 4.0)], cost: 1.0 })
      yield* tokens.countPending(null)
      const [sr] = yield* rows(scaled)
      assert.deepStrictEqual([sr?.[1], sr?.[3], near(sr?.[2], 1.0)], [100, true, true])

      const fullTask = yield* fakeTask
      const blocked = yield* newRun(fullTask, { lines: [op(5, 100, 1000, 1.0)] })
      yield* sql`CREATE TRIGGER full BEFORE INSERT ON token_usage BEGIN SELECT RAISE(FAIL, 'database or disk is full'); END`
      assert.deepStrictEqual([yield* tokens.countPending(null), yield* tokens.countPending(null)], [1, 0])
      yield* sql`DROP TRIGGER full`
      assert.deepStrictEqual(yield* rows(blocked), [])

      const later = yield* newRun(fullTask, { lines: [op(1, 7, 10, 0.1, "s2")] })
      yield* tokens.runEnded(fullTask)
      yield* tokens.countPending(fullTask)
      assert.deepStrictEqual(yield* rows(later), [[OP, 7, 0.1, false]])
    }),
  )

  it.effect("preserves session totals across killed runs, splits cache writes, and handles Codex/ACP (HE-69)", () =>
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient
      const a = [init(), op(5, 100, 1000, 1.0)]
      assert.deepStrictEqual(yield* countedInDb([a, [init(), reply("m1", OP, 2, 40)], [init(), reply("m2", OP, 802, 30), op(9, 170, 2000, 1.5)]], 0.5), [
        "100:false",
        "40:true",
        "30:false",
      ])
      assert.deepStrictEqual(yield* countedInDb([a, [init(), reply("m1", HK, 2, 40)], [init(), op(9, 130, 2000, 1.5)]], 0.5), [
        "100:false",
        "40:true",
        "30:false",
      ])
      assert.deepStrictEqual(yield* countedInDb([a, [init(), reply("m1", OP, 2, 40)], [init(), reply("m2", OP, 900, 100), op(905, 200, 1100, 1.5)]], 0.5), [
        "100:false",
        "40:true",
        "100:false",
      ])

      const task = yield* fakeTask
      const split = yield* newRun(task, { lines: [result("s1", { [OP]: opusSplit(10, 300, 20) })] })
      const unknown = yield* newRun(task, { lines: [op(1, 10, 100, 0.1, "s2")] })
      const codex = yield* newRun(task, { lines: [usage("main", [100, 40, 10], [100, 40, 10])], codex: true })
      const acp = yield* newRun(task, {
        lines: [jsonText({ method: "huntaway/model", params: { model: "gemini-3-pro" } }), usage("sess", [100, 40, 10], [100, 40, 10])],
        acp: true,
      })
      const scaled = yield* newRun(yield* fakeTask, { lines: [result("s1", { [OP]: { ...opusSplit(400, 333, 333), costUSD: 3.0 } })], cost: 1.0 })
      yield* (yield* Tokens).countPending(null)

      const cols = (id: RunId) =>
        sql<{ readonly h: number | null; readonly m: number | null; readonly runtime: string }>`
          SELECT cache_write_1h_tokens AS h, cache_write_5m_tokens AS m, runtime FROM token_usage WHERE run_id = ${id}`.pipe(
          Effect.map((all) => all.map((r) => `${r.h}:${r.m}:${r.runtime}`)),
        )
      assert.deepStrictEqual(
        [yield* cols(split), yield* cols(unknown), yield* cols(codex), yield* cols(acp)],
        [["300:20:claude"], ["null:null:claude"], ["null:null:codex"], ["null:null:acp"]],
      )
      assert.deepStrictEqual(yield* rows(acp), [["gemini-3-pro", 10, null, false]])

      const [r] = yield* sql<{
        readonly w: number
        readonly h: number
        readonly m: number
      }>`SELECT cache_write_tokens AS w, cache_write_1h_tokens AS h, cache_write_5m_tokens AS m FROM token_usage WHERE run_id = ${scaled}`
      assert.deepStrictEqual([(r?.h ?? 0) + (r?.m ?? 0), r?.h], [r?.w, 111])
    }),
  )
})
