import { Schema } from "effect"
import { AgentConfigId, PenId, ProfileId, ProjectId, RunId, SubjectId, TaskId } from "./ids.ts"
import { NullInt, NullStr, OptBool, OptNullBool, OptNullStr, OptStr, StrArr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const Status = Schema.Literals(["backlog", "todo", "in_progress", "needs_attention", "in_review", "ready_for_merge", "done"])
export type Status = typeof Status.Type

export const Resolution = Schema.Literals(["done", "not_done", "wont_fix"])
export type Resolution = typeof Resolution.Type

export const TaskKind = Schema.Literals(["task", "review"])
export type TaskKind = typeof TaskKind.Type

export const TaskType = Schema.Literals(["scratch", "assistant", "routine", "pens", "pen", "stack", "learning", "summary", "workflow"])
export type TaskType = typeof TaskType.Type

export const DocumentLabel = Schema.Literals(["plan", "artifact", "diagram"])
export type DocumentLabel = typeof DocumentLabel.Type

export const PermissionMode = Schema.Literals(["default", "acceptEdits", "auto", "plan", "dontAsk", "bypassPermissions"])
export type PermissionMode = typeof PermissionMode.Type

export const Effort = Schema.Literals(["minimal", "low", "medium", "high", "xhigh", "max", "ultra"])
export type Effort = typeof Effort.Type

export const Agent = Schema.Literals(["claude", "codex", "acp"])
export type Agent = typeof Agent.Type

export const WorktreeState = Schema.Literals(["none", "setting_up", "ready", "tearing_down", "error"])
export type WorktreeState = typeof WorktreeState.Type

export const StartFrom = Schema.Union([
  Schema.Struct({ type: Schema.Literal("branch"), branch: Schema.String }),
  Schema.Struct({ type: Schema.Literal("task"), task_id: TaskId }),
  Schema.Struct({ type: Schema.Literal("pull_request"), number: Schema.Int, repo: OptStr }),
  Schema.Struct({ type: Schema.Literal("commit"), commit: Schema.String }),
])
export type StartFrom = typeof StartFrom.Type

export const Carries = Schema.Struct({ key: NullStr, commit: NullStr })
export interface Carries extends Schema.Schema.Type<typeof Carries> {}

export const ExternalLink = Schema.Struct({ provider: Schema.Literal("asana"), id: Schema.String, url: Schema.String, title: Schema.String })
export interface ExternalLink extends Schema.Schema.Type<typeof ExternalLink> {}

export const PrChecks = Schema.Struct({
  url: Schema.String,
  head: Schema.String,
  outcome: Schema.Literals(["failed", "passed", "pending", "none"]),
  failed: Schema.Array(Schema.Struct({ name: Schema.String, conclusion: Schema.String, url: NullStr })),
  more_failed: Schema.Int,
  pending: Schema.Int,
  passed: Schema.Int,
  since: Timestamp,
})
export interface PrChecks extends Schema.Schema.Type<typeof PrChecks> {}

export const Context = Schema.Struct({
  tokens: Schema.Int,
  max_tokens: NullInt,
  compact_at: NullInt,
  model: NullStr,
  updated_at: Timestamp,
  detail_at: Schema.NullOr(Timestamp),
})
export interface Context extends Schema.Schema.Type<typeof Context> {}

export const Todo = Schema.Struct({ text: Schema.String, status: Schema.Literals(["pending", "in_progress", "completed"]) })
export interface Todo extends Schema.Schema.Type<typeof Todo> {}

export const TrackedItem = Schema.Struct({
  id: Schema.String,
  title: Schema.String,
  note: NullStr,
  status: Schema.Literals(["working", "waiting_user", "waiting_task", "done", "failed"]),
  task_id: Schema.NullOr(TaskId),
  task_key: NullStr,
  url: NullStr,
  created_at: Timestamp,
  updated_at: Timestamp,
})
export interface TrackedItem extends Schema.Schema.Type<typeof TrackedItem> {}

export const WaitTask = Schema.Struct({ id: TaskId, key: Schema.String, status: Status, review_at: Schema.optional(Schema.NullOr(Timestamp)) })
export interface WaitTask extends Schema.Schema.Type<typeof WaitTask> {}

export const WaitPr = Schema.Struct({
  url: Schema.String,
  repo: Schema.String,
  number: Schema.Int,
  events: Schema.Array(Schema.Literals(["checks_failed", "checks_passed", "comments", "conflicts"])),
  news: Schema.optional(Schema.Unknown),
})
export interface WaitPr extends Schema.Schema.Type<typeof WaitPr> {}

export const ModelFallback = Schema.Struct({ from: Schema.String, to: Schema.String, reason: Schema.Literals(["refusal", "error"]), at: Timestamp })
export interface ModelFallback extends Schema.Schema.Type<typeof ModelFallback> {}

/** Formats Claude model ids (e.g. `claude-opus-4-8` -> `Opus 4.8`), leaving other ids as-is. */
export const modelName = (id: string): string => {
  const m = /^claude-([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(id)
  if (m === null) return id
  const [, family = "", major, minor] = m
  return `${family.charAt(0).toUpperCase()}${family.slice(1)} ${major}${minor === undefined ? "" : `.${minor}`}`
}

export const AgentWait = Schema.Struct({
  reason: NullStr,
  since: Timestamp,
  until: Timestamp,
  tasks: Schema.Array(WaitTask),
  command: OptStr,
  call_id: Schema.String,
  run_id: RunId,
  moved_to: Schema.optional(Status),
  subagent_finished: Schema.optional(Schema.Unknown),
  pull_request: Schema.optional(WaitPr),
})
export interface AgentWait extends Schema.Schema.Type<typeof AgentWait> {}

export const BackgroundItem = Schema.Struct({
  id: NullStr,
  kind: Schema.Literals(["shell", "subagent", "other"]),
  description: NullStr,
  command: NullStr,
  since: Schema.NullOr(Timestamp),
  waited: Schema.Boolean,
})
export interface BackgroundItem extends Schema.Schema.Type<typeof BackgroundItem> {}

export const BackgroundWork = Schema.Struct({ run_id: RunId, idle: Schema.Boolean, tasks: Schema.Array(BackgroundItem) })
export interface BackgroundWork extends Schema.Schema.Type<typeof BackgroundWork> {}

export const TaskServer = Schema.Struct({
  port: Schema.Int,
  address: Schema.String,
  pid: Schema.Int,
  pgid: Schema.Int,
  command: Schema.String,
  since: Timestamp,
  detached: Schema.Boolean,
  forwarded: Schema.optional(Timestamp),
})
export interface TaskServer extends Schema.Schema.Type<typeof TaskServer> {}

export const PortForward = Schema.Struct({ address: Schema.String, port: Schema.Int, since: Schema.optional(Timestamp) })
export interface PortForward extends Schema.Schema.Type<typeof PortForward> {}

export const Steer = Schema.Struct({
  id: Schema.String,
  text: Schema.String,
  from_agent: Schema.Boolean,
  run_id: RunId,
  written: Schema.Boolean,
  routine_runs: Schema.optional(StrArr),
  routine: OptBool,
})
export interface Steer extends Schema.Schema.Type<typeof Steer> {}

export const ReviewState = Schema.Literals(["running", "passed", "issues", "failed", "stopped"])
export type ReviewState = typeof ReviewState.Type

export const ReviewerRun = Schema.Struct({
  thread_id: TaskId,
  label: Schema.String,
  state: ReviewState,
  summary: NullStr,
  issues: StrArr,
  verdict: OptStr,
  after_run: Schema.optional(RunId),
})
export interface ReviewerRun extends Schema.Schema.Type<typeof ReviewerRun> {}

export const Review = Schema.Struct({
  thread_id: TaskId,
  state: ReviewState,
  head: NullStr,
  summary: NullStr,
  issues: StrArr,
  verdict: OptStr,
  fixes: Schema.Int,
  extra_rounds: Schema.Int,
  updated_at: Timestamp,
  started_at: Schema.optional(Timestamp),
  reviewers: Schema.Array(ReviewerRun),
})
export interface Review extends Schema.Schema.Type<typeof Review> {}

export const ChangeSummary = Schema.Struct({
  thread_id: TaskId,
  label: Schema.String,
  name: OptStr,
  skills: Schema.optional(StrArr),
  custom_prompt: OptBool,
  state: Schema.Literals(["running", "done", "failed", "stopped"]),
  head: NullStr,
  text: NullStr,
  after_run: Schema.optional(RunId),
  updated_at: Timestamp,
})
export interface ChangeSummary extends Schema.Schema.Type<typeof ChangeSummary> {}

export const Rewind = Schema.Struct({ turn: Schema.Int, message_id: Schema.Int, session: Schema.String, resume_at: OptStr, before_turn: OptStr })
export interface Rewind extends Schema.Schema.Type<typeof Rewind> {}

export const Task = Schema.Struct({
  id: TaskId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  kind: TaskKind,
  parent_id: Schema.NullOr(TaskId),
  task_type: Schema.NullOr(TaskType),
  labels: Schema.Array(DocumentLabel),
  group_name: NullStr,
  number: Schema.Int,
  key: Schema.String,
  pen_id: Schema.NullOr(PenId),
  fanout_id: NullStr,
  created_by: Schema.NullOr(TaskId),
  lead_id: Schema.optional(Schema.NullOr(TaskId)),
  learning_subject_id: Schema.optional(Schema.NullOr(SubjectId)),
  assistant_project_id: Schema.optional(Schema.NullOr(ProjectId)),
  position: Schema.Finite,
  work_dir: NullStr,
  title: Schema.String,
  title_pinned: Schema.Boolean,
  description: Schema.String,
  status: Status,
  resolution: Schema.NullOr(Resolution),
  done_at: Schema.NullOr(Timestamp),
  attention_reason: NullStr,
  starred: Schema.Boolean,
  remind_at: Schema.NullOr(Timestamp),
  reminder: NullStr,
  preview_url: NullStr,
  pr_url: NullStr,
  pr_checks: Schema.NullOr(PrChecks),
  external_links: Schema.Array(ExternalLink),
  todos: Schema.Array(Todo),
  tracked: Schema.Array(TrackedItem),
  context: Schema.NullOr(Context),
  document_at: Schema.NullOr(Timestamp),
  cost_usd: Schema.Finite,
  last_activity_at: Timestamp,
  created_at: Timestamp,
  updated_at: Timestamp,
  use_worktree: Schema.Boolean,
  worktree_path: NullStr,
  worktree_state: WorktreeState,
  worktree_error: NullStr,
  branch: NullStr,
  base_branch: NullStr,
  set_branch: OptNullStr,
  start_from: Schema.NullOr(StartFrom),
  merges_into: Schema.NullOr(TaskId),
  carries: Schema.NullOr(Carries),
  restack: Schema.NullOr(Schema.Literals(["due", "conflict"])),
  github_stack: NullInt,
  stack_title: NullStr,
  stack_description: NullStr,
  stack_pinned: Schema.Boolean,
  stack_run: NullStr,
  merging: Schema.Boolean,
  remerge: Schema.Boolean,
  merge_approval: Schema.NullOr(Schema.Literals(["pending", "approved"])),
  depends_on: Schema.Array(TaskId),
  waiting: Schema.Boolean,
  session_id: NullStr,
  running: Schema.Boolean,
  run_started_at: Schema.NullOr(Timestamp),
  steerable: Schema.Boolean,
  limit_reset_at: Schema.NullOr(Timestamp),
  model_fallback: Schema.optional(Schema.NullOr(ModelFallback)),
  agent_wait: Schema.NullOr(AgentWait),
  background_work: Schema.NullOr(BackgroundWork),
  servers: Schema.Array(TaskServer),
  queued_message: NullStr,
  steering: Schema.Array(Steer),
  model: NullStr,
  effort: Schema.NullOr(Effort),
  permission_mode: Schema.NullOr(PermissionMode),
  output_style: OptNullStr,
  claude_config_id: Schema.NullOr(AgentConfigId),
  auto_allow: StrArr,
  review: Schema.NullOr(Review),
  review_unread: OptBool,
  settled_at: Schema.optional(Schema.NullOr(Timestamp)),
  summaries: Schema.Array(ChangeSummary),
  rewind: Schema.NullOr(Rewind),
  detail_omitted: OptBool,
})
export interface Task extends Schema.Schema.Type<typeof Task> {}

export const StartFromInput = Schema.Union([Schema.String, StartFrom])
export type StartFromInput = typeof StartFromInput.Type

export const TaskPatch = Schema.Struct({
  title: OptStr,
  title_pinned: OptBool,
  description: OptNullStr,
  status: Schema.optional(Status),
  resolution: Schema.optional(Schema.NullOr(Resolution)),
  position: Schema.optional(Schema.Finite),
  use_worktree: OptBool,
  model: OptNullStr,
  effort: Schema.optional(Schema.NullOr(Effort)),
  base_branch: OptNullStr,
  start_from: Schema.optional(Schema.NullOr(StartFromInput)),
  permission_mode: Schema.optional(Schema.NullOr(PermissionMode)),
  preview_url: OptNullStr,
  pr_url: OptNullStr,
  external_links: Schema.optional(Schema.NullOr(Schema.Array(ExternalLink))),
  claude_config_id: Schema.optional(AgentConfigId),
  depends_on: Schema.optional(Schema.Array(TaskId)),
  starred: OptBool,
  remind_at: OptNullStr,
  reminder: OptNullStr,
  done_at: OptStr,
  labels: Schema.optional(Schema.Array(DocumentLabel)),
  merges_into: OptNullStr,
  pen: OptNullStr,
  pen_id: Schema.optional(Schema.NullOr(PenId)),
  todos_override: OptBool,
  remerge: OptBool,
  review_unread: OptBool,
  settled: OptBool,
})
export interface TaskPatch extends Schema.Schema.Type<typeof TaskPatch> {}

export const NewTask = Schema.Struct({
  project_id: Schema.optional(ProjectId),
  profile_id: Schema.optional(ProfileId),
  group: OptStr,
  title: OptStr,
  description: OptStr,
  status: Schema.optional(Status),
  resolution: Schema.optional(Schema.NullOr(Resolution)),
  use_worktree: OptNullBool,
  model: OptNullStr,
  effort: Schema.optional(Schema.NullOr(Effort)),
  output_style: OptNullStr,
  start: Schema.optional(Schema.Union([Schema.Boolean, Schema.String])),
  claude_config_id: Schema.optional(Schema.NullOr(AgentConfigId)),
  depends_on: Schema.optional(Schema.Array(TaskId)),
  task_type: Schema.optional(Schema.NullOr(Schema.Literal("scratch"))),
  labels: Schema.optional(Schema.Array(DocumentLabel)),
  external_links: Schema.optional(Schema.Array(ExternalLink)),
  fanout_id: OptNullStr,
  start_from: Schema.optional(Schema.NullOr(StartFromInput)),
  merges_into: OptNullStr,
  pen: OptNullStr,
  also_in: Schema.optional(StrArr),
})
export interface NewTask extends Schema.Schema.Type<typeof NewTask> {}

export const TaskFilter = Schema.Union([
  Schema.TaggedStruct("ByProject", { project_id: ProjectId, kind: Schema.optional(TaskKind) }),
  Schema.TaggedStruct("ByProfile", { profile_id: ProfileId, include_assistant: OptBool }),
  Schema.TaggedStruct("Projectless", { profile_id: ProfileId, include_assistant: OptBool, include_pens: OptBool, include_pen_threads: OptBool }),
])
export type TaskFilter = typeof TaskFilter.Type
