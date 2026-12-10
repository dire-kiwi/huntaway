import { isAssistants, isLearningThread, isPenThreads, isSettled, readyToCheck, unreadInReview, type HostProject, type HostTask } from "@huntaway/client"
import { isDue } from "../../ui/reminders"
import type { InboxSort } from "../../../state/prefs"

/** The subset of `HostTask` fields the inbox model reads. */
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

/** The subset of `HostProject` fields the inbox model reads. */
export type InboxProject = Pick<HostProject, "id" | "name">

/** Whether a task appears as a thread in the thread-first inbox (excludes lasting system threads and review sub-threads). */
export const isInboxTask = (t: Pick<InboxTask, "kind" | "task_type" | "parent_id">): boolean =>
  t.kind === "task" && !isAssistants(t) && !isPenThreads(t) && !isLearningThread(t) && !t.parent_id

/** Filter value for tasks that do not belong to any project (scratch / group tasks). */
export const NO_PROJECT_FILTER = "__none__"

/**
 * Urgency tier for priority sorting in the thread-first inbox:
 * 0: needs your input right now (`needs_attention` or a due reminder)
 * 1: new in review or ready to check
 * 2: actively running, in progress, or merging
 * 3: everything else (todo, unsettled done, waiting review, etc.)
 */
export function inboxTier(task: InboxTask, now: number): number {
  if (task.status === "needs_attention" || isDue(task, now)) return 0
  if (unreadInReview(task) || readyToCheck(task)) return 1
  if (task.running || task.status === "in_progress" || task.status === "ready_for_merge") return 2
  return 3
}

/** Order two active inbox threads according to `sort`. */
export function compareInboxTasks(a: InboxTask, b: InboxTask, sort: InboxSort, now: number): number {
  if (sort === "priority") {
    const tierDiff = inboxTier(a, now) - inboxTier(b, now)
    if (tierDiff !== 0) return tierDiff
  }
  const actDiff = b.last_activity_at.localeCompare(a.last_activity_at)
  if (actDiff !== 0) return actDiff
  return b.updated_at.localeCompare(a.updated_at)
}

/** Whether `task` matches a free-text inbox search query. */
export function matchesInboxSearch(task: InboxTask, rawQuery: string, projectName?: string): boolean {
  const q = rawQuery.trim().toLowerCase()
  if (!q) return true
  return (
    task.title.toLowerCase().includes(q) ||
    task.key.toLowerCase().includes(q) ||
    (projectName !== undefined && projectName.toLowerCase().includes(q)) ||
    (task.branch !== null && task.branch.toLowerCase().includes(q)) ||
    (task.attention_reason !== null && task.attention_reason.toLowerCase().includes(q)) ||
    (task.group_name !== null && task.group_name.toLowerCase().includes(q))
  )
}

/** The tasks visible in the active profile's inbox (strictly scoped to that profile's own tasks). */
export function profileInboxTasks<T extends InboxTask>(tasks: ReadonlyArray<T>, profileIds: ReadonlySet<string>): Array<T> {
  return tasks.filter((t) => isInboxTask(t) && profileIds.has(`${t.host_id}:${t.profile_id}`))
}

/** Per-profile counts of unsettled active threads (excluding snoozed, backlog, and settled), by profile name. */
export function inboxCountsByProfile<T extends InboxTask>(
  tasks: ReadonlyArray<T>,
  profileOf: (t: T) => string | undefined,
  now: number,
): Record<string, { active: number; attention: number }> {
  const counts: Record<string, { active: number; attention: number }> = {}
  for (const t of tasks) {
    if (!isInboxTask(t) || isSettled(t)) continue
    if (t.remind_at !== null && !isDue(t, now)) continue
    if (t.status === "backlog") continue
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
  /** All active unsettled threads (`pinned` followed by `inbox`) in display order. */
  readonly active: ReadonlyArray<T>
}

/** Partitions `tasks` into inbox sections, applying optional project and search filters. */
export function partitionInbox<T extends InboxTask>(
  tasks: ReadonlyArray<T>,
  options: {
    readonly now: number
    readonly sort: InboxSort
    readonly projectFilter: string | null
    readonly search: string
    readonly projectOf: (t: T) => InboxProject | undefined
  },
): InboxBuckets<T> {
  const { now, sort, projectFilter, search, projectOf } = options
  const pinned: Array<T> = []
  const inbox: Array<T> = []
  const snoozed: Array<T> = []
  const backlog: Array<T> = []
  const settled: Array<T> = []

  for (const t of tasks) {
    if (projectFilter === NO_PROJECT_FILTER) {
      if (t.project_id !== null) continue
    } else if (projectFilter !== null) {
      if (`${t.host_id}:${t.project_id}` !== projectFilter && t.project_id !== projectFilter) continue
    }
    if (search.trim() !== "" && !matchesInboxSearch(t, search, projectOf(t)?.name)) continue

    if (isSettled(t)) {
      settled.push(t)
    } else if (t.remind_at !== null && !isDue(t, now)) {
      snoozed.push(t)
    } else if (t.status === "backlog") {
      backlog.push(t)
    } else if (t.starred) {
      pinned.push(t)
    } else {
      inbox.push(t)
    }
  }

  pinned.sort((a, b) => compareInboxTasks(a, b, sort, now))
  inbox.sort((a, b) => compareInboxTasks(a, b, sort, now))
  snoozed.sort((a, b) => (a.remind_at ?? "").localeCompare(b.remind_at ?? ""))
  backlog.sort((a, b) => b.last_activity_at.localeCompare(a.last_activity_at))
  settled.sort((a, b) => (b.settled_at ?? b.updated_at).localeCompare(a.settled_at ?? a.updated_at))

  return {
    pinned,
    inbox,
    snoozed,
    backlog,
    settled,
    active: [...pinned, ...inbox],
  }
}

/**
 * The next active thread to open after settling `settlingId`: the next one in `active`, or the previous one if it was
 * last, or null if no other active thread remains (Inbox Zero).
 */
export function nextInboxTaskId(active: ReadonlyArray<Pick<InboxTask, "id">>, settlingId: string): string | null {
  const idx = active.findIndex((t) => t.id === settlingId)
  if (idx === -1) return active[0]?.id ?? null
  return active[idx + 1]?.id ?? active[idx - 1]?.id ?? null
}
