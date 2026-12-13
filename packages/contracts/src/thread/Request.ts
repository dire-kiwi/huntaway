import { Schema } from "effect"
import { OptKeyBool, OptKeyStr, StrArr } from "../schema.ts"
import { Timestamp } from "../time.ts"
import { ThreadMetadata, ToolKind } from "./Item.ts"
import { ThreadPermissionMode } from "./Thread.ts"

export const RequestResolution = Schema.Struct({
  outcome: Schema.Literals(["allow", "deny", "answer", "cancel"]),
  always: OptKeyBool,
  message: OptKeyStr,
  permission_mode: Schema.optionalKey(ThreadPermissionMode),
  answers: Schema.optionalKey(Schema.Record(Schema.String, StrArr)),
})
export type RequestResolution = typeof RequestResolution.Type

const requestBase = {
  id: Schema.String,
  tool_call_id: OptKeyStr,
  parent_id: OptKeyStr,
  resolution: Schema.optionalKey(RequestResolution),
  created_at: Schema.optionalKey(Timestamp),
  metadata: Schema.optionalKey(ThreadMetadata),
}

export const PermissionRequest = Schema.Struct({
  ...requestBase,
  type: Schema.Literal("permission"),
  name: Schema.String,
  kind: ToolKind,
  server: OptKeyStr,
  input: Schema.Unknown,
  title: OptKeyStr,
})
export type PermissionRequest = typeof PermissionRequest.Type

export const QuestionOption = Schema.Struct({ label: Schema.String, description: OptKeyStr })
export type QuestionOption = typeof QuestionOption.Type

export const Question = Schema.Struct({
  id: Schema.String,
  question: Schema.String,
  header: OptKeyStr,
  options: Schema.optionalKey(Schema.Array(QuestionOption)),
  multi_select: OptKeyBool,
  allow_other: OptKeyBool,
  secret: OptKeyBool,
})
export type Question = typeof Question.Type

export const QuestionRequest = Schema.Struct({ ...requestBase, type: Schema.Literal("question"), questions: Schema.NonEmptyArray(Question) })
export type QuestionRequest = typeof QuestionRequest.Type

export const ThreadRequest = Schema.Union([
  PermissionRequest,
  QuestionRequest,
  Schema.Struct({ ...requestBase, type: Schema.Literal("plan"), plan: Schema.String }),
])
export type ThreadRequest = typeof ThreadRequest.Type
