import { Schema } from "effect"
import { OptKeyBool, OptKeyStr, UnknownRec } from "../schema.ts"
import { Todo } from "../task.ts"
import { Timestamp } from "../time.ts"

export const ThreadMetadata = UnknownRec
export type ThreadMetadata = typeof ThreadMetadata.Type

const itemBase = { id: Schema.String, parent_id: OptKeyStr, created_at: Schema.optionalKey(Timestamp), metadata: Schema.optionalKey(ThreadMetadata) }

export const UserMessage = Schema.Struct({ ...itemBase, type: Schema.Literal("user_message"), text: Schema.String, steered: OptKeyBool })
export type UserMessage = typeof UserMessage.Type

export const AssistantMessage = Schema.Struct({ ...itemBase, type: Schema.Literal("assistant_message"), text: Schema.String })
export type AssistantMessage = typeof AssistantMessage.Type

export const ToolKind = Schema.Literals(["shell", "read", "edit", "search", "web", "mcp", "app", "subagent", "todo", "other"])
export type ToolKind = typeof ToolKind.Type

export const ToolStatus = Schema.Literals(["pending", "running", "completed", "failed", "denied", "cancelled"])
export type ToolStatus = typeof ToolStatus.Type

export const ToolResult = Schema.Struct({ content: Schema.String, truncated: OptKeyBool, exit_code: Schema.optionalKey(Schema.Finite) })
export type ToolResult = typeof ToolResult.Type

export const FileChange = Schema.Struct({ path: Schema.String, op: Schema.Literals(["add", "update", "delete"]), diff: OptKeyStr, move_to: OptKeyStr })
export type FileChange = typeof FileChange.Type

export const SubagentStatus = Schema.Literals(["running", "completed", "failed", "stopped"])
export type SubagentStatus = typeof SubagentStatus.Type

export const SubagentState = Schema.Struct({
  status: SubagentStatus,
  background: OptKeyBool,
  agent_type: OptKeyStr,
  model: OptKeyStr,
  activity: OptKeyStr,
  tool_uses: Schema.optionalKey(Schema.Finite),
  summary: OptKeyStr,
  ended_at: Schema.optionalKey(Timestamp),
})
export type SubagentState = typeof SubagentState.Type

export const ToolCall = Schema.Struct({
  ...itemBase,
  type: Schema.Literal("tool_call"),
  name: Schema.String,
  kind: ToolKind,
  input: Schema.Unknown,
  status: ToolStatus,
  result: Schema.optionalKey(ToolResult),
  title: OptKeyStr,
  command: OptKeyStr,
  path: OptKeyStr,
  changes: Schema.optionalKey(Schema.Array(FileChange)),
  query: OptKeyStr,
  url: OptKeyStr,
  server: OptKeyStr,
  todos: Schema.optionalKey(Schema.Array(Todo)),
  subagent: Schema.optionalKey(SubagentState),
})
export type ToolCall = typeof ToolCall.Type

export const Compaction = Schema.Struct({
  ...itemBase,
  type: Schema.Literal("compaction"),
  trigger: Schema.optionalKey(Schema.Literals(["auto", "manual"])),
  summary: OptKeyStr,
  tokens_before: Schema.optionalKey(Schema.Finite),
})
export type Compaction = typeof Compaction.Type

export const Notice = Schema.Struct({
  ...itemBase,
  type: Schema.Literal("notice"),
  level: Schema.Literals(["info", "warning", "error"]),
  text: Schema.String,
  code: OptKeyStr,
  detail: OptKeyStr,
})
export type Notice = typeof Notice.Type

export const TurnResult = Schema.Struct({
  ...itemBase,
  type: Schema.Literal("turn_result"),
  ok: Schema.Boolean,
  interrupted: OptKeyBool,
  error: OptKeyStr,
  duration_ms: Schema.optionalKey(Schema.Finite),
})
export type TurnResult = typeof TurnResult.Type

export const Item = Schema.Union([
  UserMessage,
  AssistantMessage,
  Schema.Struct({ ...itemBase, type: Schema.Literal("reasoning"), text: Schema.String }),
  ToolCall,
  Compaction,
  Notice,
  TurnResult,
])
export type Item = typeof Item.Type
export type ItemType = Item["type"]
