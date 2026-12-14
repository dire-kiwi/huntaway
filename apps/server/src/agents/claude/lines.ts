import { Predicate, Result, Schema } from "effect"

const parent = { parent_tool_use_id: Schema.optionalKey(Schema.NullOr(Schema.String)) }
const session = { session_id: Schema.optionalKey(Schema.String) }
const uuid = { uuid: Schema.optionalKey(Schema.String) }
const count = Schema.optionalKey(Schema.NullOr(Schema.Finite))
const text = Schema.optionalKey(Schema.NullOr(Schema.String))
const unk = Schema.optionalKey(Schema.Unknown)
const optBool = Schema.optionalKey(Schema.NullOr(Schema.Boolean))

export const InitLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literal("init"),
  ...session,
  model: unk,
  tools: unk,
  mcp_servers: unk,
  skills: unk,
  slash_commands: unk,
  agents: unk,
  plugins: unk,
})
export type InitLine = typeof InitLine.Type

export const CompactMetadata = Schema.Struct({ trigger: text, pre_tokens: count, post_tokens: count, duration_ms: count })
export type CompactMetadata = typeof CompactMetadata.Type

export const CompactBoundaryLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literal("compact_boundary"),
  ...parent,
  ...session,
  compact_metadata: Schema.optionalKey(Schema.NullOr(CompactMetadata)),
})
export type CompactBoundaryLine = typeof CompactBoundaryLine.Type

export const BackgroundTasksLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literal("background_tasks_changed"),
  ...session,
  tasks: Schema.optionalKey(Schema.NullOr(Schema.Array(Schema.Unknown))),
})
export type BackgroundTasksLine = typeof BackgroundTasksLine.Type

export const TaskLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literals(["task_started", "task_progress", "task_updated", "task_notification"]),
  ...session,
  task_id: text,
  tool_use_id: text,
  task_type: text,
  description: text,
  prompt: text,
  subagent_type: text,
  model: text,
  is_backgrounded: optBool,
  status: text,
  summary: text,
  usage: Schema.optionalKey(Schema.NullOr(Schema.Struct({ total_tokens: count, tool_uses: count, duration_ms: count }))),
  patch: Schema.optionalKey(Schema.NullOr(Schema.Struct({ status: text }))),
})
export type TaskLine = typeof TaskLine.Type

export const ModelFallbackLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literals(["model_refusal_fallback", "model_fallback"]),
  ...session,
  scope: text,
  original_model: Schema.String,
  fallback_model: Schema.String,
  content: text,
})
export type ModelFallbackLine = typeof ModelFallbackLine.Type

export const NotificationLine = Schema.Struct({
  type: Schema.Literal("system"),
  subtype: Schema.Literal("notification"),
  ...session,
  key: text,
  text,
  color: text,
})
export type NotificationLine = typeof NotificationLine.Type

export const StreamEventLine = Schema.Struct({
  type: Schema.Literal("stream_event"),
  ...parent,
  ...session,
  event: Schema.Struct({
    type: Schema.String,
    delta: Schema.optionalKey(Schema.Struct({ type: Schema.optionalKey(Schema.String), text: Schema.optionalKey(Schema.String) })),
  }),
})
export type StreamEventLine = typeof StreamEventLine.Type

export const TextBlock = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
export const ThinkingBlock = Schema.Struct({ type: Schema.Literal("thinking"), thinking: Schema.String })
export const ToolUseBlock = Schema.Struct({ type: Schema.Literal("tool_use"), id: Schema.String, name: Schema.String, input: Schema.Unknown })
export type ToolUseBlock = typeof ToolUseBlock.Type
export const OtherBlock = Schema.Struct({ type: Schema.String })

export const AssistantBlock = Schema.Union([TextBlock, ThinkingBlock, ToolUseBlock, OtherBlock])
export type AssistantBlock = typeof AssistantBlock.Type

export const AssistantLine = Schema.Struct({
  type: Schema.Literal("assistant"),
  ...parent,
  ...session,
  ...uuid,
  message: Schema.Struct({
    id: Schema.optionalKey(Schema.String),
    model: Schema.optionalKey(Schema.String),
    content: Schema.Array(AssistantBlock),
    usage: unk,
  }),
  is_api_error_message: optBool,
  api_error: unk,
  api_error_params: unk,
  error: unk,
})
export type AssistantLine = typeof AssistantLine.Type

export const ToolResultBlock = Schema.Struct({
  type: Schema.Literal("tool_result"),
  tool_use_id: Schema.optionalKey(Schema.String),
  content: unk,
  is_error: optBool,
})
export type ToolResultBlock = typeof ToolResultBlock.Type

export const UserBlock = Schema.Union([ToolResultBlock, TextBlock, OtherBlock])
export type UserBlock = typeof UserBlock.Type

export const UserLine = Schema.Struct({
  type: Schema.Literal("user"),
  ...parent,
  ...session,
  ...uuid,
  message: Schema.Struct({ content: Schema.Union([Schema.String, Schema.Array(UserBlock)]) }),
  isSynthetic: optBool,
  isReplay: optBool,
  tool_use_result: unk,
  origin: unk,
  api_error: unk,
  api_error_params: unk,
})
export type UserLine = typeof UserLine.Type

export const ResultLine = Schema.Struct({
  type: Schema.Literal("result"),
  ...session,
  ...uuid,
  subtype: text,
  is_error: optBool,
  result: text,
  errors: unk,
  duration_ms: count,
  duration_api_ms: count,
  num_turns: count,
  total_cost_usd: count,
  modelUsage: unk,
  usage: unk,
  origin: unk,
  user_message_uuids: Schema.optionalKey(Schema.NullOr(Schema.Array(Schema.Unknown))),
  api_error: unk,
  api_error_params: unk,
})
export type ResultLine = typeof ResultLine.Type

export const CanUseTool = Schema.Struct({
  subtype: Schema.Literal("can_use_tool"),
  tool_name: Schema.String,
  input: unk,
  tool_use_id: text,
  permission_suggestions: unk,
  blocked_path: unk,
  decision_reason: unk,
  agent_id: unk,
})
export type CanUseTool = typeof CanUseTool.Type

export const McpMessage = Schema.Struct({ subtype: Schema.Literal("mcp_message"), server_name: Schema.String, message: Schema.Unknown })
export type McpMessage = typeof McpMessage.Type

export const OtherRequest = Schema.Struct({ subtype: Schema.String })

export const ControlRequestLine = Schema.Struct({
  type: Schema.Literal("control_request"),
  request_id: Schema.String,
  request: Schema.Union([CanUseTool, McpMessage, OtherRequest]),
})
export type ControlRequestLine = typeof ControlRequestLine.Type

export const ControlCancelLine = Schema.Struct({ type: Schema.Literal("control_cancel_request"), request_id: Schema.String })
export type ControlCancelLine = typeof ControlCancelLine.Type

export const ControlResponseLine = Schema.Struct({
  type: Schema.Literal("control_response"),
  response: Schema.Struct({
    subtype: Schema.String,
    request_id: Schema.optionalKey(Schema.String),
    response: unk,
    error: unk,
  }),
})
export type ControlResponseLine = typeof ControlResponseLine.Type

export const RateLimitLine = Schema.Struct({ type: Schema.Literal("rate_limit_event"), ...session, rate_limit_info: unk })
export type RateLimitLine = typeof RateLimitLine.Type

export const ClaudeLine = Schema.Union([
  InitLine,
  CompactBoundaryLine,
  BackgroundTasksLine,
  TaskLine,
  ModelFallbackLine,
  NotificationLine,
  StreamEventLine,
  AssistantLine,
  UserLine,
  ResultLine,
  ControlRequestLine,
  ControlCancelLine,
  ControlResponseLine,
  RateLimitLine,
])
export type ClaudeLine = typeof ClaudeLine.Type

export type LineProblem =
  | { readonly _tag: "NotJson" }
  | { readonly _tag: "Codex" }
  | { readonly _tag: "Ignored"; readonly type: string; readonly subtype: string | null }
  | { readonly _tag: "Unknown"; readonly type: string; readonly subtype: string | null }
  | { readonly _tag: "Malformed"; readonly type: string; readonly subtype: string | null; readonly issue: string }

const ignoredSystem = new Set(["status", "hook_started", "hook_response", "api_retry", "thinking_tokens"])

type Decoder = (input: unknown) => Result.Result<ClaudeLine, Schema.SchemaError>
const taskDecoder = Schema.decodeUnknownResult(TaskLine)
const fallbackDecoder = Schema.decodeUnknownResult(ModelFallbackLine)
const decoders: ReadonlyMap<string, Decoder> = new Map<string, Decoder>([
  ["system/init", Schema.decodeUnknownResult(InitLine)],
  ["system/compact_boundary", Schema.decodeUnknownResult(CompactBoundaryLine)],
  ["system/background_tasks_changed", Schema.decodeUnknownResult(BackgroundTasksLine)],
  ["system/task_started", taskDecoder],
  ["system/task_progress", taskDecoder],
  ["system/task_updated", taskDecoder],
  ["system/task_notification", taskDecoder],
  ["system/model_refusal_fallback", fallbackDecoder],
  ["system/model_fallback", fallbackDecoder],
  ["system/notification", Schema.decodeUnknownResult(NotificationLine)],
  ["stream_event", Schema.decodeUnknownResult(StreamEventLine)],
  ["assistant", Schema.decodeUnknownResult(AssistantLine)],
  ["user", Schema.decodeUnknownResult(UserLine)],
  ["result", Schema.decodeUnknownResult(ResultLine)],
  ["control_request", Schema.decodeUnknownResult(ControlRequestLine)],
  ["control_cancel_request", Schema.decodeUnknownResult(ControlCancelLine)],
  ["control_response", Schema.decodeUnknownResult(ControlResponseLine)],
  ["rate_limit_event", Schema.decodeUnknownResult(RateLimitLine)],
])

const parseJson = Schema.decodeUnknownResult(Schema.fromJsonString(Schema.Unknown))

export const decodeLine = (line: string): Result.Result<ClaudeLine, LineProblem> => {
  const parsed = parseJson(line)
  if (Result.isFailure(parsed) || !Predicate.isObject(parsed.success)) return Result.fail({ _tag: "NotJson" })
  const value = parsed.success
  if (value["method"] !== undefined) return Result.fail({ _tag: "Codex" })
  const type = typeof value["type"] === "string" ? value["type"] : ""
  const subtype = typeof value["subtype"] === "string" ? value["subtype"] : null
  if (type === "system" && subtype !== null && ignoredSystem.has(subtype)) return Result.fail({ _tag: "Ignored", type, subtype })
  const decode = decoders.get(type === "system" ? `system/${subtype ?? ""}` : type)
  if (decode === undefined) return Result.fail({ _tag: "Unknown", type, subtype })
  const decoded = decode(value)
  return Result.isFailure(decoded) ? Result.fail({ _tag: "Malformed", type, subtype, issue: decoded.failure.message }) : Result.succeed(decoded.success)
}
