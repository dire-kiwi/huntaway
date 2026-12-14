import { Schema, Struct } from "effect"
import { Task } from "./task.ts"

const EMPTY: ReadonlyArray<never> = []

/** Default values omitted from `CompactTask` on the wire and restored by `expandTask`. */
export const TASK_DEFAULTS = {
  project_id: null,
  parent_id: null,
  task_type: null,
  labels: EMPTY,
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
  external_links: EMPTY,
  todos: EMPTY,
  tracked: EMPTY,
  context: null,
  document_at: null,
  use_worktree: false,
  worktree_path: null,
  worktree_state: "none",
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
  depends_on: EMPTY,
  waiting: false,
  session_id: null,
  running: false,
  run_started_at: null,
  steerable: false,
  limit_reset_at: null,
  model_fallback: null,
  agent_wait: null,
  background_work: null,
  servers: EMPTY,
  queued_message: null,
  steering: EMPTY,
  model: null,
  effort: null,
  permission_mode: null,
  output_style: null,
  claude_config_id: null,
  auto_allow: EMPTY,
  review: null,
  review_unread: false,
  settled_at: null,
  summaries: EMPTY,
  rewind: null,
} as const

const CORE_KEYS = [
  "id",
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
] as const

/** A `Task` with default (`null`, `false`, `""`, `[]`, `"none"`) fields omitted on the wire. */
export const CompactTask = Task.mapFields(Struct.mapOmit(CORE_KEYS, Schema.optionalKey))
export type CompactTask = typeof CompactTask.Type

/** A field-level patch of a `Task` (only the fields that changed). */
export const TaskDelta = Task.mapFields((fields) => Struct.map(Struct.omit(fields, ["id"]), Schema.optionalKey))
export type TaskDelta = typeof TaskDelta.Type

type OptionalKey = keyof typeof TASK_DEFAULTS | "detail_omitted"
type DeltaKey = keyof TaskDelta
type Mutable<T> = { -readonly [K in keyof T]: T[K] }

const OPTIONAL_KEYS: ReadonlyArray<OptionalKey> = [...Struct.keys(TASK_DEFAULTS), "detail_omitted"]
const DELTA_KEYS: ReadonlyArray<DeltaKey> = Struct.keys(TaskDelta.fields)

const sameValue = (a: unknown, b: unknown): boolean => {
  if (Object.is(a, b)) return true
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((x, i) => sameValue(x, b[i]))
  if (Array.isArray(b)) return false
  const ka = Object.keys(a)
  return ka.length === Object.keys(b).length && ka.every((k) => Object.hasOwn(b, k) && sameValue(Reflect.get(a, k), Reflect.get(b, k)))
}

const isDefault = (key: OptionalKey, value: unknown): boolean => {
  if (value === undefined) return true
  if (key === "detail_omitted") return value !== true
  const def: unknown = TASK_DEFAULTS[key]
  return Array.isArray(def) ? Array.isArray(value) && value.length === 0 : value === def
}

/** Strips default fields (`TASK_DEFAULTS`) from `task` for wire transmission in a compact snapshot. */
export const compactTask = (task: Task): CompactTask => {
  const out: Mutable<CompactTask> = Struct.pick(task, CORE_KEYS)
  for (const key of OPTIONAL_KEYS) {
    const value: unknown = Reflect.get(task, key)
    if (value !== undefined && !isDefault(key, value)) Reflect.set(out, key, value)
  }
  return out
}

/** Restores omitted default fields on a `CompactTask` back into a full `Task`. */
export const expandTask = (compact: CompactTask): Task => Object.assign({}, TASK_DEFAULTS, compact)

/** Returns a `TaskDelta` containing only changed fields, or `null` when identical. */
export const diffTask = (prev: Task, next: Task): TaskDelta | null => {
  const patch: Mutable<TaskDelta> = {}
  let changed = false
  for (const key of DELTA_KEYS) {
    const after: unknown = Reflect.get(next, key)
    if (sameValue(Reflect.get(prev, key), after)) continue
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
