import { Schema } from "effect"
import { AgentConfigId, ProfileId, ProjectId, RequestId, TaskId } from "./ids.ts"
import { NullNum, NullStr, OptBool, OptInt, OptKeyNullStr, StrArr, UnknownRec } from "./schema.ts"
import { PermissionMode, Status } from "./task.ts"
import { Timestamp } from "./time.ts"

const ProjectRef = Schema.Struct({ id: ProjectId, key: Schema.String, name: Schema.String, host: NullStr })
const AskedBy = Schema.NullOr(Schema.Struct({ id: TaskId, key: NullStr, title: Schema.String }))
const ChangeOp = Schema.Literals(["create", "update", "delete"])

export const ProjectChange = Schema.Struct({
  project: ProjectRef,
  task: AskedBy,
  changes: Schema.Array(Schema.Struct({ field: Schema.String, from: Schema.Unknown, to: Schema.Unknown, needs_approval: Schema.Boolean })),
  reason: NullStr,
})
export interface ProjectChange extends Schema.Schema.Type<typeof ProjectChange> {}

export const ProjectCreation = Schema.Struct({
  op: Schema.Literal("create"),
  project: ProjectRef,
  task: AskedBy,
  board: Schema.String,
  repo_path: Schema.String,
  exists: Schema.Boolean,
  git: Schema.Boolean,
  permission_mode: Schema.String,
  reason: NullStr,
})
export interface ProjectCreation extends Schema.Schema.Type<typeof ProjectCreation> {}

export const TaskDeletion = Schema.Struct({
  project: Schema.NullOr(ProjectRef),
  task: AskedBy,
  delete: Schema.Struct({ id: TaskId, key: Schema.String, title: Schema.String, status: Status, branch: NullStr, running: Schema.Boolean }),
  delete_branch: Schema.Boolean,
  reason: NullStr,
})
export interface TaskDeletion extends Schema.Schema.Type<typeof TaskDeletion> {}

const AutomationView = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  enabled: Schema.Boolean,
  trigger: Schema.Unknown,
  action: Schema.Unknown,
  signed: Schema.Boolean,
  target: Schema.NullOr(Schema.Struct({ id: TaskId, key: Schema.String, title: Schema.String, status: Status })),
  config: Schema.NullOr(Schema.Struct({ id: AgentConfigId, name: Schema.String, agent: Schema.String })),
  active_hours: Schema.Unknown,
  precheck: NullStr,
  budget_usd: NullNum,
})

const AutomationChange = Schema.Struct({
  op: ChangeOp,
  project: Schema.NullOr(ProjectRef),
  profile: Schema.NullOr(Schema.Struct({ id: ProfileId, name: Schema.String, host: NullStr })),
  task: AskedBy,
  automation: AutomationView,
  before: Schema.NullOr(AutomationView),
  changes: Schema.NullOr(StrArr),
  time_zone: Schema.NullOr(Schema.Struct({ name: NullStr, offset: Schema.String })),
  reason: NullStr,
})

export const WorkflowView = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  enabled: Schema.Boolean,
  graph: Schema.Unknown,
  configs: Schema.Array(Schema.Struct({ node: Schema.String, id: AgentConfigId, name: Schema.String, agent: Schema.String })),
})
export interface WorkflowView extends Schema.Schema.Type<typeof WorkflowView> {}

export const WorkflowChange = Schema.Struct({
  op: ChangeOp,
  project: ProjectRef,
  task: AskedBy,
  workflow: WorkflowView,
  before: Schema.NullOr(WorkflowView),
  changes: Schema.NullOr(StrArr),
  reason: NullStr,
})
export interface WorkflowChange extends Schema.Schema.Type<typeof WorkflowChange> {}

const Request = {
  request_id: RequestId,
  status: Schema.Literals(["pending", "allowed", "denied", "expired", "skipped"]),
  note: NullStr,
  task_id: TaskId,
  created_at: Timestamp,
}

export const Approval = Schema.Union([
  Schema.Struct({ ...Request, kind: Schema.Literal("tool"), tool_name: Schema.String, input: Schema.Unknown }),
  Schema.Struct({ ...Request, kind: Schema.Literal("project"), tool_name: Schema.Literal("update_project"), input: ProjectChange }),
  Schema.Struct({ ...Request, kind: Schema.Literal("project"), tool_name: Schema.Literal("create_project"), input: ProjectCreation }),
  Schema.Struct({ ...Request, kind: Schema.Literal("delete_task"), tool_name: Schema.Literal("delete_task"), input: TaskDeletion }),
  Schema.Struct({
    ...Request,
    kind: Schema.Literal("automation"),
    tool_name: Schema.Literals(["create_automation", "update_automation", "delete_automation"]),
    input: AutomationChange,
  }),
  Schema.Struct({
    ...Request,
    kind: Schema.Literal("workflow"),
    tool_name: Schema.Literals(["create_workflow", "update_workflow", "delete_workflow"]),
    input: WorkflowChange,
  }),
])
export type Approval = typeof Approval.Type

export const RuleDecision = Schema.Literals(["allow", "ask", "never"])
export type RuleDecision = typeof RuleDecision.Type

export const ApprovalRule = Schema.Struct({ tool: Schema.String, decision: RuleDecision })
export interface ApprovalRule extends Schema.Schema.Type<typeof ApprovalRule> {}

const ApprovalRuleSet = Schema.Struct({ rules: Schema.Array(ApprovalRule), expiry_minutes: Schema.Int })

export const ApprovalRulesView = Schema.Struct({
  ...ApprovalRuleSet.fields,
  is_default: Schema.Boolean,
  defaults: ApprovalRuleSet,
  board_server: Schema.String,
  google_server: Schema.String,
  create_task_tools: StrArr,
})
export interface ApprovalRulesView extends Schema.Schema.Type<typeof ApprovalRulesView> {}

export const ApprovalRulesUpdate = Schema.Struct({ rules: Schema.optional(Schema.Array(ApprovalRule)), expiry_minutes: OptInt, reset: OptBool })
export interface ApprovalRulesUpdate extends Schema.Schema.Type<typeof ApprovalRulesUpdate> {}

export const ActionOutcome = Schema.Literals(["pending", "allowed", "denied", "expired", "skipped", "blocked"])
export type ActionOutcome = typeof ActionOutcome.Type

export const AnsweredBy = Schema.Literals(["user", "push", "telegram", "expiry", "mode", "rule", "ended", "message"])
export type AnsweredBy = typeof AnsweredBy.Type

export const ApprovalAction = Schema.Struct({
  id: Schema.String,
  task_id: TaskId,
  request_id: Schema.NullOr(RequestId),
  tool_name: Schema.String,
  summary: Schema.String,
  rule: Schema.String,
  decision: Schema.Literals(["ask", "never"]),
  outcome: ActionOutcome,
  answered_by: Schema.NullOr(AnsweredBy),
  created_at: Timestamp,
  decided_at: Schema.NullOr(Timestamp),
})
export interface ApprovalAction extends Schema.Schema.Type<typeof ApprovalAction> {}

export const PendingPermission = Schema.Struct({
  id: RequestId,
  task_id: TaskId,
  tool_name: Schema.String,
  input: Schema.Unknown,
  created_at: Timestamp,
  expires_at: Schema.NullOr(Timestamp),
  rule: NullStr,
})
export interface PendingPermission extends Schema.Schema.Type<typeof PendingPermission> {}

export const PermissionAnswer = Schema.Struct({
  decision: Schema.Literals(["allow", "allow_always", "deny"]),
  message: OptKeyNullStr,
  answers: Schema.optionalKey(Schema.NullOr(Schema.Array(StrArr))),
  mode: Schema.optionalKey(Schema.NullOr(PermissionMode)),
  feedback: OptKeyNullStr,
  input: Schema.optionalKey(Schema.NullOr(UnknownRec)),
  automation: Schema.optionalKey(Schema.NullOr(Schema.Struct({ model: OptKeyNullStr, effort: OptKeyNullStr }))),
})
export interface PermissionAnswer extends Schema.Schema.Type<typeof PermissionAnswer> {}

export const PermissionAnswered = Schema.Struct({ status: Schema.Literals(["allowed", "denied"]) })
