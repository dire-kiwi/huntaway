import assert from "node:assert/strict"
import { test } from "vite-plus/test"
import { byTask, histogram, limitRows, percentile, tokens, type CCompaction, type CTurn, type CompactSource } from "../../src/components/task/contextStatsData"

const turn = (taskId: string, at: number, n: number, cost: number | null = null, start: number | null = null): CTurn => ({
  at,
  taskId,
  tokens: n,
  startTokens: start,
  maxTokens: 1_000_000,
  cost,
})
const compaction = (taskId: string, at: number, source: CompactSource, before: number, after: number): CCompaction => ({
  at,
  taskId,
  source,
  tokens: before,
  postTokens: after,
  durationMs: null,
})

test("formats token counts", () => {
  assert.deepEqual([950, 12_400, 999_000, 1_200_000, 1_000_000].map(tokens), ["950", "12k", "999k", "1.2M", "1M"])
})

test("takes percentiles by nearest rank", () => {
  assert.deepEqual(
    [percentile([], 0.5), percentile([30, 10, 20], 0.5), percentile([1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 0.9), percentile([5], 0.99)],
    [null, 20, 9, 5],
  )
})

test("buckets turns by the context they left, with what they cost", () => {
  const b = histogram([turn("a", 1, 10_000, 0.5), turn("a", 2, 25_000, 1), turn("b", 3, 2_000_000, 2)])
  assert.deepEqual(b[0], { from: 0, to: 25_000, turns: 1, cost: 0.5 })
  assert.deepEqual(b[1], { from: 25_000, to: 50_000, turns: 1, cost: 1 })
  assert.deepEqual(b.at(-1), { from: 750_000, to: null, turns: 1, cost: 2 })
  assert.equal(
    b.reduce((n, x) => n + x.turns, 0),
    3,
  )
})

test("says how often a limit would have been passed, and what turns started past it cost", () => {
  const turns = [
    turn("a", 1, 60_000, 1, 10_000),
    turn("a", 2, 120_000, 2, 61_000),
    turn("a", 4, 130_000, 4, 121_000),
    turn("a", 6, 40_000, 8, 21_000),
    turn("b", 3, 110_000, 16, 9_000),
    turn("c", 8, 150_000, 32, 140_000),
  ]
  const r = limitRows(turns, [compaction("a", 5, "idle", 130_000, 20_000), compaction("b", 7, "auto", 900_000, 10_000)], [100_000])[0]
  assert.ok(r !== undefined)
  assert.deepEqual([r.turns, r.share, r.tasks, r.cost, r.costShare, r.compactions], [4, 4 / 6, 3, 36, 36 / 63, 1])
  const last = turns[5]
  assert.ok(last !== undefined)
  assert.equal(limitRows([last], [], [100_000])[0]?.cost, 32)
})

test("lists tasks by the biggest context they reached", () => {
  const rows = byTask([turn("a", 1, 50_000, 1), turn("a", 2, 30_000, 1), turn("b", 1, 80_000)], [compaction("c", 3, "user", 200_000, 9_000)])
  assert.deepEqual(
    rows.map((r) => [r.taskId, r.peak, r.last, r.turns, r.compactions, r.cost]),
    [
      ["c", 200_000, null, 0, 1, 0],
      ["b", 80_000, 80_000, 1, 0, 0],
      ["a", 50_000, 30_000, 2, 0, 2],
    ],
  )
})
