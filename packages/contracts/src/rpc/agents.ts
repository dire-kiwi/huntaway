import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import {
  AgentToolSwitch,
  GlobalAgentTools,
  McpServer,
  McpServerId,
  McpServerInput,
  ProjectAgentTools,
  ProjectAgentToolsPatch,
  Skill,
  SkillId,
  SkillInput,
  SkillSourceId,
  SkillSourceSynced,
  ToolOwner,
} from "../agentTools.ts"
import { BriefFeedback, BriefRating, GoogleStatus, MemoryDiff, MemoryFileContent, MemoryHistory, MemoryOverview, MemoryWrite } from "../assistant.ts"
import { Automation, AutomationList, AutomationPatch, AutomationRun, AutomationRuns, NewAutomation, Weekday } from "../automation.ts"
import { Conflict, External, Invalid, NotFound } from "../errors.ts"
import { AutomationId, GuideCommentId, HostId, ProfileId, ProjectId, SubjectId, TaskId, WorkflowId, WorkflowRunId } from "../ids.ts"
import { LearningSubject, LearningSubjectDetail, NewSubject, SubjectPatch } from "../learning.ts"
import { GuideComment, GuideFile, GuideFileRef, LanguageServerTicket, LearningGuide, NewGuideQuestion } from "../learningGuide.ts"
import { OptKeyBool, OptKeyNullStr, StrArr } from "../schema.ts"
import { Auth } from "../session.ts"
import { Task } from "../task.ts"
import { NewWorkflow, TaskWorkflowRuns, Workflow, WorkflowPatch, WorkflowRun } from "../workflow.ts"
import { ErrAll, ErrNI, ErrNIC, ErrNIU, ErrNU, opRpc, readRpc, setRpc } from "./helpers.ts"

export class AgentToolsRpcs extends RpcGroup.make(
  readRpc("agentTools.get", { success: GlobalAgentTools }),
  readRpc("agentTools.project", { payload: { project_id: ProjectId }, success: ProjectAgentTools, error: NotFound }),
  setRpc("agentTools.updateProject", { payload: { project_id: ProjectId, patch: ProjectAgentToolsPatch }, success: ProjectAgentTools, error: ErrNI }),
  setRpc("agentTools.setSwitch", { payload: AgentToolSwitch, error: ErrNI }),
  setRpc("agentTools.addSource", {
    payload: { url: Schema.String, ref: OptKeyNullStr, subdir: OptKeyNullStr },
    success: SkillSourceSynced,
    error: Schema.Union([Invalid, Conflict, External]),
  }),
  setRpc("agentTools.updateSource", { payload: { id: SkillSourceId }, success: SkillSourceSynced, error: Schema.Union([NotFound, External]) }),
  setRpc("agentTools.removeSource", { payload: { id: SkillSourceId }, error: NotFound }),
  setRpc("agentTools.addSkill", { payload: { project_id: ToolOwner, skill: SkillInput }, success: Skill, error: ErrNIC }),
  setRpc("agentTools.updateSkill", { payload: { project_id: ToolOwner, id: SkillId, skill: SkillInput }, success: Skill, error: ErrNIC }),
  setRpc("agentTools.removeSkill", { payload: { project_id: ToolOwner, id: SkillId }, error: ErrNI }),
  setRpc("agentTools.addServer", { payload: { project_id: ToolOwner, server: McpServerInput }, success: McpServer, error: ErrNIC }),
  setRpc("agentTools.updateServer", { payload: { project_id: ToolOwner, id: McpServerId, server: McpServerInput }, success: McpServer, error: ErrNIC }),
  setRpc("agentTools.removeServer", { payload: { project_id: ToolOwner, id: McpServerId }, error: NotFound }),
).middleware(Auth) {}

const profile = { profile_id: ProfileId }
const owner = { ...profile, project_id: Schema.optionalKey(ProjectId) }
const here = { here: OptKeyBool }

export const AssistantTask = Schema.Struct({ ...Task.fields, host_id: HostId })
export interface AssistantTask extends Schema.Schema.Type<typeof AssistantTask> {}

export class AssistantRpcs extends RpcGroup.make(
  readRpc("assistant.get", { payload: { ...owner, ...here }, success: AssistantTask, error: ErrAll }),
  opRpc("assistant.send", { payload: { ...owner, ...here, text: Schema.String }, success: AssistantTask, error: ErrAll }),
  readRpc("assistant.memory", { payload: owner, success: MemoryOverview, error: ErrAll }),
  readRpc("assistant.memoryFile", { payload: { ...owner, path: Schema.String, rev: OptKeyNullStr }, success: MemoryFileContent, error: ErrAll }),
  opRpc("assistant.writeMemoryFile", {
    payload: { ...owner, path: Schema.String, content: Schema.String, expected: OptKeyNullStr, force: OptKeyBool },
    success: MemoryWrite,
    error: ErrAll,
  }),
  readRpc("assistant.memoryHistory", { payload: { ...owner, path: OptKeyNullStr }, success: MemoryHistory, error: ErrAll }),
  readRpc("assistant.memoryDiff", { payload: { ...owner, rev: Schema.String, path: OptKeyNullStr }, success: MemoryDiff, error: ErrAll }),
  opRpc("assistant.restoreMemory", { payload: { ...owner, path: Schema.String, rev: Schema.String }, success: MemoryWrite, error: ErrAll }),
  opRpc("assistant.importMemory", { payload: { ...owner, text: Schema.String }, success: Task, error: ErrAll }),
  readRpc("assistant.google", { payload: { ...profile, check: OptKeyBool }, success: GoogleStatus, error: ErrAll }),
  setRpc("assistant.setupGoogle", { payload: profile, success: GoogleStatus, error: ErrAll }),
  setRpc("assistant.addBrief", {
    payload: { ...profile, time: OptKeyNullStr, weekdays: Schema.optionalKey(Schema.NullOr(Schema.Array(Weekday))) },
    success: Automation,
    error: ErrAll,
  }),
  setRpc("assistant.addCheckIn", {
    payload: {
      ...profile,
      times: Schema.optionalKey(Schema.NullOr(StrArr)),
      weekdays: Schema.optionalKey(Schema.NullOr(Schema.Array(Weekday))),
      google: OptKeyBool,
    },
    success: Automation,
    error: ErrAll,
  }),
  opRpc("assistant.briefFeedback", {
    payload: { ...profile, rating: BriefRating, kind: OptKeyNullStr, topic: OptKeyNullStr, text: OptKeyNullStr },
    success: BriefFeedback,
    error: ErrAll,
  }),
  opRpc("tasks.removeTracked", { payload: { id: TaskId, ids: StrArr }, success: Task, error: ErrNI }),
).middleware(Auth) {}

export class AutomationRpcs extends RpcGroup.make(
  readRpc("automations.list", {
    payload: { project_id: Schema.optionalKey(ProjectId), profile_id: Schema.optionalKey(ProfileId) },
    success: AutomationList,
    error: ErrNI,
  }),
  readRpc("automations.get", { payload: { id: AutomationId }, success: Automation, error: NotFound }),
  setRpc("automations.create", {
    payload: { project_id: Schema.optionalKey(ProjectId), profile_id: Schema.optionalKey(ProfileId), automation: NewAutomation },
    success: Automation,
    error: ErrNIC,
  }),
  setRpc("automations.update", { payload: { id: AutomationId, patch: AutomationPatch }, success: Automation, error: ErrNI }),
  setRpc("automations.delete", { payload: { id: AutomationId }, error: NotFound }),
  setRpc("automations.run", {
    payload: { id: AutomationId, payload: Schema.optionalKey(Schema.Unknown), event: OptKeyNullStr },
    success: AutomationRun,
    error: ErrNI,
  }),
  readRpc("automations.runs", { payload: { id: AutomationId }, success: AutomationRuns, error: NotFound }),
).middleware(Auth) {}

export class WorkflowRpcs extends RpcGroup.make(
  readRpc("workflows.list", { payload: { project_id: ProjectId }, success: Schema.Array(Workflow), error: NotFound }),
  readRpc("workflows.get", { payload: { id: WorkflowId }, success: Workflow, error: NotFound }),
  setRpc("workflows.create", { payload: { workflow: NewWorkflow }, success: Workflow, error: ErrNIC }),
  setRpc("workflows.update", { payload: { id: WorkflowId, patch: WorkflowPatch }, success: Workflow, error: ErrNIC }),
  setRpc("workflows.delete", { payload: { id: WorkflowId }, error: NotFound }),
  opRpc("workflows.run", { payload: { id: WorkflowId, task_id: TaskId }, success: WorkflowRun, error: ErrAll }),
  readRpc("workflows.runsOfTask", { payload: { task_id: TaskId }, success: TaskWorkflowRuns, error: NotFound }),
  opRpc("workflows.stopRun", { payload: { id: WorkflowRunId }, success: Schema.Struct({ stopped: Schema.Boolean }), error: NotFound }),
).middleware(Auth) {}

export class LearningRpcs extends RpcGroup.make(
  readRpc("learning.subjects", {
    payload: { project_id: Schema.optional(ProjectId), profile_id: Schema.optional(ProfileId) },
    success: Schema.Array(LearningSubject),
    error: ErrNIU,
  }),
  readRpc("learning.subject", { payload: { id: SubjectId }, success: LearningSubjectDetail, error: ErrNU }),
  opRpc("learning.create", { payload: { subject: NewSubject }, success: LearningSubject, error: ErrAll }),
  opRpc("learning.update", { payload: { id: SubjectId, patch: SubjectPatch }, success: LearningSubject, error: ErrAll }),
  opRpc("learning.remove", { payload: { id: SubjectId }, error: ErrNU }),
).middleware(Auth) {}

export class GuideRpcs extends RpcGroup.make(
  readRpc("learning.guide", { payload: { id: SubjectId }, success: LearningGuide, error: ErrNU }),
  opRpc("learning.ask", { payload: { id: SubjectId, question: NewGuideQuestion }, success: GuideComment, error: ErrNIU }),
  opRpc("learning.reply", { payload: { id: GuideCommentId, text: Schema.String }, success: GuideComment, error: ErrNIU }),
  opRpc("learning.resolve", { payload: { id: GuideCommentId, resolved: Schema.Boolean }, success: GuideComment, error: ErrNU }),
  opRpc("learning.removeComment", { payload: { id: GuideCommentId }, error: ErrNU }),
  readRpc("learning.file", { payload: { id: SubjectId, file: GuideFileRef }, success: GuideFile, error: ErrNIU }),
  opRpc("learning.saveFile", { payload: { id: SubjectId, file: GuideFileRef, content: Schema.String }, success: GuideFile, error: ErrNIU }),
  opRpc("learning.resetFile", { payload: { id: SubjectId, file: GuideFileRef }, success: GuideFile, error: ErrNIU }),
  opRpc("learning.languageServer", { payload: { id: SubjectId, language: Schema.String }, success: LanguageServerTicket, error: ErrNU }),
).middleware(Auth) {}
