import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, Schema } from "effect"
import type { SyncEntry, SyncLost } from "@huntaway/contracts"
import { canon, mergeEntry, parseEntries } from "./merge.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const entry = (value: unknown, vv: Record<string, number>, at: string, by: string, lost: Array<SyncLost> = []): SyncEntry => ({
  name: "global/default_model",
  value,
  vv,
  changed_at: at,
  changed_by: by,
  since: "",
  lost,
})
const changed = (e: SyncEntry, change: Readonly<Record<string, unknown>>): SyncEntry => Object.assign({}, e, change)
const lost = (value: unknown, by: string, at: string): SyncLost => ({ value, by, at, since: "" })
const [T1, T2, T3] = ["2026-11-11T10:00:00.000Z", "2026-11-11T11:00:00.000Z", "2026-11-11T12:00:00.000Z"]
const merged = (entries: ReadonlyArray<SyncEntry>) => entries.reduce<SyncEntry | null>((m, e) => mergeEntry(m, e), null)

describe("settings sync's merge", () => {
  it("an entry that has seen the other's changes is kept: catching up is not a conflict", () => {
    const [old, newer, behind] = [entry("opus", { a: 1 }, T1, "a"), entry("sonnet", { a: 2, b: 1 }, T2, "b"), entry("haiku", { a: 1 }, T3, "a")]
    is(mergeEntry(old, newer), newer)
    is(mergeEntry(newer, old), newer)
    is(mergeEntry(newer, structuredClone(newer)), newer)
    is(mergeEntry(null, old), old)
    is(mergeEntry(behind, newer), newer)
  })
  it("two changes made apart: the later wins, and the value that lost is kept", () => {
    const [a, b] = [entry("opus", { a: 2, b: 1 }, T2, "a"), entry("sonnet", { a: 1, b: 2 }, T3, "b")]
    const m = mergeEntry(a, b)
    eq(m, entry("sonnet", { a: 2, b: 2 }, T3, "b", [lost("opus", "a", T2)]))
    eq(mergeEntry(b, a), m)
    is(mergeEntry(m, a), m)
    is(mergeEntry(m, b), m)
    is(mergeEntry(entry("opus", { a: 2 }, T2, "a"), entry("sonnet", { b: 2 }, T2, "b")).value, "sonnet")
    eq(mergeEntry(entry("opus", { a: 2 }, T2, "a"), entry("opus", { b: 2 }, T3, "b")), entry("opus", { a: 2, b: 2 }, T3, "b"))
    const next = entry("haiku", { a: 3, b: 2 }, T3, "a")
    is(mergeEntry(m, next), next)
  })
  it("hosts end up with the same entry whatever order they merge in", () => {
    const es = [
      entry("opus", { a: 1 }, T1, "a"),
      entry("sonnet", { b: 1 }, T3, "b"),
      entry("haiku", { c: 1 }, T2, "c"),
      entry("sonnet", { d: 1 }, "", "d"),
    ] as const
    const results = ["0123", "3210", "1302", "2031"].map((o) => merged(o.split("").flatMap((i) => es[Number(i)] ?? [])))
    results.push(mergeEntry(mergeEntry(es[0], es[1]), mergeEntry(es[2], es[3])))
    for (const r of results) eq(r, results[0])
    eq([results[0]?.value, results[0]?.vv], ["sonnet", { a: 1, b: 1, c: 1, d: 1 }])
    eq(
      results[0]?.lost.map((l) => l.value),
      ["haiku", "opus"],
    )
  })
  it("of two values from before sync, the one whose host began to sync first wins, whatever the ids", () => {
    const first = changed(entry("opus", { a: 1 }, "", "a"), { since: T1 })
    for (const other of [changed(entry("haiku", { z: 1 }, "", "z"), { since: T2 }), changed(entry("haiku", { 0: 1 }, "", "0"), { since: T2 })]) {
      const m = mergeEntry(first, other)
      eq([m.value, m.since, mergeEntry(other, first)], ["opus", T1, m])
      eq(
        m.lost.map((l) => `${String(l.value)}@${l.since}`),
        [`haiku@${T2}`],
      )
    }
    is(mergeEntry(first, entry("fable", { z: 2 }, T3, "z")).value, "fable")
  })
  it.effect("entries from another host are checked", () =>
    Effect.gen(function* () {
      const ok = entry("opus", { a: 1 }, T1, "a")
      eq(yield* parseEntries([ok]), [ok])
      for (const bad of [{ vv: { a: -1 } }, { vv: [] }, { changed_at: "tomorrow" }, { name: "" }, { lost: [{}] }]) {
        const b = changed(ok, bad)
        assert.isTrue(Exit.isFailure(yield* Effect.exit(parseEntries([b]))), canon(b))
      }
      assert.isTrue(Exit.isFailure(yield* Effect.exit(parseEntries({}))))
    }),
  )
  it("canonical JSON sorts keys at every level and leaves undefined out", () => {
    eq(
      [canon({ b: [1, { d: "x", c: null }], a: true, u: undefined }), canon(undefined), canon('a "quoted"\nline')],
      ['{"a":true,"b":[1,{"c":null,"d":"x"}]}', "null", '"a \\"quoted\\"\\nline"'],
    )
  })
})

const Host = Schema.Literals(["a", "b", "c"])
const Count = Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 2 }))
const History = Schema.Struct({ a: Count, b: Count, c: Count, last: Host })
const [VALUES, TIMES, SINCES] = [
  ["opus", "sonnet", "haiku"],
  ["", T1, T2, T3],
  [T1, T2],
] as const

const ofHistory = (h: typeof History.Type): SyncEntry | null => {
  const vv: Record<string, number> = {}
  for (const host of ["a", "b", "c"] as const) if (h[host] > 0) vv[host] = h[host]
  const by = vv[h.last] === undefined ? Object.keys(vv)[0] : h.last
  if (by === undefined) return null
  const k = h.a * 9 + h.b * 3 + h.c + (by === "a" ? 0 : by === "b" ? 27 : 54)
  const at = TIMES[k % TIMES.length] ?? ""
  return {
    name: "global/default_model",
    value: VALUES[k % VALUES.length],
    vv,
    changed_at: at,
    changed_by: by,
    since: at === "" ? (SINCES[k % 2] ?? "") : "",
    lost: [],
  }
}
const Apart = Schema.Struct({ host: Host, n: Count, value: Schema.Literals(VALUES), at: Schema.Literals(TIMES), since: Schema.Literals(SINCES) })
const ofApart = (c: typeof Apart.Type, i: number): SyncEntry => ({
  name: "global/default_model",
  value: c.value,
  vv: { [`${c.host}${i}`]: c.n + 1 },
  changed_at: c.at,
  changed_by: `${c.host}${i}`,
  since: c.at === "" ? c.since : "",
  lost: [],
})

describe("settings sync's merge, as properties", () => {
  it.prop("merging an entry with itself changes nothing", { h: History }, ({ h }) => {
    const e = ofHistory(h)
    return e === null || mergeEntry(e, structuredClone(e)) === e
  })
  it.prop("merging is commutative", { x: History, y: History }, ({ x, y }) => {
    const [a, b] = [ofHistory(x), ofHistory(y)]
    return a === null || b === null || canon(mergeEntry(a, b)) === canon(mergeEntry(b, a))
  })
  it.prop("merging what was merged again changes nothing", { x: History, y: History }, ({ x, y }) => {
    const [a, b] = [ofHistory(x), ofHistory(y)]
    if (a === null || b === null) return true
    const m = mergeEntry(a, b)
    return mergeEntry(m, a) === m && mergeEntry(m, b) === m
  })
  it.prop("changes made apart merge to one entry in any grouping and order", { x: Apart, y: Apart, z: Apart }, ({ x, y, z }) => {
    const [a, b, c] = [ofApart(x, 0), ofApart(y, 1), ofApart(z, 2)]
    const all = [
      mergeEntry(mergeEntry(a, b), c),
      mergeEntry(a, mergeEntry(b, c)),
      mergeEntry(mergeEntry(c, a), b),
      mergeEntry(b, mergeEntry(c, a)),
      mergeEntry(mergeEntry(b, c), a),
    ].map(canon)
    return all.every((m) => m === all[0])
  })
})
