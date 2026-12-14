import { Schema } from "effect"
import { ProjectId } from "./ids.ts"
import { NullBool, NullStr, OptKeyBool, OptKeyNullStr, OptKeyStr, StrArr, StrRec, UnknownRec } from "./schema.ts"
import { Agent } from "./task.ts"

export const SkillId = Schema.String.pipe(Schema.brand("SkillId"))
export type SkillId = typeof SkillId.Type
export const McpServerId = Schema.String.pipe(Schema.brand("McpServerId"))
export type McpServerId = typeof McpServerId.Type
export const SkillSourceId = Schema.String.pipe(Schema.brand("SkillSourceId"))
export type SkillSourceId = typeof SkillSourceId.Type

export const Skill = Schema.Struct({
  id: SkillId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  description: Schema.String,
  content: Schema.String,
  enabled: Schema.Boolean,
  source_id: Schema.NullOr(SkillSourceId),
  builtin: OptKeyBool,
  created_at: Schema.String,
  updated_at: Schema.String,
})
export interface Skill extends Schema.Schema.Type<typeof Skill> {}

export const McpServerConfig = Schema.StructWithRest(
  Schema.Struct({
    type: Schema.optionalKey(Schema.Literals(["stdio", "http", "sse"])),
    command: OptKeyStr,
    args: Schema.optionalKey(StrArr),
    env: Schema.optionalKey(StrRec),
    url: OptKeyStr,
    headers: Schema.optionalKey(StrRec),
  }),
  [UnknownRec],
)
export type McpServerConfig = typeof McpServerConfig.Type

export const McpServer = Schema.Struct({
  id: McpServerId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  config: McpServerConfig,
  enabled: Schema.Boolean,
  auto_allow: Schema.Boolean,
  created_at: Schema.String,
  updated_at: Schema.String,
})
export interface McpServer extends Schema.Schema.Type<typeof McpServer> {}

export const SkillSource = Schema.Struct({
  id: SkillSourceId,
  url: Schema.String,
  ref: NullStr,
  subdir: NullStr,
  name: Schema.String,
  commit: NullStr,
  synced_at: NullStr,
  error: NullStr,
  notes: StrArr,
  created_at: Schema.String,
})
export interface SkillSource extends Schema.Schema.Type<typeof SkillSource> {}

export const SeenTools = Schema.Struct({
  skills: Schema.Array(Schema.Struct({ name: Schema.String, at: Schema.String })),
  mcp_servers: Schema.Array(Schema.Struct({ name: NullStr, status: OptKeyNullStr, source: OptKeyNullStr, at: Schema.String })),
  board_skills: Schema.optionalKey(StrArr),
  at: Schema.String,
})
export interface SeenTools extends Schema.Schema.Type<typeof SeenTools> {}

export const Switches = Schema.Record(Schema.String, Schema.Boolean)

export const ProjectAgentTools = Schema.Struct({
  skills: Schema.Array(Skill),
  mcp_servers: Schema.Array(McpServer),
  disabled_skills: StrArr,
  disabled_mcp_servers: StrArr,
  seen: Schema.Record(Schema.String, SeenTools),
  global_skills: Schema.Array(Skill),
  global_mcp_servers: Schema.Array(McpServer),
  skill_sources: Schema.Array(SkillSource),
  profile_switches: Switches,
  project_switches: Switches,
})
export interface ProjectAgentTools extends Schema.Schema.Type<typeof ProjectAgentTools> {}

export const GlobalAgentTools = Schema.Struct({
  skills: Schema.Array(Skill),
  mcp_servers: Schema.Array(McpServer),
  skill_sources: Schema.Array(SkillSource),
  profile_switches: Schema.Record(Schema.String, Switches),
})
export interface GlobalAgentTools extends Schema.Schema.Type<typeof GlobalAgentTools> {}

export const SkillSourceSynced = Schema.Struct({ source: SkillSource, skills: Schema.Array(Skill) })
export interface SkillSourceSynced extends Schema.Schema.Type<typeof SkillSourceSynced> {}

export const SwitchScope = Schema.Literals(["profile", "project"])
export type SwitchScope = typeof SwitchScope.Type

export const AgentToolSwitch = Schema.Struct({
  scope: SwitchScope,
  scope_id: Schema.String,
  item_id: OptKeyNullStr,
  source_id: OptKeyNullStr,
  enabled: NullBool,
})
export interface AgentToolSwitch extends Schema.Schema.Type<typeof AgentToolSwitch> {}

export const SkillInput = Schema.Struct({ content: OptKeyStr, enabled: OptKeyBool })
export interface SkillInput extends Schema.Schema.Type<typeof SkillInput> {}

export const McpServerInput = Schema.Struct({ name: OptKeyStr, config: Schema.optionalKey(Schema.Unknown), enabled: OptKeyBool, auto_allow: OptKeyBool })
export interface McpServerInput extends Schema.Schema.Type<typeof McpServerInput> {}

export const ProjectAgentToolsPatch = Schema.Struct({ disabled_skills: Schema.optionalKey(StrArr), disabled_mcp_servers: Schema.optionalKey(StrArr) })
export interface ProjectAgentToolsPatch extends Schema.Schema.Type<typeof ProjectAgentToolsPatch> {}

export const TaskSkill = Schema.Struct({ name: Schema.String, description: Schema.String })
export interface TaskSkill extends Schema.Schema.Type<typeof TaskSkill> {}

export const TaskSkills = Schema.Struct({
  agent: Agent,
  skills: Schema.Array(TaskSkill),
  output_styles: Schema.optionalKey(Schema.Array(TaskSkill)),
  output_style: OptKeyNullStr,
})
export interface TaskSkills extends Schema.Schema.Type<typeof TaskSkills> {}

export const ToolOwner = Schema.NullOr(ProjectId)
