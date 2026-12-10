import { Schema } from "effect"
import {
  AgentWait,
  BackgroundWork,
  Carries,
  ChangeSummary,
  Context,
  DocumentLabel,
  Effort,
  ExternalLink,
  ModelFallback,
  PermissionMode,
  PrChecks,
  Resolution,
  Review,
  Rewind,
  StartFrom,
  Status,
  Steer,
  TaskKind,
  TaskServer,
  TaskType,
  Todo,
  TrackedItem,
  WorktreeState,
} from "./task.ts"
import type { Task } from "./task.ts"
import { AgentConfigId, PenId, ProfileId, ProjectId, SubjectId, TaskId } from "./ids.ts"
import { Timestamp } from "./time.ts"

// Compact wire representation and field-level delta patches for `Task` (HE-159).
//
// A full `Task` has 76+ fields, ~55 of which are `null`, `false`, `""` or `[]` on a typical task. In a compact board
// snapshot (`board.watch` with `compact: true`), fields equal to `TASK_DEFAULTS` are omitted on the wire and restored
// on the client by `expandTask`. For live updates (`deltas: true`), `diffTask` produces a `TaskDelta` containing only
// the fields that changed since the previous version sent on that stream.

const EMPTY_LABELS: ReadonlyArray<DocumentLabel> = []
const EMPTY_LINKS: ReadonlyArray<ExternalLink> = []
const EMPTY_TODOS: ReadonlyArray<Todo> = []
const EMPTY_TRACKED: ReadonlyArray<TrackedItem> = []
const EMPTY_DEPS: ReadonlyArray<TaskId> = []
const EMPTY_SERVERS: ReadonlyArray<TaskServer> = []
const EMPTY_STEERING: ReadonlyArray<Steer> = []
const EMPTY_AUTO_ALLOW: ReadonlyArray<string> = []
const EMPTY_SUMMARIES: ReadonlyArray<ChangeSummary> = []
const DEFAULT_WORKTREE_STATE: WorktreeState = "none"

/**
 * Default values omitted from `CompactTask` on the wire and restored by `expandTask`. Required identity, status and
 * timestamp fields are always sent.
 */
export const TASK_DEFAULTS = {
  project_id: null,
  parent_id: null,
  task_type: null,
  labels: EMPTY_LABELS,
  group_name: null,
  pen_id: null,
  fanout_id: null,
  created_by: null,
  lead_id: null,
  learning_subject_id: null,
  assistant_project_id: null,
  work_dir: null,
  title_pinned: false,
  description: "",
  resolution: null,
  done_at: null,
  attention_reason: null,
  starred: false,
  remind_at: null,
  reminder: null,
  preview_url: null,
  pr_url: null,
  pr_checks: null,
  external_links: EMPTY_LINKS,
  todos: EMPTY_TODOS,
  tracked: EMPTY_TRACKED,
  context: null,
  document_at: null,
  use_worktree: false,
  worktree_path: null,
  worktree_state: DEFAULT_WORKTREE_STATE,
  worktree_error: null,
  branch: null,
  base_branch: null,
  set_branch: null,
  start_from: null,
  merges_into: null,
  carries: null,
  restack: null,
  github_stack: null,
  stack_title: null,
  stack_description: null,
  stack_pinned: false,
  stack_run: null,
  merging: false,
  remerge: false,
  merge_approval: null,
  depends_on: EMPTY_DEPS,
  waiting: false,
  session_id: null,
  running: false,
  run_started_at: null,
  steerable: false,
  limit_reset_at: null,
  model_fallback: null,
  agent_wait: null,
  background_work: null,
  servers: EMPTY_SERVERS,
  queued_message: null,
  steering: EMPTY_STEERING,
  model: null,
  effort: null,
  permission_mode: null,
  output_style: null,
  claude_config_id: null,
  auto_allow: EMPTY_AUTO_ALLOW,
  review: null,
  review_unread: false,
  settled_at: null,
  summaries: EMPTY_SUMMARIES,
  rewind: null,
} as const

const optionalTaskFields = {
  project_id: Schema.optionalKey(Schema.NullOr(ProjectId)),
  parent_id: Schema.optionalKey(Schema.NullOr(TaskId)),
  task_type: Schema.optionalKey(Schema.NullOr(TaskType)),
  labels: Schema.optionalKey(Schema.Array(DocumentLabel)),
  group_name: Schema.optionalKey(Schema.NullOr(Schema.String)),
  pen_id: Schema.optionalKey(Schema.NullOr(PenId)),
  fanout_id: Schema.optionalKey(Schema.NullOr(Schema.String)),
  created_by: Schema.optionalKey(Schema.NullOr(TaskId)),
  lead_id: Schema.optionalKey(Schema.NullOr(TaskId)),
  learning_subject_id: Schema.optionalKey(Schema.NullOr(SubjectId)),
  assistant_project_id: Schema.optionalKey(Schema.NullOr(ProjectId)),
  work_dir: Schema.optionalKey(Schema.NullOr(Schema.String)),
  title_pinned: Schema.optionalKey(Schema.Boolean),
  description: Schema.optionalKey(Schema.String),
  resolution: Schema.optionalKey(Schema.NullOr(Resolution)),
  done_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  attention_reason: Schema.optionalKey(Schema.NullOr(Schema.String)),
  starred: Schema.optionalKey(Schema.Boolean),
  remind_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  reminder: Schema.optionalKey(Schema.NullOr(Schema.String)),
  preview_url: Schema.optionalKey(Schema.NullOr(Schema.String)),
  pr_url: Schema.optionalKey(Schema.NullOr(Schema.String)),
  pr_checks: Schema.optionalKey(Schema.NullOr(PrChecks)),
  external_links: Schema.optionalKey(Schema.Array(ExternalLink)),
  todos: Schema.optionalKey(Schema.Array(Todo)),
  tracked: Schema.optionalKey(Schema.Array(TrackedItem)),
  context: Schema.optionalKey(Schema.NullOr(Context)),
  document_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  use_worktree: Schema.optionalKey(Schema.Boolean),
  worktree_path: Schema.optionalKey(Schema.NullOr(Schema.String)),
  worktree_state: Schema.optionalKey(WorktreeState),
  worktree_error: Schema.optionalKey(Schema.NullOr(Schema.String)),
  branch: Schema.optionalKey(Schema.NullOr(Schema.String)),
  base_branch: Schema.optionalKey(Schema.NullOr(Schema.String)),
  set_branch: Schema.optionalKey(Schema.NullOr(Schema.String)),
  start_from: Schema.optionalKey(Schema.NullOr(StartFrom)),
  merges_into: Schema.optionalKey(Schema.NullOr(TaskId)),
  carries: Schema.optionalKey(Schema.NullOr(Carries)),
  restack: Schema.optionalKey(Schema.NullOr(Schema.Literals(["due", "conflict"]))),
  github_stack: Schema.optionalKey(Schema.NullOr(Schema.Int)),
  stack_title: Schema.optionalKey(Schema.NullOr(Schema.String)),
  stack_description: Schema.optionalKey(Schema.NullOr(Schema.String)),
  stack_pinned: Schema.optionalKey(Schema.Boolean),
  stack_run: Schema.optionalKey(Schema.NullOr(Schema.String)),
  merging: Schema.optionalKey(Schema.Boolean),
  remerge: Schema.optionalKey(Schema.Boolean),
  merge_approval: Schema.optionalKey(Schema.NullOr(Schema.Literals(["pending", "approved"]))),
  depends_on: Schema.optionalKey(Schema.Array(TaskId)),
  waiting: Schema.optionalKey(Schema.Boolean),
  session_id: Schema.optionalKey(Schema.NullOr(Schema.String)),
  running: Schema.optionalKey(Schema.Boolean),
  run_started_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  steerable: Schema.optionalKey(Schema.Boolean),
  limit_reset_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  model_fallback: Schema.optionalKey(Schema.NullOr(ModelFallback)),
  agent_wait: Schema.optionalKey(Schema.NullOr(AgentWait)),
  background_work: Schema.optionalKey(Schema.NullOr(BackgroundWork)),
  servers: Schema.optionalKey(Schema.Array(TaskServer)),
  queued_message: Schema.optionalKey(Schema.NullOr(Schema.String)),
  steering: Schema.optionalKey(Schema.Array(Steer)),
  model: Schema.optionalKey(Schema.NullOr(Schema.String)),
  effort: Schema.optionalKey(Schema.NullOr(Effort)),
  permission_mode: Schema.optionalKey(Schema.NullOr(PermissionMode)),
  output_style: Schema.optionalKey(Schema.NullOr(Schema.String)),
  claude_config_id: Schema.optionalKey(Schema.NullOr(AgentConfigId)),
  auto_allow: Schema.optionalKey(Schema.Array(Schema.String)),
  review: Schema.optionalKey(Schema.NullOr(Review)),
  review_unread: Schema.optionalKey(Schema.Boolean),
  settled_at: Schema.optionalKey(Schema.NullOr(Timestamp)),
  summaries: Schema.optionalKey(Schema.Array(ChangeSummary)),
  rewind: Schema.optionalKey(Schema.NullOr(Rewind)),
  detail_omitted: Schema.optionalKey(Schema.Boolean),
}

/** A `Task` with default (`null`, `false`, `""`, `[]`, `"none"`) fields omitted on the wire. */
export const CompactTask = Schema.Struct({
  id: TaskId,
  profile_id: ProfileId,
  kind: TaskKind,
  number: Schema.Int,
  key: Schema.String,
  position: Schema.Finite,
  title: Schema.String,
  status: Status,
  cost_usd: Schema.Finite,
  last_activity_at: Timestamp,
  created_at: Timestamp,
  updated_at: Timestamp,
  ...optionalTaskFields,
})
export type CompactTask = typeof CompactTask.Type

/** A field-level patch of a `Task` (only the fields that changed). */
export const TaskDelta = Schema.Struct({
  profile_id: Schema.optionalKey(ProfileId),
  kind: Schema.optionalKey(TaskKind),
  number: Schema.optionalKey(Schema.Int),
  key: Schema.optionalKey(Schema.String),
  position: Schema.optionalKey(Schema.Finite),
  title: Schema.optionalKey(Schema.String),
  status: Schema.optionalKey(Status),
  cost_usd: Schema.optionalKey(Schema.Finite),
  last_activity_at: Schema.optionalKey(Timestamp),
  created_at: Schema.optionalKey(Timestamp),
  updated_at: Schema.optionalKey(Timestamp),
  ...optionalTaskFields,
})
export type TaskDelta = typeof TaskDelta.Type

type Mutable<T> = { -readonly [K in keyof T]: T[K] }
type OptionalKey = keyof typeof optionalTaskFields
type DeltaKey = keyof TaskDelta

const OPTIONAL_KEYS: ReadonlyArray<OptionalKey> = [
  "project_id",
  "parent_id",
  "task_type",
  "labels",
  "group_name",
  "pen_id",
  "fanout_id",
  "created_by",
  "lead_id",
  "learning_subject_id",
  "assistant_project_id",
  "work_dir",
  "title_pinned",
  "description",
  "resolution",
  "done_at",
  "attention_reason",
  "starred",
  "remind_at",
  "reminder",
  "preview_url",
  "pr_url",
  "pr_checks",
  "external_links",
  "todos",
  "tracked",
  "context",
  "document_at",
  "use_worktree",
  "worktree_path",
  "worktree_state",
  "worktree_error",
  "branch",
  "base_branch",
  "set_branch",
  "start_from",
  "merges_into",
  "carries",
  "restack",
  "github_stack",
  "stack_title",
  "stack_description",
  "stack_pinned",
  "stack_run",
  "merging",
  "remerge",
  "merge_approval",
  "depends_on",
  "waiting",
  "session_id",
  "running",
  "run_started_at",
  "steerable",
  "limit_reset_at",
  "model_fallback",
  "agent_wait",
  "background_work",
  "servers",
  "queued_message",
  "steering",
  "model",
  "effort",
  "permission_mode",
  "output_style",
  "claude_config_id",
  "auto_allow",
  "review",
  "review_unread",
  "settled_at",
  "summaries",
  "rewind",
  "detail_omitted",
]

const DELTA_KEYS: ReadonlyArray<DeltaKey> = [
  "profile_id",
  "kind",
  "number",
  "key",
  "position",
  "title",
  "status",
  "cost_usd",
  "last_activity_at",
  "created_at",
  "updated_at",
  ...OPTIONAL_KEYS,
]

const sameValue = (a: unknown, b: unknown): boolean => {
  if (Object.is(a, b)) return true
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((x, i) => sameValue(x, b[i]))
  if (Array.isArray(b)) return false
  const ka = Object.keys(a)
  if (ka.length !== Object.keys(b).length) return false
  return ka.every((k) => Object.hasOwn(b, k) && sameValue(Reflect.get(a, k), Reflect.get(b, k)))
}

const isDefault = (key: OptionalKey, value: unknown): boolean => {
  if (value === undefined) return true
  if (key === "detail_omitted") return value !== true
  const def: unknown = TASK_DEFAULTS[key]
  if (Array.isArray(def)) return Array.isArray(value) && value.length === 0
  return value === def
}

/** Strips default fields (`TASK_DEFAULTS`) from `task` for wire transmission in a compact snapshot. */
export const compactTask = (task: Task): CompactTask => {
  const out: Mutable<CompactTask> = {
    id: task.id,
    profile_id: task.profile_id,
    kind: task.kind,
    number: task.number,
    key: task.key,
    position: task.position,
    title: task.title,
    status: task.status,
    cost_usd: task.cost_usd,
    last_activity_at: task.last_activity_at,
    created_at: task.created_at,
    updated_at: task.updated_at,
  }
  for (const key of OPTIONAL_KEYS) {
    const value: unknown = Reflect.get(task, key)
    if (value !== undefined && !isDefault(key, value)) Reflect.set(out, key, value)
  }
  return out
}

/** Restores omitted default fields on a `CompactTask` back into a full `Task`. */
export const expandTask = (compact: CompactTask): Task => Object.assign({}, TASK_DEFAULTS, compact)

/**
 * Returns a `TaskDelta` containing only the fields of `next` that differ from `prev`, or `null` when every field is
 * identical. Used by `Board.watch` when a subscriber opts into `deltas: true`.
 */
export const diffTask = (prev: Task, next: Task): TaskDelta | null => {
  const patch: Mutable<TaskDelta> = {}
  let changed = false
  for (const key of DELTA_KEYS) {
    const before: unknown = Reflect.get(prev, key)
    const after: unknown = Reflect.get(next, key)
    if (sameValue(before, after)) continue
    if (after === undefined) {
      if (key === "detail_omitted") {
        patch.detail_omitted = false
        changed = true
      }
      continue
    }
    Reflect.set(patch, key, after)
    changed = true
  }
  return changed ? patch : null
}

/** Applies a `TaskDelta` onto `prev`, preserving every unchanged field. */
export const applyTaskDelta = (prev: Task, delta: TaskDelta): Task => {
  const next: Task = Object.assign({}, prev, delta)
  if (delta.detail_omitted === false && next.detail_omitted === false) {
    const { detail_omitted: _omit, ...rest } = next
    return rest
  }
  return next
}
