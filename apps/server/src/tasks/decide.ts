import { Result } from "effect"
import { canMoveTo, Conflict, takesStatus, threadKindOf } from "@huntaway/contracts"
import type {
  AgentConfigId,
  ConflictReason,
  Invalid,
  NewTask,
  PenId,
  ProfileId,
  ProjectId,
  StartFrom,
  Task,
  TaskId,
  TaskPatch,
  Timestamp,
} from "@huntaway/contracts"
import type { Actor } from "../platform/Changes.ts"
import {
  checkBaseBranch,
  checkDependencies,
  checkExternalLinks,
  checkFanout,
  checkMarks,
  checkMergesInto,
  checkStartFrom,
  checkUrl,
  holding,
  indexTasks,
  invalid,
  isMerged,
  isScratch,
  orderLabels,
  placeholderTitle,
  rfc3339Utc,
  todosRefusal,
} from "./checks.ts"
import type { ProjectFacts, TaskIndex } from "./checks.ts"
import { heldReason, reaching, stackedBelow, stackedLevels, stackThreadHeir, stackWaits } from "./lanes.ts"

export type { ProjectFacts } from "./checks.ts"
export { heldReason, reaching, stackedLevels } from "./lanes.ts"

type FixedField = "id" | "profile_id" | "project_id" | "kind" | "number" | "key" | "queued_message" | "steering" | "created_at" | "updated_at"
export type TaskField = Exclude<keyof Task, FixedField>
export type TaskColumns = { -readonly [K in TaskField]?: Task[K] }

const conflict = (reason: ConflictReason, detail: string) => Result.fail(new Conflict({ reason, detail }))
const changes = (columns: TaskColumns, ...fields: ReadonlyArray<TaskField>) => fields.some((f) => Object.hasOwn(columns, f))
const withColumns = (before: Task, columns: TaskColumns): Task => Object.assign({}, before, columns)

export const sameStart = (a: StartFrom | null, b: StartFrom | null): boolean => {
  if (a === null || b === null) return a === b
  if (a.type === "branch") return b.type === "branch" && a.branch === b.branch
  if (a.type === "task") return b.type === "task" && a.task_id === b.task_id
  if (a.type === "commit") return b.type === "commit" && a.commit === b.commit
  return b.type === "pull_request" && a.number === b.number && a.repo === b.repo
}

export const previewFor = (template: string, prUrl: string | null): string | null => {
  const n = prUrl === null ? undefined : /^https?:\/\/[^/]+\/[^/]+\/[^/]+\/pull\/(\d+)/.exec(prUrl)?.[1]
  return n === undefined ? null : template.replaceAll("{pr}", n)
}

export const deriveColumns = (before: Task, columns: TaskColumns, now: Timestamp, previews: string | null = null): TaskColumns => {
  const out: TaskColumns = { ...columns }
  if (previews !== null && changes(columns, "pr_url") && !changes(columns, "preview_url")) {
    const own = before.preview_url !== null && before.preview_url !== previewFor(previews, before.pr_url)
    const preview = previewFor(previews, columns.pr_url ?? null)
    if (!own && preview !== before.preview_url) out.preview_url = preview
  }
  const after = (): Task => withColumns(before, out)
  if (changes(columns, "status", "resolution")) {
    const t = after()
    if (t.status === "done") {
      out.resolution = t.resolution ?? "done"
      out.done_at = t.done_at ?? now
    } else {
      out.resolution = null
      out.done_at = null
    }
  }
  if (changes(columns, "status") && after().status === "done" && after().restack !== null) out.restack = null
  if (changes(columns, "status", "merging", "resolution")) {
    const t = after()
    if (t.stack_run !== null && !(t.status === "ready_for_merge" || (t.status === "needs_attention" && t.merging) || isMerged(t))) out.stack_run = null
  }
  if (changes(columns, "status") && !changes(columns, "remerge")) {
    const t = after()
    if (t.remerge && t.status !== "in_progress" && t.status !== "needs_attention") out.remerge = false
  }
  if (changes(columns, "status", "merging", "remerge")) {
    const t = after()
    if (t.merge_approval !== null && !t.merging && !t.remerge) out.merge_approval = null
  }
  if (changes(columns, "status") && !changes(columns, "review_unread")) {
    const into = after().status === "in_review"
    if (into && before.status !== "in_review") out.review_unread = true
    else if (!into && before.review_unread === true) out.review_unread = false
  }
  if (before.settled_at != null && !changes(columns, "settled_at")) {
    const intoAttention = changes(columns, "status") && after().status === "needs_attention" && before.status !== "needs_attention"
    const newAttention = changes(columns, "attention_reason") && columns.attention_reason != null && columns.attention_reason !== before.attention_reason
    const runActivity = changes(columns, "running") && columns.running !== before.running
    if (intoAttention || newAttention || runActivity) out.settled_at = null
  }
  return out
}

export type PrApproval =
  | { readonly _tag: "NotRequired" }
  | { readonly _tag: "Required"; readonly url: string | null; readonly approved: boolean; readonly error: string | null }

export interface UpdateFacts {
  readonly project: ProjectFacts | null
  readonly running: boolean
  readonly configs: ReadonlyArray<AgentConfigId>
  readonly tasks: ReadonlyArray<Task>
  readonly gitWork: boolean
  readonly worktreeFolderExists: boolean
  readonly startCommit: string | null
  readonly prApproval: PrApproval
  readonly endOfMergeQueue: number
  readonly pen?: PenId | null | undefined
  readonly leadHolds?: string | null | undefined
}

export interface Decision {
  readonly columns: TaskColumns
  readonly notes: ReadonlyArray<string>
}

const ownFolderKinds: ReadonlySet<string> = new Set(["Scratch", "Assistant", "Routine", "PensRoot", "Pen", "Stack", "Learning", "Document"])
const lastingLabel: Readonly<Record<string, string>> = {
  Assistant: "the assistant",
  Pen: "a pen's thread",
  PensRoot: "the pens thread",
  Stack: "a stack's thread",
  Learning: "a learning thread",
}

export const retargetColumns = (t: Task, target: Task | null, tasks: TaskIndex, startCommit: string | null): TaskColumns => {
  const out: TaskColumns = { merges_into: target?.id ?? null }
  const sf = t.start_from
  const fromOld = sf?.type === "task" && sf.task_id === t.merges_into
  if (t.branch === null) {
    if (sf === null || fromOld) {
      out.start_from = target === null ? null : { type: "task", task_id: target.id }
      out.base_branch = null
    }
    return out
  }
  const old = t.merges_into === null ? undefined : tasks.get(t.merges_into)
  const following = fromOld || t.base_branch === null || old === undefined || t.base_branch === old.branch
  if (fromOld) out.start_from = startCommit === null ? null : { type: "commit", commit: startCommit }
  if (following) out.base_branch = target?.branch ?? null
  return out
}

const mergesIntoColumns = (
  before: Task,
  given: string | null,
  columns: TaskColumns,
  facts: UpdateFacts,
  tasks: TaskIndex,
): Result.Result<TaskColumns | null, Invalid | Conflict> =>
  Result.gen(function* () {
    const project = facts.project
    if (project === null || before.kind !== "task") return yield* invalid("merges_into", "merges_into is for a task in a project")
    const target = yield* checkMergesInto(tasks, project, before, given)
    if ((target?.id ?? null) === before.merges_into) return null
    if (target !== null && !(columns.use_worktree ?? (before.use_worktree || before.branch !== null)))
      return yield* invalid("merges_into", "merges_into is for a task with a worktree")
    if (before.status === "done") return yield* invalid("merges_into", "the task is done, so what it merged into stays as it was")
    if (before.merging) return yield* conflict("merging", "the task is merging: move it out of Ready for merge to change what it merges into")
    const out = retargetColumns(before, target, tasks, facts.startCommit)
    return changes(columns, "start_from", "base_branch") ? { merges_into: out.merges_into ?? null } : out
  })

export const decideUpdate = (before: Task, patch: TaskPatch, facts: UpdateFacts, actor: Actor, now: Timestamp): Result.Result<Decision, Invalid | Conflict> =>
  Result.gen(function* () {
    const kind = threadKindOf(before)
    const status = patch.status
    const tasks = indexTasks(facts.tasks)
    const isUser = actor._tag === "User" || actor._tag === "Device"

    if (status !== undefined && (actor._tag === "Agent" || (isUser && patch.todos_override !== true))) {
      const items = holding(before, status)
      if (items.length > 0) return yield* conflict("todos_unfinished", todosRefusal(items, actor._tag === "Agent"))
    }
    if (status !== undefined && status !== before.status && takesStatus(kind) && !canMoveTo(kind, status))
      return yield* invalid("status", `${lastingLabel[kind._tag] ?? "this thread"} can't go to review, merge, Done or Backlog`)
    if (status !== undefined && status !== before.status && before.status === "todo" && facts.leadHolds != null)
      return yield* invalid("status", `its lead is working in it: ${facts.leadHolds}'s run has its worktree, so move it once that run ends`)

    const toMerge = status === "ready_for_merge" && before.status !== "ready_for_merge" && before.kind === "task"
    const ownFolder = ownFolderKinds.has(kind._tag)
    const incomingWork = facts.tasks.some((t) => t.merges_into === before.id && t.kind === "task" && !isScratch(t))
    const nothingToMerge = toMerge && (ownFolder || !(facts.project !== null && facts.project.is_git && (incomingWork || facts.gitWork)))

    const columns: TaskColumns = { ...(yield* checkMarks(before, patch)) }
    if (patch.title !== undefined) {
      const title = patch.title.trim()
      if (title === "") return yield* invalid("title", "title must be a non-empty string")
      columns.title = title
    }
    if (patch.title_pinned !== undefined) columns.title_pinned = patch.title_pinned
    if (patch.description !== undefined) columns.description = patch.description ?? ""
    if (patch.position !== undefined) columns.position = patch.position
    if (patch.use_worktree !== undefined) columns.use_worktree = patch.use_worktree
    if (patch.model !== undefined) columns.model = patch.model
    if (patch.base_branch !== undefined) columns.base_branch = yield* checkBaseBranch(patch.base_branch)

    if (patch.start_from !== undefined) {
      if (facts.project === null) return yield* invalid("start_from", "start_from is for a task in a project")
      const sf = yield* checkStartFrom(tasks, facts.project, before.id, patch.start_from)
      if (sf !== null) {
        if (!(columns.use_worktree ?? before.use_worktree)) return yield* invalid("start_from", "start_from is for a task with a worktree")
        if (columns.base_branch != null) return yield* invalid("start_from", "give start_from or base_branch, not both")
      }
      if (before.branch !== null && !sameStart(sf, before.start_from))
        return yield* conflict("worktree_made", `the task's branch ${before.branch} exists already, so it starts from where it did`)
      if (sf !== null && !changes(columns, "base_branch")) columns.base_branch = null
      columns.start_from = sf
    } else if (columns.base_branch != null && before.start_from !== null) columns.start_from = null

    const worktreeSettings = changes(columns, "use_worktree", "base_branch", "start_from")
    const retarget = patch.merges_into === undefined ? null : yield* mergesIntoColumns(before, patch.merges_into, columns, facts, tasks)

    if (facts.pen !== undefined && facts.pen !== before.pen_id) columns.pen_id = facts.pen
    if (patch.labels !== undefined) {
      if (before.kind !== "task") return yield* invalid("labels", "only a task can have labels")
      columns.labels = orderLabels(patch.labels)
    }
    if (columns.title !== undefined && columns.title !== before.title && patch.title_pinned === undefined) columns.title_pinned = true
    if (before.project_id === null && columns.use_worktree === true) return yield* invalid("use_worktree", "a task without a project can't have a worktree")
    if (ownFolder && columns.use_worktree === true)
      return yield* invalid("use_worktree", "a scratch task, or one that makes only documents, can't have a worktree")
    if (patch.preview_url !== undefined) columns.preview_url = yield* checkUrl("preview_url", patch.preview_url)
    if (patch.pr_url !== undefined) columns.pr_url = yield* checkUrl("pr_url", patch.pr_url)
    if (patch.external_links !== undefined) columns.external_links = yield* checkExternalLinks(patch.external_links)
    if (patch.effort !== undefined) columns.effort = patch.effort
    if (patch.permission_mode !== undefined) columns.permission_mode = patch.permission_mode
    if (patch.claude_config_id !== undefined) {
      if (before.session_id !== null || before.running || facts.running)
        return yield* conflict("has_session", "the agent has already started with its Claude config")
      if (!facts.configs.includes(patch.claude_config_id))
        return yield* invalid("claude_config_id", "claude_config_id must be one of the project's (or profile's) Claude configs")
      columns.claude_config_id = patch.claude_config_id
    }
    if (patch.depends_on !== undefined) {
      if (before.kind !== "task") return yield* invalid("depends_on", "only tasks can have dependencies")
      columns.depends_on = yield* checkDependencies(tasks, before.id, before.project_id, patch.depends_on)
    }
    if (patch.resolution !== undefined) {
      if (patch.resolution !== null && (status ?? before.status) !== "done") return yield* invalid("resolution", "resolution can only be set on a done task")
      columns.resolution = patch.resolution
    }
    if (patch.done_at !== undefined) {
      if ((status ?? before.status) !== "done") return yield* invalid("done_at", "done_at can only be set on a done task")
      const at = rfc3339Utc(patch.done_at)
      if (at === null) return yield* invalid("done_at", "done_at must be an RFC 3339 time")
      columns.done_at = at
    }

    const remerge = patch.remerge === true
    if (remerge && !(before.merging && facts.running && status === "in_progress"))
      return yield* invalid("remerge", "remerge only takes a task out of the merge queue while its agent is merging it, with status in_progress")
    if (remerge && before.merge_approval === "pending")
      return yield* invalid(
        "remerge",
        "the merge hasn't been approved yet, so it isn't in the merge queue to step out of: summarize what will be merged and end your turn",
      )

    let merge = false
    if (status !== undefined) {
      columns.status = status
      merge = toMerge
      if (status !== "needs_attention") columns.attention_reason = null
      if (status !== "in_progress" && before.waiting) columns.waiting = false
      if (merge || (status !== "ready_for_merge" && status !== "needs_attention")) columns.merging = merge
      if (merge && before.merge_approval !== "approved") columns.merge_approval = null
      if (merge) columns.stack_run = null
      if (remerge) columns.remerge = true
      if (before.agent_wait !== null && status !== before.status) columns.agent_wait = { ...before.agent_wait, moved_to: status }
      if (status === "in_review" && isUser) columns.review_unread = false
      if (status === "needs_attention" && before.status !== "needs_attention" && patch.settled === undefined && isUser && before.settled_at != null)
        columns.settled_at = before.settled_at
    }
    if (patch.review_unread !== undefined) columns.review_unread = patch.review_unread
    if (patch.settled !== undefined) {
      if (patch.settled && before.settled_at == null) columns.settled_at = now
      else if (!patch.settled && before.settled_at != null) columns.settled_at = null
    }

    const unmade =
      before.worktree_state === "none" ||
      (before.worktree_state === "error" && before.branch === null && (before.worktree_path === null || !facts.worktreeFolderExists))
    if (worktreeSettings && before.worktree_state === "error" && unmade) {
      columns.worktree_state = "none"
      columns.worktree_error = null
    }
    if (worktreeSettings && !unmade) return yield* conflict("worktree_made", "tear down the worktree before changing worktree settings")
    if (retarget !== null) Object.assign(columns, retarget)
    if (merge && (before.running || facts.running))
      return yield* conflict("agent_running", "the agent is still running; wait for it to finish before moving the task to Ready for merge")

    const notes: Array<string> = []
    if (merge && nothingToMerge) {
      merge = false
      delete columns.position
      columns.status = "done"
      columns.merging = false
      notes.push(
        kind._tag === "Scratch"
          ? "Nothing to merge (a scratch task has no repository), so it's done"
          : ownFolder
            ? "Nothing to merge (the board keeps the task's documents), so it's done"
            : "Nothing to merge (the task has no changes), so it's done",
      )
    }
    if (merge && !remerge && facts.prApproval._tag === "Required") {
      const approval = facts.prApproval
      if (patch.pr_url === undefined && approval.url !== before.pr_url)
        return yield* conflict("changed_meanwhile", "the task's pull request changed meanwhile; try again")
      if (approval.error !== null)
        return yield* conflict("pr_not_approved", `can't move the task to Ready for merge until its pull request is approved on GitHub: ${approval.error}`)
      if (!approval.approved)
        return yield* conflict("pr_not_approved", "the task's pull request has no approving review on GitHub yet, so it can't go to Ready for merge")
    }
    if (merge && columns.position === undefined) columns.position = facts.endOfMergeQueue
    if (remerge) notes.push("Stepped out of the merge queue to make changes; it rejoins the queue when its agent is done")
    const after = withColumns(before, columns)
    if (merge && stackWaits(facts.tasks, after)) {
      const key = stackedBelow(facts.tasks, after)?.task?.key ?? "the task it lands after"
      notes.push(after.restack !== null ? `Waits to be restacked onto where ${key} went` : `Waits for ${key}, which it lands after, to be merged`)
    }
    if (retarget !== null && Object.hasOwn(columns, "merges_into")) {
      const target = columns.merges_into == null ? undefined : tasks.get(columns.merges_into)
      const where = target?.key ?? "the base branch"
      notes.push(before.branch !== null ? `Merges into ${where} now: its pull request, if it has one, needs its base changed` : `Merges into ${where} now`)
    }
    return { columns: deriveColumns(before, columns, now, facts.project?.pr_preview_url ?? null), notes }
  })

export type NumberFamily = "project" | "group" | "scratch" | "assistant"
export type Place =
  | { readonly _tag: "Project"; readonly project: ProjectFacts }
  | { readonly _tag: "Scratch"; readonly profile_id: ProfileId }
  | { readonly _tag: "Group"; readonly profile_id: ProfileId; readonly group: string; readonly projects: number }

export interface CreateFacts {
  readonly place: Place
  readonly configs: ReadonlyArray<AgentConfigId>
  readonly tasks: ReadonlyArray<Task>
}
export interface NewRow {
  readonly family: NumberFamily
  readonly profile_id: ProfileId
  readonly project_id: ProjectId | null
  readonly columns: TaskColumns & { readonly title: string }
  readonly generateTitle: boolean
}

const pickConfig = (configs: ReadonlyArray<AgentConfigId>, given: AgentConfigId | null | undefined): Result.Result<AgentConfigId | null, Invalid> =>
  given == null || given === ""
    ? Result.succeed(configs[0] ?? null)
    : configs.includes(given)
      ? Result.succeed(given)
      : invalid("claude_config_id", "claude_config_id must be one of the project's (or profile's) Claude configs")

export const decideCreate = (input: NewTask, facts: CreateFacts, now: Timestamp): Result.Result<NewRow, Invalid | Conflict> =>
  Result.gen(function* () {
    const place = facts.place
    const description = input.description ?? ""
    const given = (input.title ?? "").trim()
    const generateTitle = given === "" && description.trim() !== ""
    let title = given
    if (title === "") {
      if (generateTitle) title = placeholderTitle(description)
      else if (place._tag === "Scratch") title = "New scratch task"
      else return yield* invalid("title", "title or description is required")
    }
    if (place._tag === "Project" && place.project.archived)
      return yield* conflict("archived", `the project "${place.project.name}" is archived; unarchive it in the board's settings first`)
    const status = input.status ?? "todo"
    const resolution = place._tag === "Group" ? null : (input.resolution ?? null)
    if (resolution !== null && status !== "done") return yield* invalid("resolution", "resolution can only be set on a done task")
    const dependsOn = input.depends_on ?? []
    const columns: TaskColumns & { title: string } = {
      title,
      description,
      status,
      resolution: status === "done" ? (resolution ?? "done") : null,
      done_at: status === "done" ? now : null,
      model: input.model ?? null,
      effort: input.effort ?? null,
      output_style: input.output_style?.trim() || null,
      claude_config_id: yield* pickConfig(facts.configs, input.claude_config_id),
      labels: orderLabels(input.labels ?? []),
      external_links: yield* checkExternalLinks(input.external_links ?? null),
      fanout_id: yield* checkFanout(input.fanout_id),
      use_worktree: false,
    }
    const row = (family: NumberFamily, profile_id: ProfileId, project_id: ProjectId | null): NewRow => ({
      family,
      profile_id,
      project_id,
      columns,
      generateTitle,
    })

    if (place._tag === "Scratch") {
      if (input.use_worktree === true || dependsOn.length > 0) return yield* invalid("use_worktree", "a scratch task can't have a worktree or dependencies")
      columns.task_type = "scratch"
      return row("scratch", place.profile_id, null)
    }
    if (place._tag === "Group") {
      const group = place.group.trim()
      if (group === "" || place.projects === 0) return yield* invalid("group", "group must name a group of the profile's projects")
      if (dependsOn.length > 0) return yield* invalid("depends_on", "a group task can't have dependencies")
      if (input.task_type === "scratch") return yield* invalid("task_type", "a group task can't be a scratch task")
      columns.group_name = group
      return row("group", place.profile_id, null)
    }
    const project = place.project
    const tasks = indexTasks(facts.tasks)
    const taskType = input.task_type ?? null
    const useWorktree = taskType === null && (input.use_worktree ?? (project.use_worktrees && project.is_git))
    const startFrom = yield* checkStartFrom(tasks, project, null, input.start_from)
    if (startFrom !== null && !useWorktree) return yield* invalid("start_from", "start_from is for a task with a worktree")
    const target = yield* checkMergesInto(tasks, project, null, input.merges_into)
    if (target !== null && !useWorktree) return yield* invalid("merges_into", "merges_into is for a task with a worktree")
    columns.use_worktree = useWorktree
    columns.task_type = taskType
    columns.depends_on = dependsOn.length > 0 ? yield* checkDependencies(tasks, null, project.id, dependsOn) : []
    columns.start_from = startFrom ?? (target === null ? null : { type: "task", task_id: target.id })
    columns.merges_into = target?.id ?? null
    return row("project", project.profile_id, project.id)
  })

export const decideDeleted = (gone: Task, tasks: ReadonlyArray<Task>): ReadonlyArray<{ readonly id: TaskId; readonly columns: TaskColumns }> => {
  const others = tasks.filter((t) => t.id !== gone.id)
  const out = new Map<TaskId, TaskColumns>()
  const add = (id: TaskId, columns: TaskColumns) => out.set(id, { ...out.get(id), ...columns })
  for (const t of others) if (t.depends_on.includes(gone.id)) add(t.id, { depends_on: t.depends_on.filter((d) => d !== gone.id) })
  const heir = stackThreadHeir(others, gone.id)
  if (heir !== null) for (const t of others) if (t.task_type === "stack" && t.parent_id === gone.id) add(t.id, { parent_id: heir.id })
  if (isMerged(gone)) {
    const index = indexTasks(others)
    let onward = gone.merges_into === null ? undefined : index.get(gone.merges_into)
    for (let i = 0; i < 16 && onward !== undefined && isMerged(onward); i++) onward = onward.merges_into === null ? undefined : index.get(onward.merges_into)
    const next = onward !== undefined && onward.status !== "done" ? onward : null
    for (const x of others) {
      if (x.merges_into !== gone.id || x.kind !== "task" || (x.status === "done" && !isMerged(x))) continue
      const columns: TaskColumns = { merges_into: next?.id ?? null }
      if (x.status !== "done" && x.branch !== null && (x.base_branch === null || x.base_branch === gone.branch))
        columns.base_branch = next?.branch ?? gone.base_branch
      add(x.id, columns)
    }
  } else {
    const flag = (x: Task, stacked: boolean) => {
      if (x.status === "done" || x.kind !== "task" || x.running) return
      add(x.id, { status: "needs_attention", attention_reason: heldReason(gone.key, true, stacked), merging: false, remerge: false, merge_approval: null })
    }
    for (const x of reaching(others, gone.id)) flag(x, false)
    for (const x of stackedLevels(others, gone.id)) flag(x, true)
  }
  return [...out].map(([id, columns]) => ({ id, columns }))
}
