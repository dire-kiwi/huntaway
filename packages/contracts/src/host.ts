import { Schema } from "effect"
import { ExperimentId } from "./experiments.ts"
import { HostId, LinkId } from "./ids.ts"
import { ImageGenerator } from "./image.ts"
import { NullBool, NullInt, NullStr, OptBool, OptKeyBool, OptKeyNullStr, OptKeyStr, OptNullStr, OptStr, StrArr } from "./schema.ts"
import { PermissionMode } from "./task.ts"
import { Timestamp } from "./time.ts"

export const HostEffort = Schema.Literals(["low", "medium", "high", "xhigh", "max"])
export type HostEffort = typeof HostEffort.Type

export const HostRole = Schema.Literals(["projects", "access"])
export type HostRole = typeof HostRole.Type

export const TerminalTool = Schema.Struct({ id: Schema.String, name: Schema.String, command: Schema.String })
export interface TerminalTool extends Schema.Schema.Type<typeof TerminalTool> {}

export const HostSettings = Schema.Struct({
  default_model: NullStr,
  default_effort: Schema.NullOr(HostEffort),
  default_permission_mode: Schema.NullOr(PermissionMode),
  image_generator: Schema.optionalKey(Schema.NullOr(ImageGenerator)),
  scratch_host: Schema.NullOr(LinkId),
  terminal_tools: Schema.Array(TerminalTool),
  public_url: NullStr,
  release_prereleases: Schema.Boolean,
  socks_proxy: OptKeyNullStr,
  settings_sync: Schema.Boolean,
  experiments: Schema.optionalKey(StrArr),
  role: Schema.optionalKey(HostRole),
})
export interface HostSettings extends Schema.Schema.Type<typeof HostSettings> {}

export const HostSettingsPatch = Schema.Struct({
  default_model: OptNullStr,
  default_effort: Schema.optional(Schema.NullOr(HostEffort)),
  default_permission_mode: Schema.optional(Schema.NullOr(PermissionMode)),
  /** Which backend generates and edits images (`antigravity` or `gpt_image`); null clears to automatic. */
  image_generator: Schema.optional(Schema.NullOr(ImageGenerator)),
  scratch_host: Schema.optional(Schema.NullOr(LinkId)),
  terminal_tools: Schema.optional(Schema.Array(Schema.Struct({ id: OptStr, name: Schema.String, command: Schema.String }))),
  public_url: OptNullStr,
  release_prereleases: OptBool,
  socks_proxy: OptNullStr,
  settings_sync: OptBool,
  experiments: Schema.optional(Schema.Array(ExperimentId)),
  role: Schema.optional(HostRole),
})
export interface HostSettingsPatch extends Schema.Schema.Type<typeof HostSettingsPatch> {}

export const UpdatesFrom = Schema.Literals(["checkout", "releases"])
export type UpdatesFrom = typeof UpdatesFrom.Type

export const Health = Schema.Struct({
  ok: Schema.Literal(true),
  host_id: HostId,
  version: Schema.String,
  protocol: Schema.Int,
  capabilities: StrArr,
  commit: NullStr,
  name: OptKeyStr,
})
export interface Health extends Schema.Schema.Type<typeof Health> {}

export const HostInfo = Schema.Struct({
  host_id: HostId,
  host_name: Schema.String,
  build_id: Schema.String,
  version: Schema.String,
  protocol: Schema.Int,
  capabilities: StrArr,
  read_only: Schema.Boolean,
  rehearsal: Schema.optional(Schema.Struct({ from: Schema.String, imported_at: Timestamp })),
  commit: NullStr,
  updates_from: Schema.NullOr(UpdatesFrom),
  agents: Schema.Boolean,
  agent_clis: StrArr,
  role: Schema.optionalKey(HostRole),
  data_dir: Schema.String,
  hostname: Schema.String,
  home: NullStr,
})
export interface HostInfo extends Schema.Schema.Type<typeof HostInfo> {}

export const Host = Schema.Struct({
  id: HostId,
  name: Schema.String,
  local: Schema.Boolean,
  connected: Schema.Boolean,
  mode: Schema.Literals(["local", "outbound", "inbound", "ssh", "reverse", "hub", "mesh"]),
  agents: NullBool,
  url: NullStr,
  version: NullStr,
  protocol: NullInt,
  capabilities: StrArr,
  commit: NullStr,
  updates_from: Schema.NullOr(UpdatesFrom),
  last_seen: Schema.NullOr(Timestamp),
  last_message_at: Schema.NullOr(Timestamp),
  uplink: Schema.Boolean,
  mesh: OptKeyBool,
  through: Schema.optionalKey(Schema.NullOr(HostId)),
  route: Schema.optionalKey(Schema.Array(HostId)),
  role: Schema.optionalKey(HostRole),
  status: Schema.optional(Schema.Literals(["connecting", "connected", "offline", "needs_update", "refused"])),
  status_reason: OptNullStr,
})
export interface Host extends Schema.Schema.Type<typeof Host> {}
