import { Schema } from "effect"
import { AgentConfigId, LinkId, ProfileId } from "./ids.ts"
import { Reviewer } from "./project.ts"
import { NullStr, OptBool, OptNullStr, OptStr, StrArr } from "./schema.ts"
import { Effort } from "./task.ts"
import { Timestamp } from "./time.ts"

export const Profile = Schema.Struct({
  id: ProfileId,
  name: Schema.String,
  claude_config_ids: Schema.Array(AgentConfigId),
  default_model: NullStr,
  default_output_style: OptNullStr,
  agent_access: StrArr,
  github_account: NullStr,
  clone_dir: NullStr,
  asana_user: NullStr,
  asana_enabled: Schema.Boolean,
  limit_wait: Schema.Boolean,
  limit_switch: Schema.Boolean,
  reviewers: Schema.Array(Reviewer),
  summarizers: Schema.Array(Reviewer),
  merge_approval: Schema.Boolean,
  require_pr_approval: Schema.Boolean,
  assistant_host: Schema.NullOr(LinkId),
  assistant_config_id: Schema.NullOr(AgentConfigId),
  assistant_model: OptNullStr,
  assistant_effort: Schema.optional(Schema.NullOr(Effort)),
  threads_config_id: Schema.NullOr(AgentConfigId),
  telemetry: Schema.Boolean,
  telemetry_titles: Schema.Boolean,
  tint: NullStr,
  created_at: Timestamp,
})
export interface Profile extends Schema.Schema.Type<typeof Profile> {}

const profileInputFields = {
  claude_config_ids: Schema.optional(Schema.Array(AgentConfigId)),
  default_model: OptNullStr,
  default_output_style: OptNullStr,
  agent_access: Schema.optional(StrArr),
  github_account: OptNullStr,
  clone_dir: OptNullStr,
  asana_enabled: OptBool,
  limit_wait: OptBool,
  limit_switch: OptBool,
  reviewers: Schema.optional(Schema.NullOr(Schema.Array(Reviewer))),
  summarizers: Schema.optional(Schema.NullOr(Schema.Array(Reviewer))),
  merge_approval: OptBool,
  require_pr_approval: OptBool,
  assistant_host: Schema.optional(Schema.NullOr(LinkId)),
  assistant_config_id: Schema.optional(Schema.NullOr(AgentConfigId)),
  assistant_model: OptNullStr,
  assistant_effort: Schema.optional(Schema.NullOr(Effort)),
  threads_config_id: Schema.optional(Schema.NullOr(AgentConfigId)),
  tint: OptNullStr,
}

export const NewProfile = Schema.Struct({ name: Schema.String, ...profileInputFields })
export interface NewProfile extends Schema.Schema.Type<typeof NewProfile> {}

export const ProfilePatch = Schema.Struct({
  name: OptStr,
  ...profileInputFields,
  asana_token: OptNullStr,
  telemetry: OptBool,
  telemetry_titles: OptBool,
})
export interface ProfilePatch extends Schema.Schema.Type<typeof ProfilePatch> {}
