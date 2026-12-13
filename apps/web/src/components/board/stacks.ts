import { isArchived, isMerged, readyToCheck, STATUSES, type HostTask as Task } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { sortTasks, type SortKey } from "./boardQuery"

export const stackedBelowId = (t: Task): string | null => (t.kind === "task" && !t.merges_into && t.start_from?.type === "task" ? t.start_from.task_id : null)

export interface Stack {
  key: string
  bottom: Task
  main: Task[]
  beside: Task[]
  tasks: Task[]
  after: Record<string, string>
}

const byNumber = (a: Task, b: Task) => a.number - b.number
const at = (host: string, id: string) => `${host}:${id}`

export function taskIndex(keyOf: (t: Task) => string | null): (tasks: Record<string, Task>) => Record<string, Task[]> {
  let prev: Record<string, Task> | undefined
  let last: Record<string, Task[]> = {}
  return (tasks) => {
    if (tasks === prev) return last
    prev = tasks
    const next: Record<string, Task[]> = {}
    for (const t of Object.values(tasks)) {
      const k = keyOf(t)
      if (k) (next[k] ??= []).push(t)
    }
    for (const [id, list] of Object.entries(next)) {
      list.sort(byNumber)
      const before = last[id]
      if (before && before.length === list.length && before.every((t, i) => t === list[i])) next[id] = before
    }
    return (last = next)
  }
}

export function groupStacks(tasks: Task[]): Stack[] {
  const all = new Map(tasks.map((t) => [at(t.host_id, t.id), t]))
  const above = new Map<string, Task[]>()
  for (const t of tasks) {
    const below = stackedBelowId(t)
    if (below && all.has(at(t.host_id, below))) {
      const k = at(t.host_id, below)
      above.set(k, [...(above.get(k) ?? []), t])
    }
  }
  for (const list of above.values()) list.sort(byNumber)
  const levelsOn = (t: Task) => above.get(at(t.host_id, t.id)) ?? []
  const stacks: Stack[] = []
  for (const bottom of tasks) {
    const below = stackedBelowId(bottom)
    if ((below && all.has(at(bottom.host_id, below))) || !levelsOn(bottom).length) continue
    const seen = new Set<string>([bottom.id])
    const main = [bottom]
    const beside: Task[] = []
    const after: Record<string, string> = {}
    const besideFrom = (t: Task, from: Task) => {
      if (seen.has(t.id)) return
      seen.add(t.id)
      beside.push(t)
      after[t.id] = from.id
      for (const up of levelsOn(t)) besideFrom(up, t)
    }
    let level: Task | undefined = bottom
    while (level) {
      const cur: Task = level
      const ups: Task[] = levelsOn(cur).filter((t) => !seen.has(t.id))
      const next: Task | undefined = ups.find((t) => t.github_stack != null) ?? ups[0]
      if (next) {
        seen.add(next.id)
        main.push(next)
      }
      for (const t of ups) if (t !== next) besideFrom(t, cur)
      level = next
    }
    stacks.push({ key: at(bottom.host_id, bottom.id), bottom, main, beside, tasks: [...main, ...beside], after })
  }
  return stacks
}

const COLUMN_ORDER: Status[] = ["needs_attention", "in_progress", "in_review", "ready_for_merge", "todo", "backlog"]
export const stackColumn = (s: Stack): Status => {
  const open = s.tasks.filter((t) => t.status !== "done")
  return COLUMN_ORDER.find((st) => open.some((t) => t.status === st)) ?? "done"
}
export const stackArchived = (s: Stack, now: number) => s.tasks.every((t) => isArchived(t, now))
export const openMain = (s: Stack) => s.main.filter((t) => t.status !== "done")
export const landsNext = (s: Stack): Task | undefined => openMain(s)[0]
export const stackRun = (s: Stack) => openMain(s).find((t) => t.stack_run)?.stack_run ?? null
export const named = (t: Task) => `“${t.title}”`

export function namesOf(tasks: Task[], max = 3) {
  const names = tasks.slice(0, tasks.length > max ? max - 1 : max).map(named)
  if (tasks.length > max) return `${names.join(", ")} and ${tasks.length - names.length} more`
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : (names[0] ?? "")
}

function notThroughWhy(t: Task) {
  if (t.status !== "in_review") return STATUSES.find((s) => s.id === t.status)?.label.toLowerCase() ?? t.status
  if (t.running) return "its agent is working"
  if (t.review?.state === "running") return "being reviewed"
  if (t.review?.state === "issues") return "its review found issues"
  return "its review didn't finish"
}

export interface MergeCheck {
  ok: boolean
  reason: string | null
  waiting: Task[]
}
const no = (reason: string, waiting: Task[] = []): MergeCheck => ({ ok: false, reason, waiting })

export function mergeCheck(s: Stack, all: Record<string, Task>): MergeCheck {
  const open = openMain(s)
  if (!open.length) return no("Every level of the stack has landed.")
  if (stackRun(s)) return no("The stack is merging.")
  const waiting = open.filter((t) => !readyToCheck(t) && t.status !== "ready_for_merge")
  if (waiting.length) return no(`Not through review yet: ${waiting.map((t) => `${named(t)} (${notThroughWhy(t)})`).join(", ")}.`, waiting)
  if (!open.some((t) => t.status === "in_review")) return no("Every open level is in Ready for merge already.")
  const ids = new Set(open.map((t) => t.id))
  const incoming = Object.values(all).filter((t) => t.status !== "done" && t.merges_into && ids.has(t.merges_into) && t.host_id === s.bottom.host_id)
  if (incoming.length) {
    return no(
      `Tasks merge into a level first: ${incoming.map((t) => `${named(t)} into ${((i) => (i ? named(i) : "a level"))(open.find((l) => l.id === t.merges_into))}`).join(", ")}.`,
    )
  }
  const low = open[0]
  const belowId = low ? stackedBelowId(low) : null
  const below = belowId ? all[belowId] : undefined
  if (low && belowId && (!below || (below.status === "done" && !isMerged(below))))
    return no(`${named(low)} waits for you to choose where it goes, as the level below it was ${below ? "closed without being merged" : "deleted"}.`)
  return { ok: true, reason: null, waiting: [] }
}

export type ColumnEntry = { task: Task; stack?: undefined } | { task: Task; stack: Stack; hidden: number }

export function columnEntries(
  shown: Record<Status, Task[]>,
  stacks: Stack[],
  keep: (t: Task) => boolean,
  shows: (s: Status) => boolean,
  sort: SortKey,
  now: number,
  title: (s: Stack) => string,
): Record<Status, ColumnEntry[]> {
  const gathered = new Set(stacks.flatMap((s) => s.tasks.map((t) => `${t.host_id}:${t.id}`)))
  const reps = new Map<Task, ColumnEntry>()
  const columns = byStatus((k) =>
    shown[k]
      .filter((t) => !gathered.has(`${t.host_id}:${t.id}`))
      .map((t) => {
        reps.set(t, { task: t })
        return t
      }),
  )
  for (const s of stacks) {
    if (stackArchived(s, now)) continue
    const live = s.tasks.filter((t) => !isArchived(t, now))
    const kept = live.filter((t) => keep(t) && shows(t.status))
    if (!kept.length) continue
    const own = stackColumn(s)
    const col = shows(own) ? own : (([...COLUMN_ORDER, "done"] satisfies Status[]).find((st) => kept.some((t) => t.status === st)) ?? own)
    const anchor = live.filter((t) => t.status === col).toSorted((a, b) => a.position - b.position || a.created_at.localeCompare(b.created_at))[0] ?? s.bottom
    const rep: Task = Object.assign({}, anchor, {
      title: title(s),
      last_activity_at: s.tasks.reduce((a, t) => (t.last_activity_at > a ? t.last_activity_at : a), s.bottom.last_activity_at),
      created_at: s.bottom.created_at,
      cost_usd: s.tasks.reduce((n, t) => n + t.cost_usd, 0),
    })
    reps.set(rep, { task: anchor, stack: s, hidden: live.length - kept.length })
    columns[col].push(rep)
  }
  return byStatus((k) => {
    const ts = columns[k]
    const sorted = sort === "manual" ? ts.toSorted((a, b) => a.position - b.position || a.created_at.localeCompare(b.created_at)) : sortTasks(ts, sort)
    return sorted.flatMap((t) => reps.get(t) ?? [])
  })
}

export function byStatus<T>(f: (s: Status) => T): Record<Status, T> {
  return {
    backlog: f("backlog"),
    todo: f("todo"),
    in_progress: f("in_progress"),
    needs_attention: f("needs_attention"),
    in_review: f("in_review"),
    ready_for_merge: f("ready_for_merge"),
    done: f("done"),
  }
}

export interface StackViews {
  readonly gathered: boolean
  readonly own: Readonly<Record<string, boolean>>
}
export const isGathered = (v: StackViews, s: Stack) => v.own[s.key] ?? v.gathered
export const withStack = (v: StackViews, s: Stack, gathered: boolean): StackViews => {
  const own = { ...v.own }
  if (gathered === v.gathered) delete own[s.key]
  else own[s.key] = gathered
  return { ...v, own }
}
export const withAll = (gathered: boolean): StackViews => ({ gathered, own: {} })
