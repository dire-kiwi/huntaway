import { Schema } from "effect"
import { AgentConfigId, ProfileId } from "./ids.ts"
import { NullInt, NullStr, OptBool, OptNullStr, OptStr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const SpaceState = Schema.Literals(["preparing", "running", "stopped", "failed"])
export type SpaceState = typeof SpaceState.Type

export const Space = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  image: Schema.String,
  state: SpaceState,
  detail: NullStr,
  direct: Schema.Boolean,
  claude_config_id: Schema.NullOr(AgentConfigId),
  codex_config_id: Schema.NullOr(AgentConfigId),
  created_at: Timestamp,
})
export interface Space extends Schema.Schema.Type<typeof Space> {}

export const SpacesStatus = Schema.Struct({
  docker: Schema.Struct({ available: Schema.Boolean, version: NullStr, reason: NullStr }),
  agent_tools: Schema.Boolean,
  base_image: Schema.String,
  spaces: Schema.Array(Space),
})
export interface SpacesStatus extends Schema.Schema.Type<typeof SpacesStatus> {}

export const NewSpace = Schema.Struct({
  name: Schema.String,
  claude_config_id: Schema.optional(Schema.NullOr(AgentConfigId)),
  codex_config_id: Schema.optional(Schema.NullOr(AgentConfigId)),
  direct: OptBool,
})
export interface NewSpace extends Schema.Schema.Type<typeof NewSpace> {}

export const SpaceView = Schema.Struct({ relay_path: Schema.String, direct_port: NullInt, fragment: Schema.String, expires_at: Timestamp })
export interface SpaceView extends Schema.Schema.Type<typeof SpaceView> {}

export const SignIn = Schema.Struct({
  id: Schema.String,
  profile_id: ProfileId,
  origin: Schema.String,
  login_url: Schema.String,
  username: Schema.String,
  label: NullStr,
  created_at: Timestamp,
  updated_at: Timestamp,
  last_used_at: Schema.NullOr(Timestamp),
})
export interface SignIn extends Schema.Schema.Type<typeof SignIn> {}

export const Password = Schema.RedactedFromValue(Schema.String)

export const NewSignIn = Schema.Struct({ profile_id: ProfileId, url: Schema.String, username: Schema.String, password: Password, label: OptNullStr })
export interface NewSignIn extends Schema.Schema.Type<typeof NewSignIn> {}

export const SignInChange = Schema.Struct({ id: Schema.String, url: OptStr, username: OptStr, password: Schema.optional(Password), label: OptNullStr })
export interface SignInChange extends Schema.Schema.Type<typeof SignInChange> {}

export const SignedIn = Schema.Struct({
  origin: Schema.String,
  username_hint: Schema.String,
  submitted: Schema.Boolean,
  page_url: Schema.String,
  password_in_address: Schema.Boolean,
  session: Schema.String,
  target_id: Schema.String,
  tab_id: Schema.String,
})
export interface SignedIn extends Schema.Schema.Type<typeof SignedIn> {}
