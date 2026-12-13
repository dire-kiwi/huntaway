import { Context, DateTime, Effect, Layer, Option } from "effect"
import { Invalid, NotFound, Timestamp } from "@huntaway/contracts"
import type { AnalyticsReport, AnalyticsTask, ProfileId, ReviewRow, RoundRow, UsageTask } from "@huntaway/contracts"
import { DEFAULT_START } from "../prompts/projectDefaults.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import type { UserMessageData } from "../threads/ThreadReaders.ts"
import { AnalyticsRepo } from "./AnalyticsRepo.ts"

export const START_TEXT = DEFAULT_START
export const MERGE_PREFIX = 'The user moved this task to "Ready for merge"'
export const TEXT_LIMIT = 280

export const classify = (d: Pick<UserMessageData, "text" | "auto" | "from_agent" | "start">): "prompt" | "start" | "merge" | null =>
  d.from_agent ? null : !d.auto ? "prompt" : d.start || d.text === START_TEXT ? "start" : d.text.startsWith(MERGE_PREFIX) ? "merge" : null

export const clip = (text: string): string => {
  const cs = Array.from(text)
  return cs.length > TEXT_LIMIT ? `${cs.slice(0, TEXT_LIMIT).join("").trimEnd()}…` : text
}

const RFC3339 = /^(\d{4}-\d{2}-\d{2})[Tt ](\d{2}:\d{2}:\d{2})(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/

export const parseTs = (s: string): string | null => {
  const m = RFC3339.exec(s)
  if (!m) return null
  const frac = m[3] === undefined ? "" : m[3].slice(0, 4).padEnd(4, "0")
  return Option.match(DateTime.make(`${m[1]}T${m[2]}${frac}${(m[4] ?? "Z").toUpperCase()}`), { onNone: () => null, onSome: DateTime.formatIso })
}

const byteOrder = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0)

export const reviewRounds = (
  subs: ReadonlyArray<{ readonly task: string; readonly rows: ReadonlyArray<{ readonly round: string; readonly verdict: string; readonly serious: number }> }>,
): [Array<RoundRow>, Map<string, number>] => {
  const rounds: Array<{ task_id: string; round: number; at: string; verdict: string; serious: number; reviewers: number }> = []
  const numbers = new Map<string, number>()
  for (const { task, rows } of subs) {
    let n = 0
    for (const { round, verdict, serious } of rows) {
      let r = rounds.at(-1)
      if (!r || r.task_id !== task || r.at !== round) rounds.push((r = { task_id: task, round: ++n, at: round, verdict: "pass", serious: 0, reviewers: 0 }))
      r.reviewers++
      r.serious += serious
      if (verdict === "issues") r.verdict = "issues"
      numbers.set(`${task}\u0000${round}`, r.round)
    }
  }
  return [rounds, numbers]
}

export class Analytics extends Context.Service<Analytics>()("huntaway-server/analytics/Analytics", {
  make: Effect.gen(function* () {
    const repo = yield* AnalyticsRepo
    const readers = yield* ThreadReaders

    const range = Effect.fnUntraced(function* (profile: ProfileId, from: string, to: string) {
      const f = parseTs(from)
      if (f === null) return yield* new Invalid({ field: "from", reason: "from must be an RFC 3339 time" })
      const t = parseTs(to)
      if (t === null) return yield* new Invalid({ field: "to", reason: "to must be an RFC 3339 time" })
      if (!(yield* repo.profileExists(profile))) return yield* new NotFound({ what: "profile", id: profile })
      return [f, t] as const
    })

    const tasksAndProjects = Effect.fnUntraced(function* (profile: ProfileId, ids: ReadonlyArray<string>) {
      const tasks: Array<AnalyticsTask> = []
      for (const id of [...new Set(ids)].toSorted(byteOrder)) {
        const t = yield* repo.task(id)
        if (t !== null) tasks.push(t)
      }
      return [tasks, yield* repo.projects(profile)] as const
    })

    const report = Effect.fn("Analytics.report")(function* (profile: ProfileId, fromText: string, toText: string) {
      const [from, to] = yield* range(profile, fromText, toText)
      const owner = new Map((yield* repo.owners(profile)).map((r) => [r.id, r.owner]))
      const events: Array<AnalyticsReport["events"][number]> = []
      for (const m of yield* readers.userMessagesBetween(profile, Timestamp.make(from), Timestamp.make(to))) {
        const kind = classify(m.data)
        if (kind !== null) events.push({ at: m.at, task_id: owner.get(m.task_id) ?? m.task_id, kind, text: kind === "prompt" ? clip(m.data.text) : "" })
      }
      const runs = yield* repo.runSpans(profile, from, to)
      const [tasks, projects] = yield* tasksAndProjects(profile, [...events.map((e) => e.task_id), ...runs.map((r) => r.task_id)])
      return { events, runs, tasks, projects }
    })

    const contextStats = Effect.fn("Analytics.contextStats")(function* (profile: ProfileId, fromText: string, toText: string) {
      const [from, to] = yield* range(profile, fromText, toText)
      const stats = yield* repo.contextStats(profile, from, to)
      const [tasks, projects] = yield* tasksAndProjects(
        profile,
        stats.map((s) => s.task_id),
      )
      return { stats, tasks, projects }
    })

    const tokenStats = Effect.fn("Analytics.tokenStats")(function* (profile: ProfileId, fromText: string, toText: string) {
      const [from, to] = yield* range(profile, fromText, toText)
      const usage = [...(yield* repo.runUsage(profile, from, to)), ...(yield* repo.callUsage(profile, from, to))].toSorted((a, b) => byteOrder(a.at, b.at))
      const stats = yield* repo.reviewStats(profile, from, to)
      const subs = []
      for (const task of [...new Set(stats.map((r) => r.task_id))].toSorted(byteOrder)) subs.push({ task, rows: yield* repo.rounds(task) })
      const [rounds, numbers] = reviewRounds(subs)
      const reviews: Array<ReviewRow> = []
      for (const { run_id, round, ...r } of stats) {
        reviews.push({
          ...r,
          model: run_id === null ? null : yield* repo.runModel(run_id),
          round: numbers.get(`${r.task_id}\u0000${round}`) ?? 0,
          task_model: yield* repo.taskModelBefore(r.task_id, r.at),
        })
      }
      const seen = new Set<string>([...usage.flatMap((u) => (u.task_id === null ? [] : [u.task_id])), ...reviews.flatMap((r) => [r.task_id, r.thread_id])])
      const ids = [...seen]
      for (let i = 0; i < ids.length; i++) {
        const id = ids[i]
        const p = id === undefined ? null : yield* repo.parentOf(id)
        if (p !== null && !seen.has(p)) {
          seen.add(p)
          ids.push(p)
        }
      }
      const follow_ups = (yield* repo.followUps(profile)).filter((f) => seen.has(f.created_by))
      const [infos, projects] = yield* tasksAndProjects(profile, [...ids, ...follow_ups.map((f) => f.task_id)])
      const tasks: Array<UsageTask> = []
      for (const info of infos) {
        const e = yield* repo.taskExtra(info.id)
        tasks.push(
          Object.assign({}, info, {
            parent_id: e?.parent_id ?? null,
            task_type: e?.task_type ?? null,
            subproject: false,
            group_name: e?.group_name ?? null,
            model: e?.model ?? null,
          }),
        )
      }
      return { usage, reviews, rounds, follow_ups, tasks, projects, pending: yield* repo.pending(profile) }
    })

    return { report, contextStats, tokenStats }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
