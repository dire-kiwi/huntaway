import { Effect, Option, Schema } from "effect"
import { McpSchema } from "effect/ai"
import { toJson } from "../platform/columns.ts"
import { BoardContent } from "./tool.ts"
import type { ServerName, ToolResult } from "./tool.ts"

export const DEFAULT_PROTOCOL = "2025-06-18"
export type RpcId = string | number
const isRpcId = (u: unknown): u is RpcId => typeof u === "string" || typeof u === "number"
const optUnknown = Schema.optional(Schema.Unknown)

const Message = Schema.Struct({ id: optUnknown, method: optUnknown, params: optUnknown })
export type Incoming =
  | { readonly _tag: "Request"; readonly id: RpcId; readonly method: string; readonly params: unknown }
  | { readonly _tag: "Notification"; readonly method: string; readonly params: unknown }
  | { readonly _tag: "Invalid" }

export const readMessage = (u: unknown): Incoming => {
  const found = Schema.decodeUnknownOption(Message)(u)
  if (Option.isNone(found)) return { _tag: "Invalid" }
  const { id, method, params } = found.value
  const name = typeof method === "string" ? method : ""
  return isRpcId(id) ? { _tag: "Request", id, method: name, params } : { _tag: "Notification", method: name, params }
}

const CallParamsSchema = Schema.Struct({ name: optUnknown, arguments: optUnknown, _meta: Schema.optional(Schema.Struct({ progressToken: optUnknown })) })
export interface CallParams {
  readonly name: string
  readonly args: unknown
  readonly progressToken: RpcId | undefined
}
export const callParams = (params: unknown): CallParams => {
  const found = Option.getOrUndefined(Schema.decodeUnknownOption(CallParamsSchema)(params))
  const token = found?._meta?.progressToken
  return { name: typeof found?.name === "string" ? found.name : "", args: found?.arguments ?? null, progressToken: isRpcId(token) ? token : undefined }
}

const CancelledParams = Schema.Struct({ requestId: optUnknown })
export const cancelledId = (params: unknown): RpcId | undefined => {
  const id = Option.getOrUndefined(Schema.decodeUnknownOption(CancelledParams)(params))?.requestId
  return isRpcId(id) ? id : undefined
}

const ProtocolParams = Schema.Struct({ protocolVersion: optUnknown })
export const askedProtocol = (params: unknown): string => {
  const v = Option.getOrUndefined(Schema.decodeUnknownOption(ProtocolParams)(params))?.protocolVersion
  return typeof v === "string" ? v : DEFAULT_PROTOCOL
}

export type RpcResponse =
  | { readonly jsonrpc: "2.0"; readonly id: RpcId | null; readonly result: unknown }
  | { readonly jsonrpc: "2.0"; readonly id: RpcId | null; readonly error: { readonly code: number; readonly message: string } }

export const rpcResult = (id: RpcId | null, result: unknown): RpcResponse => ({ jsonrpc: "2.0", id, result })
export const rpcError = (id: RpcId | null, code: number, message: string): RpcResponse => ({ jsonrpc: "2.0", id, error: { code, message } })

export const METHOD_NOT_FOUND = McpSchema.METHOD_NOT_FOUND_ERROR_CODE
export const PARSE_ERROR = McpSchema.PARSE_ERROR_CODE
export const INVALID_REQUEST = McpSchema.INVALID_REQUEST_ERROR_CODE
export const INTERNAL_ERROR = McpSchema.INTERNAL_ERROR_CODE

export const toolError = (text: string) => ({ content: [{ type: "text", text }], isError: true })

const PrettyJson = Schema.fromJsonString(Schema.Unknown, { space: 2 })
const isContent = Schema.is(Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) }))
const isBoardContent = Schema.is(BoardContent)

export const callResult = (result: ToolResult, server: ServerName = "huntaway"): Effect.Effect<unknown> =>
  result._tag === "Err"
    ? Effect.succeed(toolError(`Error: ${result.message}`))
    : server !== "huntaway" && isContent(result.value)
      ? Effect.succeed(result.value)
      : isBoardContent(result.value)
        ? Effect.succeed({ content: result.value.content, ...(result.value.isError === true ? { isError: true } : {}) })
        : Schema.encodeEffect(PrettyJson)(result.value).pipe(
            Effect.orDie,
            Effect.map((text) => ({ content: [{ type: "text", text }] })),
          )

export const SavedControlCall = Schema.Struct({
  request_id: Schema.String,
  rpc_id: Schema.Union([Schema.String, Schema.Finite]),
  arguments: optUnknown,
  codex: optUnknown,
})
export type SavedControlCall = typeof SavedControlCall.Type

export const mcpResponseLine = (requestId: string, response: RpcResponse) =>
  toJson({ type: "control_response", response: { subtype: "success", request_id: requestId, response: { mcp_response: response } } })
export const controlErrorLine = (requestId: string, error: string) =>
  toJson({ type: "control_response", response: { subtype: "error", request_id: requestId, error } })
