import { Predicate, Result, Schema } from "effect"
import { BOARD_TOOLS_METHOD, MODEL_METHOD } from "./items.ts"
import type { CodexRequest } from "./requests.ts"

export const KEPT_METHODS = [
  "thread/started",
  "thread/status/changed",
  "thread/closed",
  "turn/started",
  "turn/completed",
  "turn/plan/updated",
  "item/started",
  "item/completed",
  "item/agentMessage/delta",
  "thread/compacted",
  "thread/tokenUsage/updated",
  "account/rateLimits/updated",
  "error",
  "warning",
  "model/rerouted",
  "mcpServer/startupStatus/updated",
] as const
export type KeptMethod = (typeof KEPT_METHODS)[number]

const RpcId = Schema.Union([Schema.Finite, Schema.String])
const NotificationLine = Schema.Struct({
  method: Schema.Literals(KEPT_METHODS),
  params: Schema.optionalKey(Schema.Unknown),
  emittedAtMs: Schema.optionalKey(Schema.NullOr(Schema.Finite)),
})
const RequestLine = Schema.Struct({ id: RpcId, method: Schema.String, params: Schema.optionalKey(Schema.Unknown), item: Schema.optionalKey(Schema.Unknown) })
const ResolvedLine = Schema.Struct({
  method: Schema.Literal("serverRequest/resolved"),
  params: Schema.Struct({ requestId: Schema.optionalKey(Schema.NullOr(RpcId)) }),
})
const ModelLine = Schema.Struct({
  method: Schema.Literal(MODEL_METHOD),
  params: Schema.Struct({ threadId: Schema.optionalKey(Schema.NullOr(Schema.String)), model: Schema.String }),
})
const BoardToolsLine = Schema.Struct({
  method: Schema.Literal(BOARD_TOOLS_METHOD),
  params: Schema.Struct({ dynamic: Schema.optionalKey(Schema.NullOr(Schema.Boolean)) }),
})
const EchoLine = Schema.Struct({ type: Schema.Literal("user"), isReplay: Schema.Literal(true), uuid: Schema.optionalKey(Schema.NullOr(Schema.String)) })

export type CodexLine =
  | { readonly _tag: "Notification"; readonly method: KeptMethod; readonly params: unknown; readonly emittedAtMs: number | null }
  | { readonly _tag: "Request"; readonly request: CodexRequest }
  | { readonly _tag: "Resolved"; readonly requestId: string | number | null }
  | { readonly _tag: "Model"; readonly threadId: string | null; readonly model: string }
  | { readonly _tag: "BoardTools"; readonly dynamic: boolean | null }
  | { readonly _tag: "Echo"; readonly uuid: string | null }

export type LineProblem =
  | { readonly _tag: "NotJson" }
  | { readonly _tag: "Ignored"; readonly method: string }
  | { readonly _tag: "Unknown"; readonly method: string }
  | { readonly _tag: "Malformed"; readonly method: string; readonly issue: string }

const parseJson = Schema.decodeUnknownResult(Schema.fromJsonString(Schema.Unknown))
const decodeNotification = Schema.decodeUnknownResult(NotificationLine)
const decodeRequest = Schema.decodeUnknownResult(RequestLine)
const decodeResolved = Schema.decodeUnknownResult(ResolvedLine)
const decodeModel = Schema.decodeUnknownResult(ModelLine)
const decodeBoardTools = Schema.decodeUnknownResult(BoardToolsLine)
const decodeEcho = Schema.decodeUnknownResult(EchoLine)
const isKept = (method: string): method is KeptMethod => KEPT_METHODS.some((m) => m === method)
const malformed = (method: string, e: Schema.SchemaError): Result.Result<CodexLine, LineProblem> => Result.fail({ _tag: "Malformed", method, issue: e.message })

export const decodeValue = (value: unknown): Result.Result<CodexLine, LineProblem> => {
  if (!Predicate.isObject(value) || Array.isArray(value)) return Result.fail({ _tag: "NotJson" })
  const method = value["method"]
  if (typeof method !== "string") {
    if (value["type"] === "user" && value["isReplay"] === true) {
      const echo = decodeEcho(value)
      return Result.isFailure(echo) ? malformed("user", echo.failure) : Result.succeed({ _tag: "Echo", uuid: echo.success.uuid ?? null })
    }
    return typeof value["type"] === "string" ? Result.fail({ _tag: "Unknown", method: value["type"] }) : Result.fail({ _tag: "Ignored", method: "" })
  }
  if ("id" in value) {
    const r = decodeRequest(value)
    if (Result.isFailure(r)) return malformed(method, r.failure)
    const { id, params, item } = r.success
    return Result.succeed({ _tag: "Request", request: { id, method, params: params ?? null, ...(item === undefined ? {} : { item }) } })
  }
  if (method === "serverRequest/resolved") {
    const r = decodeResolved(value)
    return Result.isFailure(r) ? malformed(method, r.failure) : Result.succeed({ _tag: "Resolved", requestId: r.success.params.requestId ?? null })
  }
  if (method === MODEL_METHOD) {
    const r = decodeModel(value)
    return Result.isFailure(r)
      ? malformed(method, r.failure)
      : Result.succeed({ _tag: "Model", threadId: r.success.params.threadId ?? null, model: r.success.params.model })
  }
  if (method === BOARD_TOOLS_METHOD) {
    const r = decodeBoardTools(value)
    return Result.isFailure(r) ? malformed(method, r.failure) : Result.succeed({ _tag: "BoardTools", dynamic: r.success.params.dynamic ?? null })
  }
  if (!isKept(method)) return Result.fail({ _tag: "Unknown", method })
  const n = decodeNotification(value)
  if (Result.isFailure(n)) return malformed(method, n.failure)
  return Result.succeed({ _tag: "Notification", method: n.success.method, params: n.success.params ?? null, emittedAtMs: n.success.emittedAtMs ?? null })
}

export const decodeLine = (line: string): Result.Result<CodexLine, LineProblem> => {
  const parsed = parseJson(line)
  return Result.isFailure(parsed) ? Result.fail({ _tag: "NotJson" }) : decodeValue(parsed.success)
}
