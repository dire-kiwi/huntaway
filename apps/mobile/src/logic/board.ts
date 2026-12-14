import { agentWaiting, backgroundIdle, type HostTask, STATUSES, unreadInReview } from "@huntaway/client"
import type { PendingPermission, Status, Task } from "@huntaway/contracts"
import { DateTime, Option } from "effect"
import type { AsyncResult, Atom, AtomRegistry } from "effect/reactivity"

export type InboxTask = Pick<HostTask, "host_id" | "id" | "status" | "updated_at" | "review_unread">
export type InboxItem<T extends InboxTask = HostTask> =
  | {
      readonly type: "prompt"
      readonly key: string
      readonly host_id: string
      readonly prompt: PendingPermission
      readonly task: T | undefined
      readonly at: string
    }
  | { readonly type: "attention" | "review"; readonly key: string; readonly host_id: string; readonly task: T; readonly at: string }
export type HostPrompts = { readonly host_id: string; readonly prompts: ReadonlyArray<PendingPermission> }
export type TaskGroup<T> = { readonly status: Status; readonly label: string; readonly tasks: ReadonlyArray<T> }
export type AgentNote = { readonly state: "working" | "waiting" | "idle" | "queued"; readonly label: string }
export type Ended<A, E> = AsyncResult.Success<A, E> | AsyncResult.Failure<A, E>

export const STATUS_ORDER: ReadonlyArray<Status> = ["needs_attention", "in_progress", "in_review", "ready_for_merge", "todo", "backlog", "done"]
export const DONE_SHOWN = 20
export const FOLDED: ReadonlyArray<Status> = ["backlog", "done"]
export const statusLabel = (status: Status): string => STATUSES.find((st) => st.id === status)?.label ?? status
export const needsAnswer = (item: Pick<InboxItem<InboxTask>, "type">): boolean => item.type !== "review"

export function inboxItems<T extends InboxTask>(tasks: ReadonlyArray<T>, prompts: ReadonlyArray<HostPrompts>): ReadonlyArray<InboxItem<T>> {
  const byKey = new Map(tasks.map((t) => [`${t.host_id}/${t.id}`, t]))
  const asking = new Set<string>()
  const items: Array<InboxItem<T>> = []
  for (const { host_id, prompts: list } of prompts)
    for (const prompt of list) {
      const key = `${host_id}/${prompt.task_id}`
      asking.add(key)
      items.push({ type: "prompt", key: `${host_id}/p/${prompt.id}`, host_id, prompt, task: byKey.get(key), at: prompt.created_at })
    }
  for (const task of tasks) {
    if (task.status === "needs_attention" && !asking.has(`${task.host_id}/${task.id}`))
      items.push({ type: "attention", key: `${task.host_id}/t/${task.id}`, host_id: task.host_id, task, at: task.updated_at })
    if (unreadInReview(task)) items.push({ type: "review", key: `${task.host_id}/r/${task.id}`, host_id: task.host_id, task, at: task.updated_at })
  }
  return items.toSorted((a, b) => b.at.localeCompare(a.at))
}

export function groupTasks<T extends Pick<Task, "kind" | "status" | "position" | "done_at" | "task_type">>(
  tasks: ReadonlyArray<T>,
): ReadonlyArray<TaskGroup<T>> {
  const listed = tasks.filter((t) => t.kind === "task" && t.task_type !== "assistant" && t.task_type !== "routine")
  return STATUS_ORDER.flatMap((status) => {
    const of = listed.filter((t) => t.status === status)
    const sorted =
      status === "done"
        ? of.toSorted((a, b) => (b.done_at ?? "").localeCompare(a.done_at ?? "")).slice(0, DONE_SHOWN)
        : of.toSorted((a, b) => a.position - b.position)
    return sorted.length === 0 ? [] : [{ status, label: statusLabel(status), tasks: sorted }]
  })
}

export const agentNote = (t: Pick<Task, "running" | "background_work" | "waiting" | "agent_wait" | "status">): AgentNote | null => {
  if (t.running) {
    if (t.status === "needs_attention") return null
    const wait = agentWaiting(t)
    if (wait != null) return { state: "waiting", label: wait.reason ? `Waiting: ${wait.reason}` : "Waiting" }
    return backgroundIdle(t) === null ? { state: "working", label: "Working" } : { state: "idle", label: "Idle, background work goes on" }
  }
  return t.waiting ? { state: "queued", label: "Waiting to start" } : null
}

export function searchTasks<T extends Pick<Task, "key" | "title">>(tasks: ReadonlyArray<T>, text: string): ReadonlyArray<T> {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean)
  return words.length === 0 ? tasks : tasks.filter((t) => words.every((w) => `${t.key} ${t.title}`.toLowerCase().includes(w)))
}

export function ago(iso: string | null | undefined, now: number): string {
  const at = iso == null ? null : Option.getOrNull(Option.map(DateTime.make(iso), DateTime.toEpochMillis))
  if (at === null) return ""
  const m = Math.floor(Math.max(0, now - at) / 60_000)
  if (m < 1) return "now"
  if (m < 60) return `${m}m`
  const h = Math.floor(m / 60)
  if (h < 24) return `${h}h`
  const d = Math.floor(h / 24)
  return d < 14 ? `${d}d` : d < 365 ? `${Math.floor(d / 7)}w` : `${Math.floor(d / 365)}y`
}

export function runMounted<Arg, A, E>(
  registry: AtomRegistry.AtomRegistry,
  fn: Atom.AtomResultFn<Arg, A, E>,
  arg: Arg,
  done: (result: Ended<A, E>) => void,
): void {
  const unmount = registry.mount(fn)
  const cancel = registry.subscribe(fn, (result) => {
    if (result._tag === "Initial" || result.waiting) return
    cancel()
    unmount()
    done(result)
  })
  registry.set(fn, arg)
}
