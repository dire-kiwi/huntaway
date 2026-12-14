import { assert, describe, it } from "@effect/vitest"
import { jsonText as json } from "../claude/tools.ts"
import {
  assistantReply as reply,
  codexUsage as usage,
  initLine as init,
  near,
  opusSplitUsage as opusSplit,
  opusUsage as opus,
  tokenResult as result,
} from "../tests/helpers.ts"
import { countAcp, countClaude, countCodex } from "./count.ts"
import type { Before, Counted, Earlier } from "./count.ts"
import { counts, writeSplit } from "./counts.ts"
import type { ByModel, Counts } from "./counts.ts"

const OP = "claude-opus-5-5"
const HK = "claude-haiku-5-5"
const none: Earlier = () => null
const clone = (b: Before): Before => structuredClone(b)
const model = (m: ByModel, name: string): Counts => m[name] ?? assert.fail(`no ${name} in ${json(m)}`)
const opOut = (c: Counted) => model(c.models, OP).output
const op = (i: number, o: number, r: number, c: number, s = "s1") => result(s, { [OP]: opus(i, o, r, c) })
const opSplit = (o: number, h: number, m: number) => result("s1", { [OP]: opusSplit(o, h, m) })
const fromSnap = (c: Counted, key = "s1"): Earlier => {
  const snap = structuredClone(c.snapshot)
  return (s) => (s === key ? { totals: structuredClone(snap), tail: {} } : null)
}
const oldSnapshot: Earlier = () => ({
  totals: { [OP]: counts({ input: 1, output: 10, cache_read: 100, cache_write: 320, reasoning: 1, cost: 0.1 }) },
  tail: {},
})
const msg = (id: string, w1h: number, w5m: number) =>
  json({
    type: "assistant",
    message: {
      id,
      model: OP,
      usage: {
        input_tokens: 1,
        output_tokens: 5,
        cache_read_input_tokens: 10,
        cache_creation_input_tokens: w1h + w5m,
        cache_creation: { ephemeral_1h_input_tokens: w1h, ephemeral_5m_input_tokens: w5m },
      },
    },
  })
const inTurn = (runs: ReadonlyArray<ReadonlyArray<string>>): Array<Counted> => {
  let before: Before | null = null
  return runs.map((lines) => {
    const prev = before
    const c = countClaude(lines, () => (prev === null ? null : clone(prev)))
    if (Object.keys(c.snapshot).length > 0) before = { totals: structuredClone(c.snapshot), tail: structuredClone(c.tail) }
    return c
  })
}
const outputs = (counted: ReadonlyArray<Counted>) => counted.map(opOut)
const splitOf = (lines: ReadonlyArray<string>, earlier: Earlier = none) => writeSplit(model(countClaude(lines, earlier).models, OP))
const acpRun = (i: number, c: number, o: number) => [
  json({ method: "thread/started", params: { thread: { id: "S" } } }),
  json({ method: "huntaway/model", params: { threadId: "S", model: "gemini" } }),
  usage("S", [i, c, o], [i, c, o]),
]

describe("countClaude and countCodex", () => {
  it("counts Claude session deltas, resumes, resets, and 1h/5m cache write splits", () => {
    const c = countClaude(
      [
        init(),
        `{"type":"assistant","message":{"usage":{"output_tokens":3}}}`,
        op(5, 100, 1000, 1.0),
        json({ type: "result", subtype: "error_during_execution", session_id: "s1", modelUsage: {} }),
        result("s1", { [OP]: opus(7, 150, 3000, 1.5), [HK]: opus(1, 2, 0, 0.01) }),
      ],
      none,
    )
    assert.deepStrictEqual(model(c.models, OP), counts({ input: 7, output: 150, cache_read: 3000, cache_write: 10, reasoning: 1, cost: 1.5 }))
    assert.deepStrictEqual([model(c.models, HK).output, c.session, model(c.snapshot, OP).output], [2, "s1", 150])

    const earlier = fromSnap(c)
    const next = countClaude([result("s1", { [OP]: opus(9, 200, 4000, 2.0), [HK]: opus(1, 2, 0, 0.01) })], earlier)
    const nOp = model(next.models, OP)
    assert.deepStrictEqual([nOp.output, nOp.cache_read, near(nOp.cost, 0.5), HK in next.models], [50, 1000, true, false])
    assert.deepStrictEqual([opOut(countClaude([op(1, 10, 100, 0.1, "s2")], earlier)), opOut(countClaude([op(1, 20, 100, 0.2)], earlier))], [10, 20])

    const sp = countClaude([opSplit(10, 300, 20)], none)
    assert.deepStrictEqual(writeSplit(model(sp.models, OP)), [300, 20])
    assert.deepStrictEqual(splitOf([opSplit(20, 350, 70)], fromSnap(sp)), [50, 50])
    assert.deepStrictEqual([splitOf([op(1, 10, 100, 0.1)]), splitOf([opSplit(20, 350, 70)], oldSnapshot)], [null, null])
    assert.deepStrictEqual(splitOf([opSplit(10, 300, 20), msg("m1", 40, 0), msg("m1", 40, 0), msg("m2", 0, 7)]), [340, 27])
  })

  it("counts Codex per-thread deltas, rollbacks, subagent models, and ACP zero-based runs", () => {
    const c = countCodex(
      [
        json({ method: "thread/started", params: { thread: { id: "main" } } }),
        json({ method: "huntaway/model", params: { threadId: "main", model: "gpt-6.1-sol" } }),
        usage("main", [100, 40, 10], [100, 40, 10]),
        usage("main", [300, 200, 30], [200, 160, 20]),
        usage("child", [50, 0, 5], [50, 0, 5]),
      ],
      "codex",
      none,
    )
    const m = model(c.models, "gpt-6.1-sol")
    assert.deepStrictEqual([m.input, m.cache_read, m.output, model(c.snapshot, "main").output], [150, 200, 35, 30])

    const snap = structuredClone(c.snapshot)
    const earlier: Earlier = (t) => (t in snap ? { totals: structuredClone(snap), tail: {} } : null)
    const next = countCodex([usage("main", [300, 200, 30], [200, 160, 20]), usage("main", [400, 250, 40], [100, 50, 10])], "gpt-6.1-sol", earlier)
    const rolled = [usage("main", [120, 0, 12], [20, 0, 2])]
    assert.deepStrictEqual(
      [
        model(next.models, "gpt-6.1-sol").output,
        model(countCodex(rolled, "m", earlier).models, "m").output,
        model(countCodex(rolled, "m", none).models, "m").output,
      ],
      [10, 2, 2],
    )

    const sub = countCodex(
      [
        json({ method: "huntaway/model", params: { threadId: "main", model: "gpt-6.1-sol" } }),
        json({
          method: "item/started",
          params: { threadId: "main", item: { type: "collabAgentToolCall", tool: "spawnAgent", receiverThreadIds: ["child"], model: "gpt-6-luna" } },
        }),
        json({
          method: "item/started",
          params: { threadId: "main", item: { type: "subAgentActivity", kind: "started", agentThreadId: "hosted", model: "gpt-6-astra" } },
        }),
        usage("main", [100, 0, 10], [100, 0, 10]),
        usage("child", [1000, 0, 200], [1000, 0, 200]),
        usage("hosted", [50, 0, 7], [50, 0, 7]),
        usage("other", [20, 0, 3], [20, 0, 3]),
      ],
      "codex",
      none,
    )
    assert.deepStrictEqual(
      Object.entries(sub.models).map(([k, n]) => `${k}:${n.output}`),
      ["gpt-6-astra:7", "gpt-6-luna:200", "gpt-6.1-sol:13"],
    )

    const acp2 = model(countAcp(acpRun(8000, 2000, 2000), "acp").models, "gemini")
    assert.deepStrictEqual([countAcp(acpRun(5000, 0, 1000), "acp").runtime, acp2.input, acp2.cache_read, acp2.output], ["acp", 6000, 2000, 2000])
  })

  it("estimates Claude runs without results and reconciles kept vs lost tails on resume", () => {
    const noRes = countClaude(
      [init(), reply("m1", OP, 1200, 10), reply("m1", OP, 1200, 300), reply("m2", HK, 50, 5, "toolu_1"), reply("m3", "<synthetic>", 0, 0)],
      none,
    )
    assert.deepStrictEqual(
      [Object.entries(noRes.models).map(([k, n]) => `${k}:${n.input}:${n.output}`), noRes.estimated, noRes.session, model(noRes.tail, OP).output],
      [[`${HK}:50:5`, `${OP}:1200:300`], true, "s1", 300],
    )

    const afterRes = countClaude([init(), reply("m1", OP, 5, 100), op(5, 100, 1000, 1.0), reply("m2", OP, 2, 40)], none)
    assert.deepStrictEqual([opOut(afterRes), model(afterRes.snapshot, OP).output, model(afterRes.tail, OP).output], [140, 140, 40])
    const before: Before = { totals: structuredClone(afterRes.snapshot), tail: structuredClone(afterRes.tail) }
    const earlier: Earlier = () => clone(before)
    const kept1 = countClaude([reply("m3", OP, 802, 30), op(9, 170, 2000, 1.5)], earlier)
    const lost1 = countClaude([op(9, 130, 2000, 1.5)], earlier)
    assert.deepStrictEqual([opOut(kept1), kept1.estimated, opOut(lost1), lost1.estimated], [30, false, 30, false])

    const a = [init(), op(5, 100, 1000, 1.0)]
    const b = [init(), reply("m1", OP, 2, 40)]
    assert.deepStrictEqual(outputs(inTurn([a, b, [init(), reply("m3", OP, 802, 30), op(9, 170, 2000, 1.5)]])), [100, 40, 30])
    const lostSeq = inTurn([a, b, [init(), op(9, 130, 2000, 1.5)]])
    assert.deepStrictEqual([outputs(lostSeq), near(model(lostSeq[2]?.models ?? {}, OP).cost, 0.5)], [[100, 40, 30], true])

    const b2 = [init(), reply("m2", OP, 1, 20)]
    for (const last of [
      [init(), reply("m3", OP, 701, 30), op(9, 190, 2000, 1.5)],
      [init(), op(9, 130, 2000, 1.5)],
    ]) {
      const all = inTurn([a, b, b2, last])
      assert.deepStrictEqual([outputs(all), model(all[2]?.tail ?? {}, OP).output], [[100, 40, 20, 30], 60])
    }

    const hkLost = inTurn([a, [init(), reply("m1", HK, 2, 40)], [init(), op(9, 130, 2000, 1.5)]])
    assert.deepStrictEqual(
      [
        model(hkLost[1]?.models ?? {}, HK).output,
        Object.entries(hkLost[2]?.models ?? {}).map(([k, n]) => `${k}:${n.output}`),
        near(model(hkLost[2]?.models ?? {}, OP).cost, 0.5),
      ],
      [40, [`${OP}:30`], true],
    )

    const lost3 = [init(), reply("m2", OP, 900, 100), op(905, 200, 1100, 1.5)]
    const kept3 = [init(), reply("m2", OP, 900, 100), op(907, 240, 1200, 1.5)]
    for (const last of [lost3, kept3]) {
      const counted = inTurn([a, b, last])
      assert.deepStrictEqual([outputs(counted), counted[2]?.estimated, near(model(counted[2]?.models ?? {}, OP).cost, 0.5)], [[100, 40, 100], false, true])
    }
    const unsure = inTurn([a, b, [init(), reply("m2", OP, 600, 100), op(905, 200, 1100, 1.5)]])
    assert.deepStrictEqual([model(unsure[2]?.models ?? {}, OP).output, unsure[2]?.estimated], [60, true])
  })
})
