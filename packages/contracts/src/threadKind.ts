import type { PenId, ProjectId, SubjectId, TaskId } from "./ids.ts"
import type { DocumentLabel, Status, Task } from "./task.ts"

export type ThreadKind =
  | { readonly _tag: "Code"; readonly project_id: ProjectId; readonly worktree: boolean }
  | { readonly _tag: "Document"; readonly project_id: ProjectId | null; readonly labels: ReadonlyArray<DocumentLabel> }
  | { readonly _tag: "Scratch"; readonly project_id: ProjectId | null }
  | { readonly _tag: "Group"; readonly group: string }
  | { readonly _tag: "Assistant" }
  | { readonly _tag: "Routine"; readonly assistant: TaskId }
  | { readonly _tag: "PensRoot" }
  | { readonly _tag: "Pen"; readonly pen: PenId | null }
  | { readonly _tag: "Stack"; readonly of: TaskId }
  | { readonly _tag: "Learning"; readonly project_id: ProjectId | null; readonly subject: SubjectId }
  | { readonly _tag: "Review"; readonly of: TaskId }
  | { readonly _tag: "Summary"; readonly of: TaskId }
  | { readonly _tag: "WorkflowStep"; readonly of: TaskId }

export type ThreadKindFields = Pick<
  Task,
  "id" | "kind" | "task_type" | "project_id" | "parent_id" | "group_name" | "pen_id" | "labels" | "work_dir" | "use_worktree" | "learning_subject_id"
>

export const threadKindOf = (task: ThreadKindFields): ThreadKind => {
  const parent = task.parent_id ?? task.id
  if (task.kind === "review") {
    if (task.task_type === "summary") return { _tag: "Summary", of: parent }
    if (task.task_type === "workflow") return { _tag: "WorkflowStep", of: parent }
    return { _tag: "Review", of: parent }
  }
  switch (task.task_type) {
    case "assistant":
      return { _tag: "Assistant" }
    case "routine":
      return { _tag: "Routine", assistant: parent }
    case "pens":
      return { _tag: "PensRoot" }
    case "pen":
      return { _tag: "Pen", pen: task.pen_id }
    case "stack":
      return { _tag: "Stack", of: parent }
    case "learning": {
      const subject = task.learning_subject_id ?? null
      return subject !== null ? { _tag: "Learning", project_id: task.project_id, subject } : { _tag: "Scratch", project_id: task.project_id }
    }
    case "scratch":
      return { _tag: "Scratch", project_id: task.project_id }
    case "summary":
    case "workflow":
    case null:
      break
  }
  if (task.work_dir !== null) return { _tag: "Document", project_id: task.project_id, labels: task.labels }
  if (task.project_id === null) return task.group_name === null ? { _tag: "Scratch", project_id: null } : { _tag: "Group", group: task.group_name }
  return { _tag: "Code", project_id: task.project_id, worktree: task.use_worktree }
}

interface KindFacts {
  readonly onBoard: boolean
  readonly statuses: ReadonlySet<Status>
  readonly letter: string
}

const anyStatus: ReadonlySet<Status> = new Set(["backlog", "todo", "in_progress", "needs_attention", "in_review", "ready_for_merge", "done"])
const lastingStatuses: ReadonlySet<Status> = new Set(["todo", "in_progress", "needs_attention"])
const noStatus: ReadonlySet<Status> = new Set()

const facts: { readonly [Tag in ThreadKind["_tag"]]: KindFacts } = {
  Code: { onBoard: true, statuses: anyStatus, letter: "T" },
  Document: { onBoard: true, statuses: anyStatus, letter: "T" },
  Scratch: { onBoard: true, statuses: anyStatus, letter: "S" },
  Group: { onBoard: true, statuses: anyStatus, letter: "G" },
  Assistant: { onBoard: false, statuses: lastingStatuses, letter: "A" },
  Routine: { onBoard: false, statuses: anyStatus, letter: "A" },
  PensRoot: { onBoard: false, statuses: lastingStatuses, letter: "S" },
  Pen: { onBoard: false, statuses: lastingStatuses, letter: "S" },
  Stack: { onBoard: false, statuses: lastingStatuses, letter: "T" },
  Learning: { onBoard: false, statuses: lastingStatuses, letter: "S" },
  Review: { onBoard: false, statuses: noStatus, letter: "T" },
  Summary: { onBoard: false, statuses: noStatus, letter: "T" },
  WorkflowStep: { onBoard: false, statuses: noStatus, letter: "T" },
}

export const isOnBoard = (kind: ThreadKind): boolean => facts[kind._tag].onBoard
export const takesStatus = (kind: ThreadKind): boolean => facts[kind._tag].statuses.size > 0
export const canMoveTo = (kind: ThreadKind, status: Status): boolean => facts[kind._tag].statuses.has(status)
export const keyLetter = (kind: ThreadKind, projectKey: string | null): string => projectKey ?? facts[kind._tag].letter
