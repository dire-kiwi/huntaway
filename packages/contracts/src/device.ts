import { Schema } from "effect"
import { DeviceId, HostId } from "./ids.ts"
import { Timestamp } from "./time.ts"

export const PIN_DIGITS = 6
export const PIN_TRIES = 5
export const PIN_TTL_SECS = 300

export const Device = Schema.Struct({ id: DeviceId, name: Schema.String, created_at: Timestamp, last_used_at: Schema.NullOr(Timestamp) })
export interface Device extends Schema.Schema.Type<typeof Device> {}

export const Pairing = Schema.Struct({ pin: Schema.String, expires_at: Timestamp, tries_left: Schema.Int })
export interface Pairing extends Schema.Schema.Type<typeof Pairing> {}

export const DeviceList = Schema.Struct({ devices: Schema.Array(Device), pairing: Schema.NullOr(Pairing), current: Schema.NullOr(DeviceId) })
export interface DeviceList extends Schema.Schema.Type<typeof DeviceList> {}

export const Paired = Schema.Struct({ token: Schema.String, device: Device, host_id: HostId, host_name: Schema.String })
export interface Paired extends Schema.Schema.Type<typeof Paired> {}
