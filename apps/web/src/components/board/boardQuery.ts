import { documentsOnly, taskLabels, type HostTask as Task } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"

export interface BoardQuery {
  statuses: Status[]
  kinds: TaskKind[]
  projects: string[]
  flags: TaskFlag[]
}
export const EMPTY_QUERY: BoardQuery = { statuses: [], kinds: [], projects: [], flags: [] }
export type TaskKind = "code" | "group" | "plan" | "artifact" | "diagram" | "scratch"
export const TASK_KINDS: { id: TaskKind; label: string }[] = [
  { id: "code", label: "Code task" },
  { id: "group", label: "Group task" },
  { id: "plan", label: "Plan" },
  { id: "artifact", label: "Artifact" },
  { id: "diagram", label: "Diagram" },
  { id: "scratch", label: "Scratch" },
]
export type TaskFlag = "running" | "starred" | "pr" | "reminder"
export const TASK_FLAGS: { id: TaskFlag; label: string; test: (t: Task) => boolean }[] = [
  { id: "running", label: "Agent running", test: (t) => t.running },
  { id: "starred", label: "Starred", test: (t) => t.starred },
  { id: "pr", label: "Has a pull request", test: (t) => !!t.pr_url },
  { id: "reminder", label: "Has a reminder", test: (t) => !!t.remind_at },
]
export const taskKind = (t: Task): TaskKind =>
  !t.project_id && t.group_name ? "group" : t.task_type === "scratch" ? "scratch" : documentsOnly(t) ? (taskLabels(t)[0] ?? "code") : "code"
export const taskKinds = (t: Task): TaskKind[] => [...new Set<TaskKind>([taskKind(t), ...taskLabels(t)])]

export type SortKey = "manual" | "activity" | "newest" | "oldest" | "title" | "cost"
export const SORTS: { id: SortKey; label: string }[] = [
  { id: "manual", label: "Manual (drag to order)" },
  { id: "activity", label: "Latest activity" },
  { id: "newest", label: "Newest first" },
  { id: "oldest", label: "Oldest first" },
  { id: "title", label: "Title" },
  { id: "cost", label: "Cost" },
]
export const isSortKey = (s: unknown): s is SortKey => SORTS.some((x) => x.id === s)
export const filterCount = (q: BoardQuery) => q.statuses.length + q.kinds.length + q.projects.length + q.flags.length
export const isFiltering = (q: BoardQuery) => filterCount(q) > 0
export const toggled = <T>(list: T[], value: T) => (list.includes(value) ? list.filter((v) => v !== value) : [...list, value])
export const showsStatus = (q: BoardQuery, status: Status) => !q.statuses.length || q.statuses.includes(status)
export const searchWords = (text: string) => text.toLowerCase().split(/\s+/).filter(Boolean)

export function taskMatcher(q: BoardQuery): (t: Task) => boolean {
  const flags = TASK_FLAGS.filter((f) => q.flags.includes(f.id))
  return (t) => {
    if (q.kinds.length && !taskKinds(t).some((k) => q.kinds.includes(k))) return false
    if (q.projects.length && !q.projects.includes(t.project_id ? `${t.host_id}:${t.project_id}` : "")) return false
    return flags.every((f) => f.test(t))
  }
}

export interface SearchHit {
  task: Task
  key: string
  project?: string | undefined
  archived: boolean
}

export function searchTasks(
  tasks: Task[],
  text: string,
  key: (t: Task) => string,
  projectName: (t: Task) => string | undefined,
  archived: (t: Task) => boolean,
): SearchHit[] {
  const words = searchWords(text)
  if (!words.length) return []
  const whole = words.join(" ")
  const ranked: { hit: SearchHit; rank: number[] }[] = []
  for (const t of tasks) {
    const hit: SearchHit = { task: t, key: key(t), project: projectName(t), archived: archived(t) }
    const named = `${hit.key}\n${t.title}`.toLowerCase()
    const all = [named, t.description, t.branch ?? "", hit.project ?? ""].join("\n").toLowerCase()
    if (!words.every((w) => all.includes(w))) continue
    ranked.push({
      hit,
      rank: [hit.key.toLowerCase() === whole ? 0 : 1, hit.archived ? 2 : t.status === "done" ? 1 : 0, words.every((w) => named.includes(w)) ? 0 : 1],
    })
  }
  return ranked
    .toSorted(
      (a, b) =>
        (a.rank[0] ?? 0) - (b.rank[0] ?? 0) ||
        (a.rank[1] ?? 0) - (b.rank[1] ?? 0) ||
        (a.rank[2] ?? 0) - (b.rank[2] ?? 0) ||
        b.hit.task.last_activity_at.localeCompare(a.hit.task.last_activity_at) ||
        b.hit.task.created_at.localeCompare(a.hit.task.created_at) ||
        b.hit.task.number - a.hit.task.number,
    )
    .map((r) => r.hit)
}

export function highlighted(text: string, words: string[]): { text: string; match: boolean; start: number }[] {
  const lower = text.toLowerCase()
  const marked = Array.from<boolean>({ length: text.length }).fill(false)
  for (const w of words) {
    if (!w) continue
    for (let i = lower.indexOf(w); i !== -1; i = lower.indexOf(w, i + 1)) marked.fill(true, i, i + w.length)
  }
  const runs: { text: string; match: boolean; start: number }[] = []
  for (let i = 0; i < text.length; i++) {
    const last = runs.at(-1)
    const ch = text.charAt(i)
    const match = marked[i] === true
    if (last && last.match === match) last.text += ch
    else runs.push({ text: ch, match, start: i })
  }
  return runs
}

export function snippet(text: string, words: string[], width = 90): string | undefined {
  const lower = text.toLowerCase()
  const at = Math.min(...words.map((w) => lower.indexOf(w)).filter((i) => i !== -1))
  if (!Number.isFinite(at)) return undefined
  const start = Math.max(0, at - 30)
  return (
    (start > 0 ? "…" : "") +
    text
      .slice(start, start + width)
      .replace(/\s+/g, " ")
      .trim() +
    (start + width < text.length ? "…" : "")
  )
}

const COMPARE: Record<Exclude<SortKey, "manual">, (a: Task, b: Task) => number> = {
  activity: (a, b) => b.last_activity_at.localeCompare(a.last_activity_at),
  newest: (a, b) => b.created_at.localeCompare(a.created_at),
  oldest: (a, b) => a.created_at.localeCompare(b.created_at),
  title: (a, b) => a.title.localeCompare(b.title, undefined, { sensitivity: "base", numeric: true }),
  cost: (a, b) => b.cost_usd - a.cost_usd,
}
export const sortTasks = (tasks: Task[], sort: SortKey) => (sort === "manual" ? tasks : tasks.toSorted(COMPARE[sort]))
