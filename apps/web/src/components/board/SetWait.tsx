import { setMergeWaits, STATUSES, type HostTask as Task } from "@huntaway/client"
import { useBoard } from "../../state/board"

const column = (t: Task) => (t.status === "ready_for_merge" ? "waiting for approval" : (STATUSES.find((s) => s.id === t.status)?.label ?? t.status))

export function useSetWait(task: Task): string | null {
  return useBoard((s) => {
    const waits = setMergeWaits(task, Object.values(s.tasks))
    if (!waits.length) return null
    return `Waits for the rest of its set: ${waits.map((t) => `${t.key} (${column(t)})`).join(", ")}. Once every open task of the set is in Ready for merge, each merges in its own project's queue.`
  })
}
