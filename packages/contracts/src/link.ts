import { Schema } from "effect"
import { HostRole, UpdatesFrom } from "./host.ts"
import { DeviceId, HostId } from "./ids.ts"
import { NullStr, StrArr } from "./schema.ts"
import { Scope } from "./session.ts"

export const LINK_HEADER = "x-huntaway-link"
export const SESSION_HEADER = "x-huntaway-session"

export const AssertedSession = Schema.Struct({
  kind: Schema.Literals(["board", "device", "link"]),
  scopes: Schema.Array(Scope),
  device_id: Schema.NullOr(DeviceId),
  exp: Schema.Int,
})
export interface AssertedSession extends Schema.Schema.Type<typeof AssertedSession> {}

export const LinkHello = Schema.Struct({
  host_id: HostId,
  name: Schema.String,
  protocol: Schema.Int,
  version: Schema.String,
  capabilities: StrArr,
  commit: NullStr,
  agents: Schema.Boolean,
  updates_from: Schema.NullOr(UpdatesFrom),
  role: Schema.optionalKey(HostRole),
})
export interface LinkHello extends Schema.Schema.Type<typeof LinkHello> {}

export const LinkStatus = Schema.Literals(["connecting", "connected", "offline", "needs_update", "refused"])
export type LinkStatus = typeof LinkStatus.Type

export class LinkRefused extends Schema.TaggedError<LinkRefused, { readonly brand: unique symbol }>()("LinkRefused", { reason: Schema.String }) {}

export const OpenStream = Schema.Struct({ id: Schema.String, path: Schema.String, session: AssertedSession })
export interface OpenStream extends Schema.Schema.Type<typeof OpenStream> {}
