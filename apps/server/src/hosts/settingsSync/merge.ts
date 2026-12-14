import { Effect, Result, Schema } from "effect"
import { Invalid, SyncEntry } from "@huntaway/contracts"
import type { SyncLost } from "@huntaway/contracts"

export type Vv = Readonly<Record<string, number>>

export const MAX_LOST = 10
export const MAX_ENTRIES = 5000
export const MAX_VALUE = 256 * 1024
export const MAX_NAME = 500
export const MAX_HOST = 200

const jsonText = Schema.encodeResult(Schema.fromJsonString(Schema.Unknown))
const jsonValue = Schema.decodeUnknownResult(Schema.fromJsonString(Schema.Unknown))
const scalar = (v: string | number | boolean): string => Result.getOrElse(jsonText(v), () => "null")

export const canon = (v: unknown): string => {
  if (v === null || v === undefined) return "null"
  if (typeof v === "string" || typeof v === "number" || typeof v === "boolean") return scalar(v)
  if (Array.isArray(v)) return `[${v.map(canon).join(",")}]`
  if (typeof v !== "object") return "null"
  const kept = Object.entries(v)
    .filter(([, x]) => x !== undefined)
    .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
  return `{${kept.map(([k, x]) => `${scalar(k)}:${canon(x)}`).join(",")}}`
}

export const parseJson = (text: string): unknown => Result.getOrElse(jsonValue(text), () => null)

const covers = (a: Vv, b: Vv): boolean => Object.entries(b).every(([host, n]) => (a[host] ?? 0) >= n)
const join = (a: Vv, b: Vv): Vv => Object.fromEntries([...Object.keys(a), ...Object.keys(b)].toSorted().map((h) => [h, Math.max(a[h] ?? 0, b[h] ?? 0)]))

type Stamp = { readonly value: unknown; readonly by: string; readonly at: string; readonly since?: string | undefined }
const later = (a: Stamp, b: Stamp): boolean => {
  if (a.at !== b.at) return a.at > b.at
  const [sa, sb] = [a.since || "9", b.since || "9"]
  if (a.at === "" && sa !== sb) return sa < sb
  return a.by !== b.by ? a.by > b.by : canon(a.value) >= canon(b.value)
}

const lostTo = (winner: unknown, all: ReadonlyArray<SyncLost>): Array<SyncLost> => {
  const won = canon(winner)
  const byValue = new Map<string, SyncLost>()
  for (const l of all) {
    const k = canon(l.value)
    if (k === won) continue
    const have = byValue.get(k)
    if (have === undefined || later(l, have)) byValue.set(k, l)
  }
  return [...byValue.values()].toSorted((a, b) => (later(a, b) ? -1 : 1)).slice(0, MAX_LOST)
}

const stamp = (e: SyncEntry): SyncLost => ({ value: e.value, by: e.changed_by, at: e.changed_at, since: e.since })
const keyOf = (e: SyncEntry) => canon([e.value, e.vv, e.changed_at, e.changed_by, e.since, e.lost])

export const mergeEntry = (local: SyncEntry | null, incoming: SyncEntry): SyncEntry => {
  if (local === null) return incoming
  const ours = covers(local.vv, incoming.vv)
  const theirs = covers(incoming.vv, local.vv)
  if (ours !== theirs) return ours ? local : incoming
  const [w, l] = later(stamp(local), stamp(incoming)) ? [local, incoming] : [incoming, local]
  const merged: SyncEntry = {
    name: local.name,
    value: w.value,
    vv: join(local.vv, incoming.vv),
    changed_at: w.changed_at,
    changed_by: w.changed_by,
    since: w.since,
    lost: lostTo(w.value, [...w.lost, ...l.lost, stamp(l)]),
  }
  return keyOf(merged) === keyOf(local) ? local : merged
}

const TIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/
const isTime = (t: string) => t === "" || TIME.test(t)
const isHost = (h: string) => h !== "" && h.length <= MAX_HOST

export const entriesProblem = (entries: ReadonlyArray<SyncEntry>): string | null => {
  if (entries.length > MAX_ENTRIES) return `at most ${MAX_ENTRIES} entries`
  for (const e of entries) {
    if (e.name === "" || e.name.length > MAX_NAME) return "an entry needs a name"
    const bad = (what: string) => `${e.name}: ${what}`
    if (!Object.entries(e.vv).every(([h, n]) => isHost(h) && Number.isSafeInteger(n) && n >= 1)) return bad("vv must be an object of counters by host id")
    if (!isTime(e.changed_at) || !isHost(e.changed_by)) return bad("changed_at must be a time and changed_by a host id")
    if (!isTime(e.since)) return bad("since must be a time")
    if (canon(e.value).length > MAX_VALUE) return bad("its value is too long")
    if (e.lost.length > MAX_LOST) return bad(`lost must be a list of at most ${MAX_LOST}`)
    if (!e.lost.every((l) => isTime(l.at) && isTime(l.since ?? "") && isHost(l.by) && canon(l.value).length <= MAX_VALUE))
      return bad("lost must be a list of {value, by, at}")
  }
  return null
}

const tidy = (e: SyncEntry): SyncEntry => ({
  name: e.name,
  value: e.value ?? null,
  vv: e.vv,
  changed_at: e.changed_at,
  changed_by: e.changed_by,
  since: e.since,
  lost: e.lost.map((l) => ({ value: l.value ?? null, by: l.by, at: l.at, since: l.since ?? "" })),
})

const decodeEntries = Schema.decodeUnknownEffect(Schema.Array(SyncEntry))

export const checkEntries = (entries: ReadonlyArray<SyncEntry>): Effect.Effect<ReadonlyArray<SyncEntry>, Invalid> => {
  const problem = entriesProblem(entries)
  return problem === null ? Effect.succeed(entries.map(tidy)) : Effect.fail(new Invalid({ field: "entries", reason: problem }))
}

export const parseEntries = (input: unknown): Effect.Effect<ReadonlyArray<SyncEntry>, Invalid> =>
  decodeEntries(input).pipe(
    Effect.mapError(() => new Invalid({ field: "entries", reason: "entries must be a list of {name, value, vv, changed_at, changed_by, since, lost}" })),
    Effect.flatMap(checkEntries),
  )
