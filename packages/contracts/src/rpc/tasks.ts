import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { TaskSkills } from "../agentTools.ts"
import { Approval, ApprovalAction, ApprovalRulesUpdate, ApprovalRulesView, PendingPermission, PermissionAnswer, PermissionAnswered } from "../approval.ts"
import { BriefItem, ConnectionState, SuggestionChoice } from "../assistant.ts"
import { Attachment, AttachmentData } from "../attachment.ts"
import { Invalid, NotFound } from "../errors.ts"
import { AttachmentId, ProfileId, ProjectId, RequestId, TaskId } from "../ids.ts"
import { ProjectImage } from "../image.ts"
import { NullInt, NullStr, OptBool, OptInt, OptNullStr, OptStr, StrArr } from "../schema.ts"
import { Auth } from "../session.ts"
import { Context as TaskContext, DocumentLabel, NewTask, PortForward, Task, TaskFilter, TaskPatch } from "../task.ts"
import { ItemPage, ThreadMessage } from "../thread/Snapshot.ts"
import { Timestamp } from "../time.ts"
import { ErrAll, ErrNC, ErrNI, ErrNIC, ErrNIU, gitRpc, opRpc, readRpc, setRpc } from "./helpers.ts"

export class TaskRpcs extends RpcGroup.make(
  readRpc("tasks.list", { payload: { filter: TaskFilter }, success: Schema.Array(Task), error: NotFound }),
  readRpc("tasks.get", { payload: { id: Schema.String }, success: Task, error: NotFound }),
  opRpc("tasks.create", { payload: { task: NewTask }, success: Task, error: ErrAll }),
  opRpc("tasks.update", { payload: { id: TaskId, patch: TaskPatch }, success: Task, error: ErrNIC }),
  opRpc("tasks.delete", { payload: { id: TaskId, delete_branch: OptBool }, error: ErrNC }),
  opRpc("tasks.send", { payload: { id: TaskId, text: Schema.String, queue: OptBool }, success: Task, error: ErrAll }),
  opRpc("tasks.stop", { payload: { id: TaskId }, success: Schema.Struct({ stopped: Schema.Boolean }), error: NotFound }),
  opRpc("tasks.dropQueued", { payload: { id: TaskId }, success: Task, error: NotFound }),
  opRpc("tasks.stopServer", { payload: { id: TaskId, port: Schema.Int }, success: Task, error: ErrNIC }),
  opRpc("tasks.forwardServer", { payload: { id: TaskId, port: Schema.Int }, success: PortForward, error: ErrNIU }),
  opRpc("tasks.stopBackground", { payload: { id: TaskId, background_id: OptStr }, success: Schema.Struct({ stopping: StrArr }), error: ErrNC }),
  opRpc("tasks.waitForLimit", { payload: { id: TaskId }, success: Task, error: ErrNIC }),
  opRpc("tasks.review", { payload: { id: TaskId }, success: Task, error: ErrAll }),
  opRpc("tasks.extendReview", { payload: { id: TaskId }, success: Task, error: ErrAll }),
  opRpc("tasks.summarize", { payload: { id: TaskId }, success: Task, error: ErrAll }),
  readRpc("tasks.context", {
    payload: { id: TaskId },
    success: Schema.Struct({ context: Schema.NullOr(TaskContext), detail: Schema.Unknown }),
    error: NotFound,
  }),
  opRpc("tasks.fixChecks", { payload: { id: TaskId }, success: Task, error: ErrAll }),
  opRpc("tasks.mergeTarget", { payload: { id: TaskId, to: Schema.String }, success: Schema.Array(Task), error: ErrNIC }),
  opRpc("tasks.mergeStack", { payload: { id: TaskId }, success: Schema.Array(Task), error: ErrAll }),
  opRpc("tasks.updateStack", { payload: { id: TaskId, title: OptStr, description: OptStr, regenerate: OptBool }, success: Task, error: ErrNI }),
  opRpc("tasks.stackThread", { payload: { id: TaskId }, success: Task, error: ErrNI }),
  readRpc("tasks.unmerged", { payload: { id: TaskId }, success: Schema.Struct({ unmerged: Schema.Boolean }), error: NotFound }),
  readRpc("tasks.skills", { payload: { id: TaskId }, success: TaskSkills, error: NotFound }),
).middleware(Auth) {}

export const DocumentVersion = Schema.Struct({ version: Schema.Int, open: Schema.Boolean, created_at: Timestamp, updated_at: Timestamp, size: Schema.Int })
export type DocumentVersion = typeof DocumentVersion.Type

const TaskDocumentLabel = Schema.Literals([...DocumentLabel.literals, "brief"])

export const TaskDocument = Schema.Struct({
  label: TaskDocumentLabel,
  file: NullStr,
  versions: Schema.Array(DocumentVersion),
  version: NullInt,
  content: NullStr,
  items: Schema.optionalKey(Schema.Array(BriefItem)),
})
export type TaskDocument = typeof TaskDocument.Type

export class TaskDocumentRpcs extends RpcGroup.make(
  readRpc("tasks.document", { payload: { id: TaskId, label: Schema.optional(TaskDocumentLabel), version: OptInt }, success: TaskDocument, error: NotFound }),
).middleware(Auth) {}

export const FanoutFacts = Schema.Struct({
  id: TaskId,
  run_secs: Schema.Finite,
  runs: Schema.Int,
  working: Schema.Boolean,
  uncommitted: StrArr,
  uncommitted_count: Schema.Int,
  uncommitted_error: NullStr,
  stray_commits: Schema.Int,
  branch: NullStr,
  pushed: NullStr,
})
export interface FanoutFacts extends Schema.Schema.Type<typeof FanoutFacts> {}

export const PickOutcome = Schema.Struct({
  id: TaskId,
  key: Schema.String,
  stopped: Schema.Boolean,
  completed: Schema.Boolean,
  worktree: Schema.Literals(["removed", "kept", "none"]),
  branch: Schema.Literals(["deleted", "kept", "none"]),
  pushed_branch: Schema.Literals(["deleted", "kept", "none"]),
  pr: Schema.Literals(["closed", "kept", "none"]),
  notes: StrArr,
})
export interface PickOutcome extends Schema.Schema.Type<typeof PickOutcome> {}

export const PickFanout = Schema.Struct({ delete_branches: OptBool, close_prs: OptBool, discard_uncommitted: OptBool })
export interface PickFanout extends Schema.Schema.Type<typeof PickFanout> {}

export class FanoutRpcs extends RpcGroup.make(
  readRpc("tasks.fanout", { payload: { id: TaskId }, success: Schema.Array(FanoutFacts), error: ErrNI }),
  gitRpc("tasks.pickFanout", {
    payload: { id: TaskId, pick: PickFanout },
    success: Schema.Struct({ task: Task, results: Schema.Array(PickOutcome) }),
    error: ErrNIC,
  }),
).middleware(Auth) {}

export class AttachmentRpcs extends RpcGroup.make(
  opRpc("attachments.upload", { payload: { name: Schema.String, data: Schema.String }, success: Attachment, error: Invalid }),
  readRpc("attachments.get", { payload: { id: AttachmentId, name: Schema.String }, success: AttachmentData, error: NotFound }),
).middleware(Auth) {}

export class ImageRpcs extends RpcGroup.make(
  readRpc("images.list", { payload: { project_id: ProjectId }, success: Schema.Array(ProjectImage) }),
  readRpc("images.ofTask", { payload: { task_id: TaskId }, success: Schema.Array(ProjectImage) }),
  opRpc("images.attach", { payload: { id: AttachmentId, attached: Schema.Boolean }, success: ProjectImage, error: NotFound }),
  opRpc("images.remove", { payload: { id: AttachmentId }, error: NotFound }),
).middleware(Auth) {}

export class ThreadRpcs extends RpcGroup.make(
  readRpc("threads.watch", { payload: { task_id: TaskId, limit: Schema.Int, since: OptInt }, success: ThreadMessage, error: NotFound, stream: true }),
  readRpc("threads.page", { payload: { task_id: TaskId, before: Schema.Int, limit: Schema.Int }, success: ItemPage, error: NotFound }),
  opRpc("threads.answerQuestion", {
    payload: { task_id: TaskId, request_id: Schema.String, choices: Schema.optional(StrArr), text: OptNullStr },
    success: Task,
    error: ErrAll,
  }),
  opRpc("threads.checkConnection", { payload: { task_id: TaskId, request_id: Schema.String }, success: ConnectionState, error: ErrAll }),
  opRpc("threads.skipConnection", { payload: { task_id: TaskId, request_id: Schema.String }, success: Task, error: ErrAll }),
  opRpc("threads.actOnSuggestion", {
    payload: { task_id: TaskId, item_id: Schema.String, index: Schema.Int, choice: SuggestionChoice, todos_override: OptBool },
    success: Schema.Void,
    error: ErrAll,
  }),
).middleware(Auth) {}

export class PermissionRpcs extends RpcGroup.make(
  readRpc("permissions.pending", {
    payload: { task_id: Schema.optional(TaskId), profile_id: Schema.optional(ProfileId) },
    success: Schema.Array(PendingPermission),
  }),
  opRpc("permissions.answer", { payload: { id: RequestId, answer: PermissionAnswer }, success: PermissionAnswered, error: ErrAll }),
  readRpc("permissions.approvals", { success: Schema.Array(Approval) }),
).middleware(Auth) {}

export class ApprovalRulesRpcs extends RpcGroup.make(
  readRpc("approvalRules.get", { payload: { profile_id: ProfileId }, success: ApprovalRulesView, error: NotFound }),
  setRpc("approvalRules.set", { payload: { profile_id: ProfileId, update: ApprovalRulesUpdate }, success: ApprovalRulesView, error: ErrNI }),
  readRpc("approvalRules.log", { payload: { profile_id: ProfileId, limit: OptInt }, success: Schema.Array(ApprovalAction), error: NotFound }),
).middleware(Auth) {}
