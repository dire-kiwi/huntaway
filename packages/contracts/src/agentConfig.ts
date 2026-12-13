import { Schema } from "effect"
import { AgentConfigId } from "./ids.ts"
import { NullStr, OptBool, OptNullStr, OptStr, StrArr } from "./schema.ts"
import { Agent } from "./task.ts"
import { Timestamp } from "./time.ts"

export const AgentConfig = Schema.Struct({
  id: AgentConfigId,
  name: Schema.String,
  config_dir: Schema.String,
  agent: Agent,
  command: OptNullStr,
  show_usage: Schema.Boolean,
  restart_window: Schema.Boolean,
  api_url: NullStr,
  settings_api_url: NullStr,
  has_api_key: Schema.Boolean,
  has_management_key: Schema.Boolean,
  created_at: Timestamp,
})
export interface AgentConfig extends Schema.Schema.Type<typeof AgentConfig> {}

export const AgentModel = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  description: NullStr,
  is_default: Schema.Boolean,
  efforts: StrArr,
  default_effort: NullStr,
})
export interface AgentModel extends Schema.Schema.Type<typeof AgentModel> {}

const commonFields = {
  config_dir: OptStr,
  agent: Schema.optional(Agent),
  command: OptNullStr,
  api_url: OptNullStr,
  api_key: OptNullStr,
  management_key: OptNullStr,
}

export const NewAgentConfig = Schema.Struct({ name: Schema.String, ...commonFields })
export interface NewAgentConfig extends Schema.Schema.Type<typeof NewAgentConfig> {}

export const AgentConfigPatch = Schema.Struct({ name: OptStr, ...commonFields, show_usage: OptBool, restart_window: OptBool })
export interface AgentConfigPatch extends Schema.Schema.Type<typeof AgentConfigPatch> {}
