import { useAtomRefresh, useAtomValue } from "@effect/atom-react"
import { boardAtom, query } from "@huntaway/client"
import type { ProfileId } from "@huntaway/contracts"
import { Atom, type AsyncResult } from "effect/reactivity"
import { useMemo, useState } from "react"
import { nowMillis } from "../../../state/clock"
import { resultError, resultValue } from "../../ui"
import { isoOf } from "../../ui/dates"
import type { TokenData } from "../tokenStatsData"
import {
  activeSpans,
  activityOf,
  contextOf,
  paddedFrom,
  SCRATCH,
  tokensOf,
  totalsByTask,
  type Activity,
  type AEvent,
  type ContextData,
  type Rules,
  type RunSpan,
  type Span,
  type TaskTotals,
} from "./analytics"
import type { Range } from "./range"

export interface Target {
  readonly host: string
  readonly hostName: string
  readonly profileId: ProfileId
  readonly profile: string
}
export interface Answered<R> {
  readonly target: Target
  readonly report: R
}
interface Gathered<T> {
  readonly data: T | null
  readonly loading: boolean
}
export interface Loaded<T> extends Gathered<T> {
  readonly reload: () => void
}
export interface View {
  data: Activity
  spans: Span[]
  events: AEvent[]
  runs: RunSpan[]
  totals: Map<string, TaskTotals>
}

export const targetsAtom = Atom.family((profile: string | null) =>
  Atom.make((get): ReadonlyArray<Target> => {
    const b = get(boardAtom)
    return b.hosts
      .filter((h) => h.connected)
      .flatMap((h) =>
        b.profiles
          .filter((p) => p.host_id === h.id && (profile === null || p.name === profile))
          .map((p) => ({ host: h.id, hostName: h.name, profileId: p.id, profile: p.name })),
      )
  }),
)

export function gather<R, E, T>(
  targets: ReadonlyArray<Target>,
  atomOf: (t: Target) => Atom.Atom<AsyncResult.AsyncResult<R, E>>,
  merge: (answered: ReadonlyArray<Answered<R>>, errors: Array<string>) => T,
): Atom.Atom<Gathered<T>> {
  return Atom.readable(
    (get): Gathered<T> => {
      const results = targets.map((target) => ({ target, result: get(atomOf(target)) }))
      const loading = results.some((r) => r.result.waiting || r.result._tag === "Initial")
      if (results.some((r) => r.result._tag === "Initial")) return { data: null, loading }
      const answered: Array<Answered<R>> = []
      const errors: Array<string> = []
      for (const { target, result } of results) {
        const error = resultError(result)
        const report = resultValue(result)
        if (error !== null) errors.push(`${target.hostName}: ${error}`)
        else if (report !== undefined) answered.push({ target, report })
      }
      return { data: merge(answered, errors), loading }
    },
    (refresh) => {
      for (const t of targets) refresh(atomOf(t))
    },
  )
}

const notGathered: Atom.Atom<Gathered<never>> = Atom.make({ data: null, loading: false })

interface Key {
  readonly from: number
  readonly to: number
  readonly targets: ReadonlyArray<Target>
}

const activityAtom = Atom.family((key: Key & { readonly idleMin: number }) =>
  gather(
    key.targets,
    (t) => query("analytics.report", t.host, { profile_id: t.profileId, from: isoOf(paddedFrom(key.from, key)), to: isoOf(key.to) }),
    (answered, errors) => activityOf(key.from, key.to, answered, errors, nowMillis()),
  ),
)
const contextAtom = Atom.family((key: Key) =>
  gather(
    key.targets,
    (t) => query("analytics.contextStats", t.host, { profile_id: t.profileId, from: isoOf(key.from), to: isoOf(key.to) }),
    (answered, errors) => contextOf(key.from, key.to, answered, errors),
  ),
)
const tokensAtom = Atom.family((key: Key) =>
  gather(
    key.targets,
    (t) => query("analytics.tokenStats", t.host, { profile_id: t.profileId, from: isoOf(key.from), to: isoOf(key.to) }),
    (answered, errors) => tokensOf(key.from, key.to, answered, errors),
  ),
)

export function useGathered<T>(atom: Atom.Atom<Gathered<T>>): Gathered<T> {
  const got = useAtomValue(atom)
  const [last, setLast] = useState<T | null>(null)
  if (got.data !== null && got.data !== last) setLast(got.data)
  return { data: got.data ?? last, loading: got.loading }
}

function useShownReport<T>(atom: Atom.Atom<Gathered<T>>, enabled: boolean): Loaded<T> {
  const shown = enabled ? atom : notGathered
  return { ...useGathered(shown), reload: useAtomRefresh(shown) }
}

export function useActivity(range: Range, rules: Rules, enabled: boolean): Loaded<Activity> {
  return useShownReport(activityAtom({ from: range.from, to: range.to, idleMin: rules.idleMin, targets: useAtomValue(targetsAtom(null)) }), enabled)
}
export function useContext(range: Range, profile: string | null, enabled: boolean): Loaded<ContextData> {
  return useShownReport(contextAtom({ from: range.from, to: range.to, targets: useAtomValue(targetsAtom(profile)) }), enabled)
}
export function useTokens(range: Range, profile: string | null, enabled: boolean): Loaded<TokenData> {
  return useShownReport(tokensAtom({ from: range.from, to: range.to, targets: useAtomValue(targetsAtom(profile)) }), enabled)
}

export function useView(data: Activity | null, rules: Rules, profile: string | null, project: string): View | null {
  return useMemo(() => {
    if (!data) return null
    const keep = (id: string) =>
      (profile === null || data.tasks[id]?.profile === profile) && (project === "all" || (data.tasks[id]?.projectId ?? SCRATCH) === project)
    const spans = activeSpans(data, rules).filter((s) => keep(s.taskId))
    const events = data.events.filter((e) => e.at >= data.from && e.at < data.to && keep(e.taskId))
    const runs = data.runs.filter((r) => keep(r.taskId))
    return { data, spans, events, runs, totals: totalsByTask(events, spans, runs) }
  }, [data, rules, profile, project])
}
