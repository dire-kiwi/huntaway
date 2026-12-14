import { Schema, Struct } from "effect"
import { NullStr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const PushSubscriptionId = Schema.String.pipe(Schema.brand("PushSubscriptionId"))
export type PushSubscriptionId = typeof PushSubscriptionId.Type

export const PushPrompts = Schema.Literals(["off", "assistant", "all"])
export type PushPrompts = typeof PushPrompts.Type

export const PushEvents = Schema.Struct({
  attention: Schema.Boolean,
  review: Schema.Boolean,
  merge: Schema.Boolean,
  done: Schema.Boolean,
  prompts: PushPrompts,
  replies: Schema.Boolean,
  reports: Schema.Boolean,
})
export interface PushEvents extends Schema.Schema.Type<typeof PushEvents> {}

export const PushEventsPatch = PushEvents.mapFields(Struct.map(Schema.optional))
export interface PushEventsPatch extends Schema.Schema.Type<typeof PushEventsPatch> {}

export const PushKind = Schema.Literals(["web", "expo"])
export type PushKind = typeof PushKind.Type

export const PushDevice = Schema.Struct({
  id: PushSubscriptionId,
  endpoint: Schema.String,
  kind: PushKind,
  device_id: NullStr,
  name: Schema.String,
  events: PushEvents,
  created_at: Timestamp,
  last_sent_at: Schema.NullOr(Timestamp),
  last_error: NullStr,
})
export interface PushDevice extends Schema.Schema.Type<typeof PushDevice> {}

export const PushInfo = Schema.Struct({ public_key: Schema.String, subscriptions: Schema.Array(PushDevice) })
export interface PushInfo extends Schema.Schema.Type<typeof PushInfo> {}

export const PushKeys = Schema.Struct({ p256dh: Schema.String, auth: Schema.String })
export interface PushKeys extends Schema.Schema.Type<typeof PushKeys> {}
