import { Schema } from "effect"
import { RunId, TaskId } from "./ids.ts"
import { NullBool, NullInt, NullNum, NullStr, OptBool, OptStr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const DesktopInstall = Schema.Struct({
  version: Schema.String,
  phase: Schema.Literals(["downloading", "verifying", "unpacking", "done", "failed"]),
  received: Schema.Int,
  total: Schema.Int,
  error: NullStr,
  started_at: Timestamp,
  finished_at: Schema.NullOr(Timestamp),
})
export interface DesktopInstall extends Schema.Schema.Type<typeof DesktopInstall> {}

export const DesktopDriverStatus = Schema.Struct({
  state: Schema.Literals(["stopped", "starting", "running", "failed"]),
  version: NullStr,
  error: NullStr,
  started_at: Schema.NullOr(Timestamp),
  last_call_at: Schema.NullOr(Timestamp),
  tools: Schema.Int,
  stderr: Schema.String,
})
export interface DesktopDriverStatus extends Schema.Schema.Type<typeof DesktopDriverStatus> {}

export const DesktopStatus = Schema.Struct({
  enabled: Schema.Boolean,
  platform: Schema.String,
  release: Schema.NullOr(Schema.Struct({ version: Schema.String, bytes: Schema.Int })),
  installed: Schema.NullOr(Schema.Struct({ path: Schema.String, source: Schema.Literals(["installed", "env", "path"]), version: NullStr })),
  install: Schema.NullOr(DesktopInstall),
  driver: DesktopDriverStatus,
  session: NullStr,
  locked: NullBool,
  in_use_by: Schema.NullOr(Schema.Struct({ task_id: TaskId, title: Schema.String })),
})
export interface DesktopStatus extends Schema.Schema.Type<typeof DesktopStatus> {}

export const DesktopCheck = Schema.Struct({ ...DesktopStatus.fields, check: Schema.String })
export interface DesktopCheck extends Schema.Schema.Type<typeof DesktopCheck> {}

export const DesktopFrame = Schema.Struct({
  mime: Schema.String,
  data: Schema.String,
  width: NullNum,
  height: NullNum,
  pid: NullInt,
  window_id: NullInt,
  at: Timestamp,
  hash: OptStr,
})
export interface DesktopFrame extends Schema.Schema.Type<typeof DesktopFrame> {}

export const DesktopFrameResult = Schema.Struct({ frame: Schema.NullOr(DesktopFrame), reason: OptStr, unchanged: OptBool })
export interface DesktopFrameResult extends Schema.Schema.Type<typeof DesktopFrameResult> {}

export const DesktopOpStatus = Schema.Literals(["running", "ok", "failed", "interrupted"])
export type DesktopOpStatus = typeof DesktopOpStatus.Type

export const DesktopOp = Schema.Struct({
  id: Schema.String,
  task_id: TaskId,
  run_id: Schema.NullOr(RunId),
  op_id: NullStr,
  tool: Schema.Literals(["act", "launch", "clipboard"]),
  summary: Schema.String,
  status: DesktopOpStatus,
  result: NullStr,
  created_at: Timestamp,
  finished_at: Schema.NullOr(Timestamp),
})
export interface DesktopOp extends Schema.Schema.Type<typeof DesktopOp> {}

export const DesktopTarget = Schema.Struct({ pid: Schema.Int, window_id: NullInt, at: Timestamp })
export interface DesktopTarget extends Schema.Schema.Type<typeof DesktopTarget> {}

export const TaskDesktop = Schema.Struct({ ops: Schema.Array(DesktopOp), target: Schema.NullOr(DesktopTarget) })
export interface TaskDesktop extends Schema.Schema.Type<typeof TaskDesktop> {}
