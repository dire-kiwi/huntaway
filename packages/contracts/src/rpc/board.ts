import { Schema } from "effect"
import { Rpc, RpcGroup } from "effect/rpc"
import { Paired, PIN_DIGITS } from "../device.ts"
import { DirListing } from "../dirs.ts"
import { Invalid, NotFound, Unavailable } from "../errors.ts"
import { BoardMessage } from "../events.ts"
import { Health, HostInfo, HostSettings, HostSettingsPatch } from "../host.ts"
import { DefaultPrompts } from "../project.ts"
import { NullInt, NullStr, OptBool, OptNullStr, OptStr } from "../schema.ts"
import { Auth } from "../session.ts"
import { SettingsSyncStatus, SyncEntry } from "../settingsSync.ts"
import { Timestamp } from "../time.ts"
import { ServerStatus, UpdateRequest, UpdateResult } from "../update.ts"
import { Usage } from "../usage.ts"
import { adminRpc, ErrCU, ErrICU, ErrIU, readRpc, setRpc } from "./helpers.ts"

export const PreviewStatus = Schema.Struct({ up: Schema.Boolean, status: NullInt, error: OptStr })
export type PreviewStatus = typeof PreviewStatus.Type

export class BoardRpcs extends RpcGroup.make(
  readRpc("board.watch", {
    payload: { since: Schema.optional(Schema.Struct({ boot: Schema.String, seq: Schema.Int })), events_only: OptBool, compact: OptBool, deltas: OptBool },
    success: BoardMessage,
    stream: true,
  }),
  readRpc("board.previewStatus", { payload: { url: Schema.String }, success: PreviewStatus, error: Invalid }),
).middleware(Auth) {}

export class HostRpcGroup extends RpcGroup.make(
  readRpc("host.info", { success: HostInfo }),
  readRpc("host.settings", { success: HostSettings }),
  setRpc("host.updateSettings", { payload: { patch: HostSettingsPatch }, success: HostSettings, error: Invalid }),
  readRpc("host.usage", { payload: { refresh: OptBool }, success: Schema.Array(Usage) }),
  adminRpc("host.listDirs", { payload: { path: OptStr }, success: DirListing, error: Invalid }),
  readRpc("host.defaultPrompts", { success: DefaultPrompts }),
).middleware(Auth) {}

export class PublicRpcs extends RpcGroup.make(
  Rpc.make("public.health", { success: Health }),
  Rpc.make("public.openToken", { success: Schema.Struct({ token: Schema.String }), error: NotFound }),
  Rpc.make("public.pair", {
    payload: { pin: Schema.String.check(Schema.isMaxLength(PIN_DIGITS * 4)), name: Schema.String.check(Schema.isMaxLength(200)) },
    success: Paired,
    error: ErrIU,
  }),
) {}

export class SettingsSyncRpcs extends RpcGroup.make(
  setRpc("settingsSync.get", { success: SettingsSyncStatus }),
  setRpc("settingsSync.merge", { payload: { entries: Schema.Array(SyncEntry) }, success: Schema.Struct({ merged: Schema.Int }), error: ErrIU }),
  setRpc("settingsSync.resolve", { payload: { name: Schema.String, value: Schema.optional(Schema.Unknown) }, success: SettingsSyncStatus, error: ErrIU }),
).middleware(Auth) {}

export class AdminRpcs extends RpcGroup.make(
  adminRpc("admin.status", { success: ServerStatus }),
  adminRpc("admin.restart", { payload: { rebuild: OptBool }, error: ErrCU }),
  adminRpc("admin.update", { payload: UpdateRequest, success: UpdateResult, error: ErrICU }),
  adminRpc("admin.checkRelease", { success: ServerStatus, error: Unavailable }),
  adminRpc("admin.updateRelease", { payload: { version: Schema.String }, error: ErrICU }),
  adminRpc("admin.rollback", { error: ErrCU }),
  adminRpc("admin.installService", { error: ErrCU }),
).middleware(Auth) {}

export const TelemetryLogs = Schema.Literals(["off", "warn", "info"])
export type TelemetryLogs = typeof TelemetryLogs.Type

export const TelemetryState = Schema.Literals(["off", "ok", "retrying", "error"])
export type TelemetryState = typeof TelemetryState.Type

export const TelemetryStatus = Schema.Struct({
  url: NullStr,
  database: Schema.String,
  user: NullStr,
  has_password: Schema.Boolean,
  logs: TelemetryLogs,
  agents: Schema.Boolean,
  flag_url: NullStr,
  from: Schema.NullOr(Schema.Literals(["settings", "flag"])),
  state: TelemetryState,
  queued: Schema.Record(Schema.String, Schema.Int),
  sent: Schema.Int,
  dropped: Schema.Int,
  last_ok_at: Schema.NullOr(Timestamp),
  last_error: NullStr,
  last_error_at: Schema.NullOr(Timestamp),
  next_attempt_at: Schema.NullOr(Timestamp),
})
export interface TelemetryStatus extends Schema.Schema.Type<typeof TelemetryStatus> {}

export const TelemetryPatch = Schema.Struct({
  url: OptNullStr,
  database: OptNullStr,
  user: OptNullStr,
  password: OptNullStr,
  logs: Schema.optional(TelemetryLogs),
  agents: OptBool,
})
export interface TelemetryPatch extends Schema.Schema.Type<typeof TelemetryPatch> {}

export const TelemetryTestResult = Schema.Struct({ ok: Schema.Boolean, error: NullStr })
export interface TelemetryTestResult extends Schema.Schema.Type<typeof TelemetryTestResult> {}

export const EventLoopReport = Schema.Struct({
  since: Timestamp,
  stall_log_ms: Schema.Finite,
  delay_ms: Schema.NullOr(
    Schema.Struct({
      count: Schema.Int,
      min: Schema.Finite,
      mean: Schema.Finite,
      p50: Schema.Finite,
      p90: Schema.Finite,
      p99: Schema.Finite,
      max: Schema.Finite,
    }),
  ),
  stalls: Schema.Array(Schema.Struct({ at: Timestamp, ms: Schema.Finite })),
})
export interface EventLoopReport extends Schema.Schema.Type<typeof EventLoopReport> {}

export class TelemetryRpcs extends RpcGroup.make(
  adminRpc("admin.telemetry", { success: TelemetryStatus }),
  adminRpc("admin.updateTelemetry", { payload: { patch: TelemetryPatch }, success: TelemetryStatus, error: Invalid }),
  adminRpc("admin.testTelemetry", { payload: { patch: TelemetryPatch }, success: TelemetryTestResult, error: Invalid }),
  adminRpc("admin.eventLoop", { payload: { reset: OptBool }, success: EventLoopReport }),
).middleware(Auth) {}
