import { useAtomValue } from "@effect/atom-react"
import { noTurnsAtom, turnsAtom, type HostTask as Task, type TurnsView } from "@huntaway/client"
import type { Turn } from "@huntaway/contracts"
import { plural } from "../ui"

export const hasTurns = (task: Task) => task.kind === "task" && task.use_worktree

export function useTurns(task: Task, enabled = true): { data: TurnsView["data"]; error: string | null } {
  const view = useAtomValue(enabled && hasTurns(task) ? turnsAtom({ host_id: task.host_id, task_id: task.id }) : noTurnsAtom)
  return { data: view.data, error: view.failed }
}

export function turnStat(t: Turn): string {
  const s = t.stats
  if (!s) return t.before_n === null ? "no checkpoint before it" : ""
  return s.files ? `${plural(s.files, "file")} +${s.additions} −${s.deletions}` : "no changes"
}
