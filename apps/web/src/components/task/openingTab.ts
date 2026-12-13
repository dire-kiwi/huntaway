import { documentsOnly, taskLabels, type HostTask as Task } from "@huntaway/client"

type Opened = Pick<Task, "kind" | "task_type" | "labels" | "work_dir" | "status" | "running" | "document_at">
const THREAD_TYPES = new Set(["assistant", "pens", "pen", "stack", "learning"])

export const documentReady = (task: Opened): boolean =>
  !!task.document_at && !task.running && task.status !== "in_progress" && task.status !== "needs_attention"

export function openingTab(task: Opened | undefined): string {
  if (!task) return "thread"
  const [label] = taskLabels(task)
  if (label !== undefined && documentReady(task)) return label
  if (documentsOnly(task) || (task.kind === "task" && task.task_type && THREAD_TYPES.has(task.task_type))) return "thread"
  return task.status === "todo" || task.status === "backlog" ? "details" : "thread"
}
