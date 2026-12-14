import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { DeviceList, Pairing } from "../device.ts"
import { Conflict, External, HostOffline, HostRefused, Invalid, NotFound, Unavailable } from "../errors.ts"
import { Host } from "../host.ts"
import { DeviceId, HostId, LinkId } from "../ids.ts"
import { AssertedSession, LinkHello, LinkRefused, OpenStream } from "../link.ts"
import { PushDevice, PushEventsPatch, PushInfo, PushKeys, PushSubscriptionId } from "../push.ts"
import { NullBool, NullInt, NullStr, OptBool, OptInt, OptStr, StrArr } from "../schema.ts"
import { Auth, Scope } from "../session.ts"
import { UpdateResult } from "../update.ts"
import { adminRpc, ErrIU, ErrNI, linkRpc, opRpc, readRpc } from "./helpers.ts"

export const AddHost = Schema.Struct({ url: Schema.String, token: Schema.String })
export const AddSshHost = Schema.Struct({ target: Schema.String, ssh_port: OptInt, remote_port: OptInt })

export const JoinInfo = Schema.Struct({ hub_token: Schema.String, host_token: Schema.String, command: Schema.String })
export interface JoinInfo extends Schema.Schema.Type<typeof JoinInfo> {}

export const FoundHost = Schema.Struct({
  host_id: Schema.NullOr(HostId),
  name: Schema.String,
  url: Schema.String,
  via: Schema.Literals(["lan", "tailscale", "mesh"]),
  through: OptStr,
  version: NullStr,
  protocol: NullInt,
  capabilities: Schema.NullOr(StrArr),
  linked: Schema.Boolean,
})
export interface FoundHost extends Schema.Schema.Type<typeof FoundHost> {}

export const CopyConfig = Schema.Struct({ from_host: HostId, to_host: HostId, config: OptStr, profile: OptStr, config_dir: OptStr, overwrite: OptBool })

export class DeviceRpcs extends RpcGroup.make(
  adminRpc("hub.devices.list", { success: DeviceList }),
  adminRpc("hub.devices.startPairing", { success: Pairing, error: Unavailable }),
  adminRpc("hub.devices.stopPairing", {}),
  adminRpc("hub.devices.revoke", { payload: { id: DeviceId }, error: NotFound }),
  readRpc("hub.devices.unpair", { error: ErrNI }),
).middleware(Auth) {}

export class HubHostRpcs extends RpcGroup.make(
  readRpc("hub.hosts.watch", { success: Schema.Array(Host), stream: true }),
  readRpc("hub.hosts.list", { success: Schema.Array(Host) }),
  adminRpc("hub.hosts.add", { payload: AddHost, success: Host, error: Invalid }),
  adminRpc("hub.hosts.addSsh", { payload: AddSshHost, success: Schema.Struct({ id: HostId, name: Schema.String, started: NullBool }), error: ErrIU }),
  adminRpc("hub.hosts.sshKey", { success: Schema.Struct({ public_key: Schema.String }), error: Unavailable }),
  adminRpc("hub.hosts.join", { payload: { url: Schema.String }, success: JoinInfo }),
  adminRpc("hub.hosts.discover", { success: Schema.Struct({ tailscale: Schema.Boolean, hosts: Schema.Array(FoundHost) }), error: Unavailable }),
  adminRpc("hub.hosts.update", { payload: { id: LinkId, name: OptStr, uplink: OptBool, mesh: OptBool }, error: NotFound }),
  adminRpc("hub.hosts.remove", { payload: { id: LinkId } }),
  adminRpc("hub.hosts.copyConfig", {
    payload: CopyConfig,
    success: Schema.Struct({ ok: Schema.Boolean, files: Schema.NullOr(StrArr) }),
    error: Schema.Union([Invalid, NotFound, HostOffline, Unavailable]),
  }),
  adminRpc("hub.hosts.pushUpdate", { payload: { id: LinkId }, success: UpdateResult, error: Schema.Union([Invalid, Conflict, HostOffline, Unavailable]) }),
  readRpc("hub.hosts.openRelay", {
    payload: {
      host_id: HostId,
      path: OptStr,
      as: Schema.optional(Schema.Struct({ kind: Schema.Literals(["board", "device"]), scopes: Schema.Array(Scope), device_id: Schema.NullOr(DeviceId) })),
    },
    success: Schema.Struct({ ticket: Schema.String }),
    error: Schema.Union([NotFound, Invalid, HostOffline, HostRefused, Conflict]),
  }),
).middleware(Auth) {}

export const HubRpcs = HubHostRpcs.merge(DeviceRpcs)

export class PushRpcs extends RpcGroup.make(
  readRpc("hub.push.info", { success: PushInfo }),
  opRpc("hub.push.subscribe", {
    payload: { endpoint: Schema.String, keys: PushKeys, name: OptStr, events: Schema.optional(PushEventsPatch) },
    success: PushDevice,
    error: Invalid,
  }),
  opRpc("hub.push.update", {
    payload: { id: PushSubscriptionId, name: OptStr, events: Schema.optional(PushEventsPatch) },
    success: PushDevice,
    error: NotFound,
  }),
  opRpc("hub.push.unsubscribe", { payload: { id: PushSubscriptionId }, error: NotFound }),
  opRpc("hub.push.test", { payload: { id: PushSubscriptionId }, error: Schema.Union([NotFound, External]) }),
).middleware(Auth) {}

export const ToolOutcome = Schema.Union([
  Schema.TaggedStruct("Ok", { value: Schema.Unknown }),
  Schema.TaggedStruct("Err", { message: Schema.String, not_found: Schema.Boolean }),
  Schema.TaggedStruct("Off", { why: NullStr }),
])
export type ToolOutcome = typeof ToolOutcome.Type

export const RemoteToolCall = Schema.Struct({
  profile: Schema.String,
  tool: Schema.String,
  args: Schema.Unknown,
  call_id: NullStr,
  hops: Schema.optionalKey(Schema.Int),
  unlimited_hops: Schema.optionalKey(Schema.Boolean),
})
export interface RemoteToolCall extends Schema.Schema.Type<typeof RemoteToolCall> {}

export class ToolRpcs extends RpcGroup.make(
  linkRpc("tools.call", { payload: Schema.Struct({ ...RemoteToolCall.fields, up: Schema.Boolean }), success: ToolOutcome }),
).middleware(Auth) {}

export const UpCall = Schema.Struct({ id: Schema.Int, ...RemoteToolCall.fields, call_id: Schema.String })
export interface UpCall extends Schema.Schema.Type<typeof UpCall> {}

export const UpCallResult = Schema.Struct({ id: Schema.Int, outcome: ToolOutcome })
export interface UpCallResult extends Schema.Schema.Type<typeof UpCallResult> {}

export class LinkRpcs extends RpcGroup.make(
  linkRpc("link.hello", { payload: LinkHello, success: LinkHello, error: LinkRefused }),
  linkRpc("link.attach", { payload: LinkHello, success: OpenStream, error: LinkRefused, stream: true }),
  linkRpc("link.upcalls", { payload: LinkHello, success: UpCall, error: LinkRefused, stream: true }),
  linkRpc("link.ticket", { payload: { path: Schema.String, session: AssertedSession }, success: Schema.Struct({ ticket: Schema.String }), error: LinkRefused }),
  linkRpc("link.upcallResult", { payload: UpCallResult }),
).middleware(Auth) {}
