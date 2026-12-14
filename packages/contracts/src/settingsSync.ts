import { Schema } from "effect"
import { HostId } from "./ids.ts"
import { OptStr } from "./schema.ts"

export const SyncLost = Schema.Struct({ value: Schema.Unknown, by: Schema.String, at: Schema.String, since: OptStr })
export interface SyncLost extends Schema.Schema.Type<typeof SyncLost> {}

export const SyncEntry = Schema.Struct({
  name: Schema.String,
  value: Schema.Unknown,
  vv: Schema.Record(Schema.String, Schema.Int),
  changed_at: Schema.String,
  changed_by: Schema.String,
  since: Schema.String,
  lost: Schema.Array(SyncLost),
})
export interface SyncEntry extends Schema.Schema.Type<typeof SyncEntry> {}

export const SettingsSyncStatus = Schema.Struct({ enabled: Schema.Boolean, host_id: HostId, entries: Schema.Array(SyncEntry) })
export interface SettingsSyncStatus extends Schema.Schema.Type<typeof SettingsSyncStatus> {}
