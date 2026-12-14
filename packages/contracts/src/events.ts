import { Schema } from "effect"
import { AgentConfig } from "./agentConfig.ts"
import { Approval, ApprovalAction, ApprovalRulesView } from "./approval.ts"
import { HostSettings } from "./host.ts"
import { AutomationId, HostId, ProfileId, ProjectId, RequestId, SubjectId, TaskId, WorkflowId } from "./ids.ts"
import { Pen } from "./pen.ts"
import { Profile } from "./profile.ts"
import { Project } from "./project.ts"
import { NullStr, OptBool } from "./schema.ts"
import { Task } from "./task.ts"
import { CompactTask, TaskDelta } from "./taskWire.ts"
import { ReleaseDownload, RestartPhase } from "./update.ts"
import { Usage } from "./usage.ts"

const seq = { seq: Schema.Int }

export const Hello = Schema.Struct({ type: Schema.Literal("hello"), host_id: HostId, boot: Schema.String, ...seq })
export const TaskChanged = Schema.Struct({ type: Schema.Literal("task"), task: Task, ...seq })
export const TaskPatched = Schema.Struct({ type: Schema.Literal("task_patch"), id: TaskId, patch: TaskDelta, ...seq })
export const ProjectChanged = Schema.Struct({ type: Schema.Literal("project"), project: Project, ...seq })

export const BoardEvent = Schema.Union([
  Hello,
  Schema.Struct({ type: Schema.Literal("resync"), ...seq }),
  TaskChanged,
  TaskPatched,
  Schema.Struct({ type: Schema.Literal("task_deleted"), id: TaskId, project_id: Schema.NullOr(ProjectId), ...seq }),
  ProjectChanged,
  Schema.Struct({ type: Schema.Literal("project_deleted"), id: ProjectId, ...seq }),
  Schema.Struct({ type: Schema.Literal("profiles_changed"), profiles: Schema.Array(Profile), configs: Schema.Array(AgentConfig), ...seq }),
  Schema.Struct({ type: Schema.Literal("settings_changed"), settings: HostSettings, ...seq }),
  Schema.Struct({ type: Schema.Literal("agent_tools_changed"), ...seq }),
  Schema.Struct({ type: Schema.Literal("pens"), profile_id: ProfileId, pens: Schema.Array(Pen), ...seq }),
  Schema.Struct({ type: Schema.Literal("usage"), usage: Usage, ...seq }),
  Schema.Struct({ type: Schema.Literal("approval_rules"), profile_id: ProfileId, rules: ApprovalRulesView, ...seq }),
  Schema.Struct({ type: Schema.Literal("approval_log"), profile_id: ProfileId, task_id: TaskId, action: ApprovalAction, ...seq }),
  Schema.Struct({ type: Schema.Literal("approval"), request_id: RequestId, approval: Schema.NullOr(Approval), ...seq }),
  Schema.Struct({ type: Schema.Literal("restart"), phase: RestartPhase, error: NullStr, ...seq }),
  Schema.Struct({ type: Schema.Literal("restart_log"), line: Schema.String, ...seq }),
  Schema.Struct({ type: Schema.Literal("release_checked"), ...seq }),
  Schema.Struct({ type: Schema.Literal("release_download"), download: Schema.NullOr(ReleaseDownload), ...seq }),
  Schema.Struct({ type: Schema.Literal("checkpoints"), task_id: TaskId, ...seq }),
  Schema.Struct({ type: Schema.Literal("assistant_reply"), task_id: TaskId, profile_id: ProfileId, ...seq }),
  Schema.Struct({
    type: Schema.Literal("routine_report"),
    id: Schema.String,
    task_id: TaskId,
    automation: Schema.String,
    outcome: Schema.Literals(["reported", "failed", "asked"]),
    text: Schema.String,
    ...seq,
  }),
  Schema.Struct({
    type: Schema.Literal("automations_changed"),
    project_id: Schema.NullOr(ProjectId),
    profile_id: ProfileId,
    automation_id: AutomationId,
    ...seq,
  }),
  Schema.Struct({ type: Schema.Literal("docs"), profile_id: ProfileId, slug: Schema.String, deleted: OptBool, ...seq }),
  Schema.Struct({ type: Schema.Literal("doc_comments"), profile_id: ProfileId, slug: Schema.String, ...seq }),
  Schema.Struct({ type: Schema.Literal("docs_site"), profile_id: ProfileId, ...seq }),
  Schema.Struct({ type: Schema.Literal("workflows_changed"), project_id: ProjectId, workflow_id: WorkflowId, ...seq }),
  Schema.Struct({ type: Schema.Literal("workflow_runs_changed"), task_id: TaskId, ...seq }),
  Schema.Struct({
    type: Schema.Literal("plugin"),
    plugin: Schema.String,
    topic: Schema.String,
    profile_id: Schema.NullOr(ProfileId),
    data: Schema.Unknown,
    reload: Schema.Boolean,
    ...seq,
  }),
  Schema.Struct({
    type: Schema.Literal("learning"),
    profile_id: ProfileId,
    project_id: Schema.NullOr(ProjectId),
    subject_id: SubjectId,
    removed: Schema.Boolean,
    ...seq,
  }),
  Schema.Struct({ type: Schema.Literal("images"), project_id: ProjectId, ...seq }),
])
export type BoardEvent = typeof BoardEvent.Type

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never
export type BoardEventInput = DistributiveOmit<Exclude<BoardEvent, { readonly type: "hello" | "resync" | "task_patch" }>, "seq">

export const BoardSnapshot = Schema.Struct({
  type: Schema.Literal("snapshot"),
  seq: Schema.Int,
  profiles: Schema.Array(Profile),
  configs: Schema.Array(AgentConfig),
  projects: Schema.Array(Project),
  archived_projects: Schema.Array(Project),
  tasks: Schema.Array(Task),
  pens: Schema.Array(Pen),
  settings: HostSettings,
  usage: Schema.Array(Usage),
  approvals: Schema.Array(Approval),
})
export interface BoardSnapshot extends Schema.Schema.Type<typeof BoardSnapshot> {}

export const CompactBoardSnapshot = Schema.Struct({ ...BoardSnapshot.fields, compact: Schema.Literal(true), tasks: Schema.Array(CompactTask) })
export type CompactBoardSnapshot = typeof CompactBoardSnapshot.Type

export const isCompactSnapshot = (message: BoardSnapshot | CompactBoardSnapshot): message is CompactBoardSnapshot => "compact" in message && message.compact

/** `CompactBoardSnapshot` precedes `BoardSnapshot` so `compact: true` matches first. */
export const BoardMessage = Schema.Union([CompactBoardSnapshot, BoardSnapshot, BoardEvent])
export type BoardMessage = typeof BoardMessage.Type
