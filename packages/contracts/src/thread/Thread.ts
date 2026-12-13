import { Schema } from "effect"
import { TaskId } from "../ids.ts"
import { OptKeyStr } from "../schema.ts"
import { Agent, Effort, type PermissionMode } from "../task.ts"
import { Timestamp } from "../time.ts"

export const ThreadPermissionMode = Schema.Literals(["default", "accept_edits", "auto", "plan", "bypass", "dont_ask"])
export type ThreadPermissionMode = typeof ThreadPermissionMode.Type

const toThread: { readonly [M in PermissionMode]: ThreadPermissionMode } = {
  default: "default",
  acceptEdits: "accept_edits",
  auto: "auto",
  plan: "plan",
  dontAsk: "dont_ask",
  bypassPermissions: "bypass",
}

const fromThread: { readonly [M in ThreadPermissionMode]: PermissionMode } = {
  default: "default",
  accept_edits: "acceptEdits",
  auto: "auto",
  plan: "plan",
  dont_ask: "dontAsk",
  bypass: "bypassPermissions",
}

export const toThreadPermissionMode = (mode: PermissionMode): ThreadPermissionMode => toThread[mode]
export const fromThreadPermissionMode = (mode: ThreadPermissionMode): PermissionMode => fromThread[mode]

export const Thread = Schema.Struct({
  id: TaskId,
  harness: Agent,
  status: Schema.Literals(["idle", "running", "waiting"]),
  title: OptKeyStr,
  model: OptKeyStr,
  effort: Schema.optionalKey(Effort),
  permission_mode: Schema.optionalKey(ThreadPermissionMode),
  cwd: OptKeyStr,
  session_id: OptKeyStr,
  created_at: Timestamp,
  updated_at: Schema.optionalKey(Timestamp),
})
export type Thread = typeof Thread.Type
