import { compare, newerThan, olderThan, parseVersion } from "./semver.ts"
import type { Semver } from "./semver.ts"

export interface Installed {
  readonly current: string | null
  readonly previous: string | null
  readonly staged: string | null
  readonly trying: string | null
  readonly bad: ReadonlyArray<string>
  readonly other: Readonly<Record<string, unknown>>
}

export const emptyInstalled: Installed = { current: null, previous: null, staged: null, trying: null, bad: [], other: {} }

const str = (x: unknown) => (typeof x === "string" ? x : null)
const KNOWN = new Set(["current", "previous", "staged", "trying", "bad"])

export const fromRecord = (r: Readonly<Record<string, unknown>>): Installed => ({
  current: str(r["current"]),
  previous: str(r["previous"]),
  staged: str(r["staged"]),
  trying: str(r["trying"]),
  bad: Array.isArray(r["bad"]) ? r["bad"].filter((b): b is string => typeof b === "string") : [],
  other: Object.fromEntries(Object.entries(r).filter(([k]) => !KNOWN.has(k))),
})

export const toRecord = (s: Installed): Record<string, unknown> => ({
  current: s.current,
  previous: s.previous,
  staged: s.staged,
  trying: s.trying,
  bad: [...s.bad],
  ...Object.fromEntries(
    Object.keys(s.other)
      .toSorted()
      .map((k) => [k, s.other[k]]),
  ),
})

export const sameInstalled = (a: Installed, b: Installed) =>
  a.current === b.current &&
  a.previous === b.previous &&
  a.staged === b.staged &&
  a.trying === b.trying &&
  a.other === b.other &&
  a.bad.length === b.bad.length &&
  a.bad.every((v, i) => b.bad[i] === v)

export const isBad = (s: Installed, v: string) => s.bad.includes(v)
const withBad = (s: Installed, v: string): Installed => (isBad(s, v) ? s : { ...s, bad: [...s.bad, v] })

export const settled = (s: Installed, v: string): Installed => {
  const next: Installed = s.trying === v ? { ...s, previous: s.current !== v ? s.current : s.previous, trying: null, current: v } : { ...s, current: v }
  if (next.staged === null) return next
  const running = parseVersion(v)
  const sv = parseVersion(next.staged)
  const drop = sv === null || (running !== null && compare(sv, running) <= 0) || isBad(next, next.staged)
  return drop ? { ...next, staged: null } : next
}

export const chooseAtStartup = (
  s: Installed,
  running: Semver,
  complete: (v: string) => boolean,
): { readonly next: Installed; readonly pick: string | null; readonly failed: string | null } => {
  const failed = s.trying
  let next: Installed = failed === null ? { ...s, trying: null } : withBad({ ...s, trying: null }, failed)
  const ok = (v: string | null): v is string => v !== null && !isBad(next, v) && newerThan(v, running) && complete(v)
  const pick = ok(next.current) ? next.current : ok(next.previous) ? next.previous : null
  if (pick !== null && pick !== next.current) next = { ...next, current: pick, previous: null }
  return { next: { ...next, trying: pick }, pick, failed }
}

export const superseded = (s: Installed, running: Semver): Installed => ({
  ...s,
  current: olderThan(s.current, running) ? null : s.current,
  previous: olderThan(s.previous, running) ? null : s.previous,
})

export const rolledBack = (s: Installed, current: string, previous: string | null): Installed => ({
  ...withBad(s, current),
  current: previous,
  previous: null,
  trying: s.trying === current ? null : s.trying,
})

export const notRolledBack = (s: Installed, old: Installed, current: string, previous: string | null): Installed => ({
  ...s,
  bad: isBad(old, current) ? s.bad : s.bad.filter((b) => b !== current),
  current: s.current === previous ? old.current : s.current,
  previous: s.previous === null ? old.previous : s.previous,
  trying: old.trying === current && s.trying === null ? old.trying : s.trying,
})

export const kept = (s: Installed): ReadonlyArray<string> => [s.current, s.previous, s.staged, s.trying].filter((v): v is string => v !== null)

export const toPrune = (entries: ReadonlyArray<{ readonly name: string; readonly dir: boolean }>, s: Installed): ReadonlyArray<string> => {
  const keep = kept(s)
  return entries
    .filter((e) => e.name !== "state.json" && !keep.includes(e.name) && (e.dir || (e.name.startsWith("state.json.") && e.name.endsWith(".tmp"))))
    .map((e) => e.name)
}
