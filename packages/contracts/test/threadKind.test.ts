import { describe, expect, it } from "vite-plus/test"
import { PenId, ProjectId, SubjectId, TaskId } from "../src/ids.ts"
import type { Status } from "../src/task.ts"
import { canMoveTo, isOnBoard, keyLetter, takesStatus, threadKindOf, type ThreadKind, type ThreadKindFields } from "../src/threadKind.ts"

const task = TaskId.make("t-1")
const parent = TaskId.make("t-parent")
const project = ProjectId.make("p-1")
const pen = PenId.make("pen-1")
const subject = SubjectId.make("subject-1")

const row = (fields: Partial<ThreadKindFields>): ThreadKindFields => ({
  id: task,
  kind: "task",
  task_type: null,
  project_id: project,
  parent_id: null,
  group_name: null,
  pen_id: null,
  labels: [],
  work_dir: null,
  use_worktree: true,
  ...fields,
})

type Case = readonly [name: string, fields: Partial<ThreadKindFields>, kind: ThreadKind, onBoard: boolean, status: boolean, key: string]

const cases: ReadonlyArray<Case> = [
  ["a code task", {}, { _tag: "Code", project_id: project, worktree: true }, true, true, "HE"],
  [
    "code task without worktree, with labels",
    { use_worktree: false, labels: ["plan"] },
    { _tag: "Code", project_id: project, worktree: false },
    true,
    true,
    "HE",
  ],
  [
    "document task in project",
    { labels: ["artifact"], work_dir: "documents/t-1", use_worktree: false },
    { _tag: "Document", project_id: project, labels: ["artifact"] },
    true,
    true,
    "HE",
  ],
  [
    "document task in no project",
    { project_id: null, labels: ["diagram"], work_dir: "documents/t-1" },
    { _tag: "Document", project_id: null, labels: ["diagram"] },
    true,
    true,
    "T",
  ],
  ["a scratch task", { project_id: null, task_type: "scratch", use_worktree: false }, { _tag: "Scratch", project_id: null }, true, true, "S"],
  [
    "scratch task in project",
    { task_type: "scratch", work_dir: "/home/me/chat", use_worktree: false },
    { _tag: "Scratch", project_id: project },
    true,
    true,
    "HE",
  ],
  ["a group task", { project_id: null, group_name: "Web", use_worktree: false }, { _tag: "Group", group: "Web" }, true, true, "G"],
  ["task in project keeps project over group_name", { group_name: "Web" }, { _tag: "Code", project_id: project, worktree: true }, true, true, "HE"],
  ["projectless fallback is scratch", { project_id: null, use_worktree: false }, { _tag: "Scratch", project_id: null }, true, true, "S"],
  ["the assistant", { project_id: null, task_type: "assistant", work_dir: "assistant/t-1" }, { _tag: "Assistant" }, false, true, "A"],
  [
    "a routine run",
    { project_id: null, task_type: "routine", parent_id: parent, work_dir: "assistant/t-parent" },
    { _tag: "Routine", assistant: parent },
    false,
    true,
    "A",
  ],
  ["the pens thread", { project_id: null, task_type: "pens" }, { _tag: "PensRoot" }, false, true, "S"],
  ["a pen thread", { project_id: null, task_type: "pen", pen_id: pen, work_dir: "pens/pen-1" }, { _tag: "Pen", pen }, false, true, "S"],
  ["a pen thread without pen_id", { project_id: null, task_type: "pen" }, { _tag: "Pen", pen: null }, false, true, "S"],
  ["a stack thread", { task_type: "stack", parent_id: parent, use_worktree: false }, { _tag: "Stack", of: parent }, false, true, "HE"],
  [
    "a learning thread in project",
    { task_type: "learning", learning_subject_id: subject, use_worktree: false },
    { _tag: "Learning", project_id: project, subject },
    false,
    true,
    "HE",
  ],
  [
    "a learning thread in no project",
    { project_id: null, task_type: "learning", learning_subject_id: subject, use_worktree: false },
    { _tag: "Learning", project_id: null, subject },
    false,
    true,
    "S",
  ],
  [
    "a learning thread without subject falls back to scratch",
    { task_type: "learning", use_worktree: false },
    { _tag: "Scratch", project_id: project },
    true,
    true,
    "HE",
  ],
  ["a task in a pen is still a code task", { pen_id: pen }, { _tag: "Code", project_id: project, worktree: true }, true, true, "HE"],
  ["a review thread", { kind: "review", parent_id: parent, use_worktree: false }, { _tag: "Review", of: parent }, false, false, "HE"],
  ["a summary thread", { kind: "review", task_type: "summary", parent_id: parent }, { _tag: "Summary", of: parent }, false, false, "HE"],
  ["a workflow agent step", { kind: "review", task_type: "workflow", parent_id: parent }, { _tag: "WorkflowStep", of: parent }, false, false, "HE"],
  [
    "a review thread ignores task_type scratch",
    { kind: "review", task_type: "scratch", parent_id: parent },
    { _tag: "Review", of: parent },
    false,
    false,
    "HE",
  ],
  ["a task ignores review task_type summary", { task_type: "summary" }, { _tag: "Code", project_id: project, worktree: true }, true, true, "HE"],
]

describe("threadKindOf", () => {
  for (const [name, fields, expected, onBoard, status, key] of cases) {
    it(name, () => {
      const r = row(fields)
      const kind = threadKindOf(r)
      expect(kind).toEqual(expected)
      expect(isOnBoard(kind)).toBe(onBoard)
      expect(takesStatus(kind)).toBe(status)
      expect(keyLetter(kind, r.project_id === null ? null : "HE")).toBe(key)
    })
  }

  it("lasting threads are never reviewed, merged, done or parked", () => {
    const blocked: ReadonlyArray<Status> = ["in_review", "ready_for_merge", "done", "backlog"]
    for (const fields of [{ task_type: "assistant" }, { task_type: "pens" }, { task_type: "pen" }] as const) {
      const kind = threadKindOf(row({ project_id: null, ...fields }))
      for (const status of blocked) expect(canMoveTo(kind, status)).toBe(false)
      expect(canMoveTo(kind, "needs_attention")).toBe(true)
    }
    const learning = threadKindOf(row({ task_type: "learning", learning_subject_id: subject, use_worktree: false }))
    for (const status of blocked) expect(canMoveTo(learning, status)).toBe(false)
    expect(canMoveTo(learning, "in_progress")).toBe(true)
    const alone = threadKindOf(row({ project_id: null, task_type: "learning", learning_subject_id: subject, use_worktree: false }))
    for (const status of blocked) expect(canMoveTo(alone, status)).toBe(false)
    expect(canMoveTo(alone, "needs_attention")).toBe(true)
    expect(canMoveTo(threadKindOf(row({})), "ready_for_merge")).toBe(true)
    expect(canMoveTo(threadKindOf(row({ kind: "review", parent_id: parent })), "todo")).toBe(false)
  })
})
