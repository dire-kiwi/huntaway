import { clsx } from "clsx"
import { Crown, Layers } from "lucide-react"
import { taskKey, type Board, type HostTask as Task } from "@huntaway/client"
import { useBoard } from "../../state/board"
import { useShallow } from "../boardHelpers"
import { CARD_BADGE, Wide } from "../ui"

const setsOf = (() => {
  let tasks: Board["tasks"] | undefined
  let last: ReadonlyMap<string, Task[]> = new Map()
  return (s: Board): ReadonlyMap<string, Task[]> => {
    if (s.tasks === tasks) return last
    tasks = s.tasks
    const followers = new Map<string, Task[]>()
    for (const t of Object.values(tasks)) {
      if (!t.lead_id) continue
      const key = `${t.host_id} ${t.lead_id}`
      followers.set(key, [...(followers.get(key) ?? []), t])
    }
    const by = new Map<string, Task[]>()
    for (const [key, theirs] of followers) {
      const first = theirs[0]
      const lead = first?.lead_id ? tasks[first.lead_id] : undefined
      const rest = theirs.toSorted((a, b) => a.created_at.localeCompare(b.created_at) || a.key.localeCompare(b.key))
      by.set(key, lead && lead.host_id === first?.host_id ? [lead, ...rest] : rest)
    }
    return (last = by)
  }
})()

const none: Task[] = []
export const useSet = (task: Task): Task[] => useBoard(useShallow((s) => setsOf(s).get(`${task.host_id} ${task.lead_id ?? task.id}`) ?? none))
export const useProjectNames = (tasks: Task[]): (string | undefined)[] =>
  useBoard(useShallow((s) => tasks.map((t) => s.projects.find((p) => p.host_id === t.host_id && p.id === t.project_id)?.name)))

export function SetBadge({ task, compact }: { task: Task; compact?: boolean | undefined }) {
  const set = useSet(task)
  const names = useProjectNames(set)
  if (set.length < 2) return null
  const lead = !task.lead_id
  const place = `${set.findIndex((t) => t.id === task.id) + 1} of ${set.length}`
  const others = set.map((t, i) => `${taskKey(t)}${names[i] ? ` (${names[i]})` : ""}${t.lead_id ? "" : ", the lead"}`)
  const Icon = lead ? Crown : Layers
  return (
    <span
      className={clsx(compact ? CARD_BADGE : "flex items-center gap-1", lead ? "text-accent" : "text-muted")}
      title={`${lead ? "The lead of a set" : "In a set"} of tasks across repositories, on one branch: ${others.join(", ")}`}
      data-set={place}
    >
      <Icon size={11} className="shrink-0" /> {place}
      {lead && (compact ? <Wide>lead</Wide> : " lead")}
    </span>
  )
}
