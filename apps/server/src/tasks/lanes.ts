import type { Task } from "@huntaway/contracts"
import { isMerged } from "./checks.ts"

export type Rows = ReadonlyArray<Task>
const DEPTH = 16
const find = (rows: Rows, id: string): Task | null => rows.find((t) => t.id === id) ?? null
const byBoard = (a: Task, b: Task) => a.position - b.position || a.created_at.localeCompare(b.created_at)

export const stackedOn = (rows: Rows, id: string): Array<Task> =>
  rows.filter((t) => t.start_from?.type === "task" && t.start_from.task_id === id).toSorted((a, b) => a.created_at.localeCompare(b.created_at))

export const mergingInto = (rows: Rows, id: string): Array<Task> => rows.filter((t) => t.merges_into === id && t.kind === "task").toSorted(byBoard)

export const firstTarget = (rows: Rows, t: Task): { readonly id: string; readonly task: Task | null } | null => {
  let at = t
  for (let i = 0; i < DEPTH && at.merges_into !== null; i++) {
    const target = find(rows, at.merges_into)
    if (target === null) return { id: at.merges_into, task: null }
    if (!isMerged(target)) return { id: target.id, task: target }
    at = target
  }
  return null
}

export const targetState = (rows: Rows, t: Task): "none" | "open" | "merged" | "closed" | "deleted" => {
  if (t.merges_into === null) return "none"
  const f = firstTarget(rows, t)
  return f === null ? "merged" : f.task === null ? "deleted" : f.task.status === "done" ? "closed" : "open"
}

export const reaching = (rows: Rows, id: string): Array<Task> => {
  const out: Array<Task> = []
  const seen = new Set<string>([id])
  const walk = (to: string, depth: number) => {
    if (depth > DEPTH) return
    for (const x of mergingInto(rows, to)) {
      if (seen.has(x.id)) continue
      seen.add(x.id)
      if (x.status !== "done") out.push(x)
      else if (isMerged(x)) walk(x.id, depth + 1)
    }
  }
  walk(id, 0)
  return out
}

export const stackedBelow = (rows: Rows, t: Task): { readonly id: string; readonly task: Task | null } | null =>
  t.kind !== "task" || t.merges_into !== null || t.start_from?.type !== "task" ? null : { id: t.start_from.task_id, task: find(rows, t.start_from.task_id) }

export const stackState = (rows: Rows, t: Task): "none" | "open" | "restack" | "conflict" | "merged" | "closed" | "deleted" => {
  if (t.status !== "done" && t.restack === "due") return "restack"
  if (t.status !== "done" && t.restack === "conflict") return "conflict"
  const below = stackedBelow(rows, t)
  if (below === null) return "none"
  if (below.task === null) return "deleted"
  return isMerged(below.task) ? "merged" : below.task.status === "done" ? "closed" : "open"
}

export const stackWaits = (rows: Rows, t: Task): boolean => {
  const st = stackState(rows, t)
  return st === "open" || st === "restack" || st === "conflict"
}

export const stackedLevels = (rows: Rows, id: string): Array<Task> =>
  rows
    .filter((t) => t.kind === "task" && t.merges_into === null && t.status !== "done" && t.start_from?.type === "task" && t.start_from.task_id === id)
    .toSorted(byBoard)

export const mergeHeld = (rows: Rows, t: Task): boolean => {
  const st = targetState(rows, t)
  if (st === "closed" || st === "deleted") return true
  const stack = stackState(rows, t)
  return stack === "closed" || stack === "deleted"
}

const HELD = ": choose where it merges now"
export const heldReason = (key: string | null, deleted: boolean, stacked: boolean): string => {
  const link = stacked ? "lands after" : "merges into"
  return key === null
    ? `The task this one ${link} was deleted${HELD}`
    : `${key}, which this task ${link}, was ${deleted ? "deleted" : "closed without being merged"}${HELD}`
}
export const isHeldReason = (reason: string | null): boolean => reason !== null && reason.endsWith(HELD)

export const heldReasonOf = (rows: Rows, t: Task): string | null => {
  if (!mergeHeld(rows, t)) return null
  const st = targetState(rows, t)
  if (st !== "closed" && st !== "deleted") {
    const below = stackedBelow(rows, t)?.task ?? null
    return below === null ? heldReason(null, true, true) : heldReason(below.key, false, true)
  }
  const target = firstTarget(rows, t)?.task ?? null
  return target === null ? heldReason(null, true, false) : heldReason(target.key, false, false)
}

export const mergeLane = (rows: Rows, t: Task): string | null => {
  let at = t
  for (let i = 0; i < DEPTH; i++) {
    const below = stackedBelow(rows, at)?.task ?? null
    if (below === null || !isMerged(below)) break
    at = below
  }
  const f = firstTarget(rows, at)
  return f !== null && f.task !== null && f.task.status !== "done" ? f.task.id : null
}

export const isHandoff = (t: Task, finished: ReadonlySet<string>): boolean => t.status === "ready_for_merge" && !t.merging && !t.running && finished.has(t.id)

export const activeMerge = (rows: Rows, lane: string | null, finished: ReadonlySet<string>): Task | null =>
  rows
    .filter(
      (t) => t.kind === "task" && ((t.merging && (t.running || t.status === "needs_attention")) || isHandoff(t, finished)) && t.merge_approval !== "pending",
    )
    .toSorted((a, b) => a.position - b.position)
    .find((t) => mergeLane(rows, t) === lane) ?? null

const waitingMerges = (rows: Rows, archived: boolean): Array<Task> =>
  archived
    ? []
    : rows.filter((t) => t.kind === "task" && t.merging && !t.running && t.status === "ready_for_merge" && t.merge_approval !== "pending").toSorted(byBoard)

export const queuedMerges = (rows: Rows, lane: string | null, archived: boolean): Array<Task> =>
  waitingMerges(rows, archived).filter((t) => mergeLane(rows, t) === lane && !mergeHeld(rows, t) && !stackWaits(rows, t))

export const mergeLanes = (rows: Rows, archived: boolean): Array<string | null> => [
  ...new Set(
    waitingMerges(rows, archived)
      .filter((t) => !mergeHeld(rows, t) && !stackWaits(rows, t))
      .map((t) => mergeLane(rows, t)),
  ),
]

export const stackRunTasks = (rows: Rows, run: string): Array<Task> => rows.filter((t) => t.stack_run === run && t.kind === "task")
export const stackRuns = (rows: Rows): Array<string> => [...new Set(rows.flatMap((t) => (t.kind === "task" && t.stack_run !== null ? [t.stack_run] : [])))]

export const stackRunLanes = (rows: Rows): Map<string, string> => {
  const held = new Map<string, string>()
  for (const run of stackRuns(rows)) {
    const levels = stackRunTasks(rows, run)
    const open = levels.filter((t) => t.status !== "done")
    if (open.length === 0) continue
    if (!levels.some((t) => t.status === "done" || (t.merge_approval !== "pending" && (t.running || t.status === "needs_attention")))) continue
    const lowest = open.find((t) => !open.some((o) => o.id === stackedBelow(rows, t)?.id)) ?? open[0]
    if (lowest !== undefined) held.set(mergeLane(rows, lowest) ?? "", run)
  }
  return held
}

export const stackThreadHeir = (rows: Rows, gone: string): Task | null => {
  const on = stackedOn(rows, gone).filter((t) => t.kind === "task" && t.merges_into === null && t.id !== gone)
  return on.find((t) => t.status !== "done") ?? on[0] ?? null
}

const sameStack = (x: Task, below: Task | null): below is Task =>
  below !== null && below.kind === "task" && below.project_id === x.project_id && below.profile_id === x.profile_id

export const stackOf = (rows: Rows, t: Task): { readonly bottom: Task; readonly levels: ReadonlyArray<Task> } | null => {
  const belowOf = (x: Task): Task | null => {
    const b = stackedBelow(rows, x)?.task ?? null
    return sameStack(x, b) ? b : null
  }
  let bottom = t
  const down = new Set<string>([t.id])
  for (let b = belowOf(t); b !== null && !down.has(b.id); b = belowOf(b)) {
    down.add(b.id)
    bottom = b
  }
  if (bottom.kind !== "task") return null
  const levels: Array<Task> = []
  const seen = new Set<string>()
  const walk = (x: Task) => {
    if (seen.has(x.id) || levels.length >= 256) return
    seen.add(x.id)
    levels.push(x)
    for (const up of stackedOn(rows, x.id)) if (belowOf(up)?.id === x.id) walk(up)
  }
  walk(bottom)
  return levels.length > 1 ? { bottom, levels } : null
}

export const stackLine = (rows: Rows, t: Task): Array<Task> => {
  let bottom = t
  const seen = new Set<string>([t.id])
  for (let i = 0; i < 64; i++) {
    const below = stackedBelow(rows, bottom)?.task ?? null
    if (below === null || seen.has(below.id)) break
    seen.add(below.id)
    bottom = below
  }
  const line = [bottom]
  let at = bottom
  for (let i = 0; i < 64; i++) {
    const on = stackedOn(rows, at.id)
      .filter((x) => x.kind === "task" && x.merges_into === null && !line.some((l) => l.id === x.id))
      .toSorted((a, b) => a.number - b.number)
    const next = on.find((x) => x.github_stack !== null) ?? on[0]
    if (next === undefined) break
    line.push(next)
    at = next
  }
  return line
}
