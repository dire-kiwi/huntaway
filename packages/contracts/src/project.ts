import { Schema } from "effect"
import { AgentConfigId, ProfileId, ProjectId, TaskId } from "./ids.ts"
import { NullBool, NullStr, OptBool, OptInt, OptNullBool, OptNullStr, OptStr, StrArr } from "./schema.ts"
import { Agent, DocumentLabel, PermissionMode, Status } from "./task.ts"
import { Timestamp } from "./time.ts"

export const WatchPullRequests = Schema.Literals(["off", "failures", "all"])
export type WatchPullRequests = typeof WatchPullRequests.Type

export const Reviewer = Schema.Struct({
  claude_config_id: Schema.NullOr(AgentConfigId),
  model: NullStr,
  effort: NullStr,
  name: OptStr,
  skills: Schema.optional(StrArr),
  prompt: OptStr,
})
export interface Reviewer extends Schema.Schema.Type<typeof Reviewer> {}

export const StatusScripts = Schema.Record(Status, OptStr)
export type StatusScripts = typeof StatusScripts.Type

export const Project = Schema.Struct({
  id: ProjectId,
  profile_id: ProfileId,
  name: Schema.String,
  key: Schema.String,
  former_keys: StrArr,
  repo_path: Schema.String,
  scratch_path: Schema.String,
  worktrees_root: Schema.String,
  base_branch: NullStr,
  setup_script: Schema.String,
  teardown_script: Schema.String,
  copy_files: Schema.String,
  link_folders: Schema.String,
  status_script: Schema.String,
  status_scripts: StatusScripts,
  use_worktrees: Schema.Boolean,
  is_git: Schema.Boolean,
  has_commits: Schema.Boolean,
  setup_task_id: Schema.NullOr(TaskId),
  permission_mode: Schema.NullOr(PermissionMode),
  model: NullStr,
  output_style: OptNullStr,
  unlimited_agent_messages: OptBool,
  claude_config_ids: Schema.NullOr(Schema.Array(AgentConfigId)),
  auto_review: Schema.Boolean,
  done_when_merged: Schema.Boolean,
  use_workflows: Schema.Boolean,
  pull_requests: Schema.Boolean,
  review_rounds: Schema.Int,
  reviewers: Schema.Array(Reviewer),
  auto_summary: Schema.Boolean,
  summarizers: Schema.Array(Reviewer),
  merge_approval: NullBool,
  require_pr_approval: NullBool,
  start_prompt: NullStr,
  review_prompt: NullStr,
  merge_prompt: NullStr,
  group_name: NullStr,
  archived_at: Schema.NullOr(Timestamp),
  github_account: NullStr,
  watch_pull_requests: WatchPullRequests,
  pr_preview_url: NullStr,
  created_at: Timestamp,
})
export interface Project extends Schema.Schema.Type<typeof Project> {}

export const NewProject = Schema.Struct({
  profile_id: ProfileId,
  name: OptStr,
  repo_path: Schema.String,
  key: OptNullStr,
  base_branch: OptNullStr,
  use_worktrees: OptNullBool,
})
export interface NewProject extends Schema.Schema.Type<typeof NewProject> {}

export const ProjectPatch = Schema.Struct({
  name: OptStr,
  key: OptStr,
  repo_path: OptStr,
  move_repo: OptBool,
  base_branch: OptNullStr,
  setup_script: OptNullStr,
  teardown_script: OptNullStr,
  status_script: OptNullStr,
  status_scripts: Schema.optional(Schema.NullOr(StatusScripts)),
  use_worktrees: OptBool,
  permission_mode: Schema.optional(Schema.NullOr(PermissionMode)),
  model: OptNullStr,
  output_style: OptNullStr,
  unlimited_agent_messages: OptBool,
  worktrees_root: OptStr,
  auto_review: OptBool,
  review_rounds: OptInt,
  reviewers: Schema.optional(Schema.NullOr(Schema.Array(Reviewer))),
  auto_summary: OptBool,
  summarizers: Schema.optional(Schema.NullOr(Schema.Array(Reviewer))),
  claude_config_ids: Schema.optional(Schema.NullOr(Schema.Array(AgentConfigId))),
  start_prompt: OptNullStr,
  review_prompt: OptNullStr,
  merge_prompt: OptNullStr,
  group_name: OptNullStr,
  archived: OptBool,
  merge_approval: OptNullBool,
  require_pr_approval: OptNullBool,
  github_account: OptNullStr,
  done_when_merged: OptBool,
  use_workflows: OptBool,
  pull_requests: OptBool,
  watch_pull_requests: Schema.optional(WatchPullRequests),
  pr_preview_url: OptNullStr,
  copy_files: OptNullStr,
  link_folders: OptNullStr,
})
export interface ProjectPatch extends Schema.Schema.Type<typeof ProjectPatch> {}

export const DefaultPrompts = Schema.Struct({ start_prompt: Schema.String, review_prompt: Schema.String, merge_prompt: Schema.String })
export interface DefaultPrompts extends Schema.Schema.Type<typeof DefaultPrompts> {}

export const SystemPromptOptions = Schema.Struct({
  type: Schema.optional(Schema.Literals(["task", "scratch"])),
  labels: Schema.optional(Schema.Array(DocumentLabel)),
  worktree: OptBool,
  runtime: Schema.optional(Agent),
  permission_mode: Schema.optional(PermissionMode),
})
export interface SystemPromptOptions extends Schema.Schema.Type<typeof SystemPromptOptions> {}

export const SystemPromptPreview = Schema.Struct({ text: Schema.String, runtime: Agent, permission_mode: PermissionMode })
export interface SystemPromptPreview extends Schema.Schema.Type<typeof SystemPromptPreview> {}
