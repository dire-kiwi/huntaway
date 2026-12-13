import { isAssistants, isLearningThread, isPenThreads, isSettled, readyToCheck, unreadInReview, type HostProject, type HostTask } from "@huntaway/client"
import { isDue } from "../../ui/reminders"
import type { InboxSort } from "../../../state/prefs"

export type InboxTask = Pick<
  HostTask,
  | "host_id"
  | "id"
  | "profile_id"
  | "project_id"
  | "kind"
  | "parent_id"
  | "task_type"
  | "group_name"
  | "key"
  | "title"
  | "status"
  | "attention_reason"
  | "starred"
  | "remind_at"
  | "branch"
  | "running"
  | "review"
  | "review_unread"
  | "settled_at"
  | "last_activity_at"
  | "updated_at"
>

export type InboxProject = Pick<HostProject, "id" | "name">

export const isInboxTask = (t: Pick<InboxTask, "kind" | "task_type" | "parent_id">): boolean =>
  t.kind === "task" && !isAssistants(t) && !isPenThreads(t) && !isLearningThread(t) && !t.parent_id

export const NO_PROJECT_FILTER = "__none__"

export function inboxTier(task: InboxTask, now: number): number {
  if (task.status === "needs_attention" || isDue(task, now)) return 0
  if (unreadInReview(task) || readyToCheck(task)) return 1
  if (task.running || task.status === "in_progress" || task.status === "ready_for_merge") return 2
  return 3
}

export function compareInboxTasks(a: InboxTask, b: InboxTask, sort: InboxSort, now: number): number {
  if (sort === "priority") {
    const tierDiff = inboxTier(a, now) - inboxTier(b, now)
    if (tierDiff !== 0) return tierDiff
  }
  return b.last_activity_at.localeCompare(a.last_activity_at) || b.updated_at.localeCompare(a.updated_at)
}

export function matchesInboxSearch(task: InboxTask, rawQuery: string, projectName?: string): boolean {
  const q = rawQuery.trim().toLowerCase()
  if (!q) return true
  return [task.title, task.key, projectName, task.branch, task.attention_reason, task.group_name].some(
    (s) => s !== undefined && s !== null && s.toLowerCase().includes(q),
  )
}

export const profileInboxTasks = <T extends InboxTask>(tasks: ReadonlyArray<T>, profileIds: ReadonlySet<string>): Array<T> =>
  tasks.filter((t) => isInboxTask(t) && profileIds.has(`${t.host_id}:${t.profile_id}`))

export function inboxCountsByProfile<T extends InboxTask>(
  tasks: ReadonlyArray<T>,
  profileOf: (t: T) => string | undefined,
  now: number,
): Record<string, { active: number; attention: number }> {
  const counts: Record<string, { active: number; attention: number }> = {}
  for (const t of tasks) {
    if (!isInboxTask(t) || isSettled(t) || (t.remind_at !== null && !isDue(t, now)) || t.status === "backlog") continue
    const name = profileOf(t)
    if (!name) continue
    const entry = (counts[name] ??= { active: 0, attention: 0 })
    entry.active++
    if (t.status === "needs_attention" || isDue(t, now)) entry.attention++
  }
  return counts
}

export interface InboxBuckets<T extends InboxTask = HostTask> {
  readonly pinned: ReadonlyArray<T>
  readonly inbox: ReadonlyArray<T>
  readonly snoozed: ReadonlyArray<T>
  readonly backlog: ReadonlyArray<T>
  readonly settled: ReadonlyArray<T>
  readonly active: ReadonlyArray<T>
}

export function partitionInbox<T extends InboxTask>(
  tasks: ReadonlyArray<T>,
  {
    now,
    sort,
    projectFilter,
    search,
    projectOf,
  }: {
    readonly now: number
    readonly sort: InboxSort
    readonly projectFilter: string | null
    readonly search: string
    readonly projectOf: (t: T) => InboxProject | undefined
  },
): InboxBuckets<T> {
  const pinned: Array<T> = []
  const inbox: Array<T> = []
  const snoozed: Array<T> = []
  const backlog: Array<T> = []
  const settled: Array<T> = []
  for (const t of tasks) {
    if (projectFilter === NO_PROJECT_FILTER) {
      if (t.project_id !== null) continue
    } else if (projectFilter !== null && `${t.host_id}:${t.project_id}` !== projectFilter && t.project_id !== projectFilter) {
      continue
    }
    if (search.trim() !== "" && !matchesInboxSearch(t, search, projectOf(t)?.name)) continue
    if (isSettled(t)) settled.push(t)
    else if (t.remind_at !== null && !isDue(t, now)) snoozed.push(t)
    else if (t.status === "backlog") backlog.push(t)
    else if (t.starred) pinned.push(t)
    else inbox.push(t)
  }
  pinned.sort((a, b) => compareInboxTasks(a, b, sort, now))
  inbox.sort((a, b) => compareInboxTasks(a, b, sort, now))
  snoozed.sort((a, b) => (a.remind_at ?? "").localeCompare(b.remind_at ?? ""))
  backlog.sort((a, b) => b.last_activity_at.localeCompare(a.last_activity_at))
  settled.sort((a, b) => (b.settled_at ?? b.updated_at).localeCompare(a.settled_at ?? a.updated_at))
  return { pinned, inbox, snoozed, backlog, settled, active: [...pinned, ...inbox] }
}

export function nextInboxTaskId(active: ReadonlyArray<Pick<InboxTask, "id">>, settlingId: string): string | null {
  const idx = active.findIndex((t) => t.id === settlingId)
  if (idx === -1) return active[0]?.id ?? null
  return active[idx + 1]?.id ?? active[idx - 1]?.id ?? null
}
