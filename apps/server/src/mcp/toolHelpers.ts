import { Option, Schema } from "effect"
import { Tool } from "effect/ai"
import { ApprovalKind, ForPlanning, ForReviewers, LearningOnly, Rerunnable, ReviewersOnly } from "./tool.ts"
import type { LocalCaller } from "./tool.ts"

const PrettyJson = Schema.fromJsonString(Schema.Unknown, { space: 2 })
export const prettyJson = (value: unknown) => Option.getOrElse(Schema.encodeOption(PrettyJson)(value), () => "{}")

export const readonlyGuard = (caller: LocalCaller, tool: string, subject: string): string | null => {
  if (caller.task.kind === "review") return `${tool} isn't available to reviewers: they can only look at ${subject}.`
  if (caller.mode === "plan") {
    return `${tool} isn't available in plan mode: until the user approves your plan (present it with ExitPlanMode), you can only look at ${subject}.`
  }
  return null
}

export const McpContent = Schema.Struct({
  content: Schema.Array(Schema.Unknown),
  isError: Schema.optional(Schema.Boolean),
})
export type McpContent = typeof McpContent.Type

export const textContent = (text: string, isError?: boolean): McpContent =>
  isError === true ? { content: [{ type: "text", text }], isError: true } : { content: [{ type: "text", text }] }

export const opt = Schema.optionalKey
export const ann = <S extends Schema.Top>(s: S, description: string) => s.annotate({ description })
export const optAnn = <S extends Schema.Top>(s: S, description: string) => opt(s.annotate({ description }))
export const str = (description: string) => Schema.String.annotate({ description })
export const optStr = (description?: string) => opt(description === undefined ? Schema.String : Schema.String.annotate({ description }))
export const optBool = (description?: string) => opt(description === undefined ? Schema.Boolean : Schema.Boolean.annotate({ description }))
export const optInt = (description?: string) => opt(description === undefined ? Schema.Int : Schema.Int.annotate({ description }))
export const strArr = (description?: string) =>
  description === undefined ? Schema.Array(Schema.String) : Schema.Array(Schema.String).annotate({ description })
export const optStrArr = (description?: string) => opt(strArr(description))
export const optNullStr = (description?: string) =>
  opt(description === undefined ? Schema.NullOr(Schema.String) : Schema.NullOr(Schema.String).annotate({ description }))
export const okNote = Schema.Struct({ ok: Schema.Boolean, note: Schema.String })

export const contentTool = <const Name extends string, const Fields extends Schema.Struct.Fields>(
  name: Name,
  description: string,
  fields: Fields,
  opts?: { readonly readonly?: boolean; readonly rerunnable?: boolean },
) => {
  let t = Tool.make(name, { description, parameters: Schema.Struct(fields), success: McpContent })
  if (opts?.readonly) t = t.annotate(Tool.Readonly, true)
  if (opts?.rerunnable) t = t.annotate(Rerunnable, true)
  return t
}

export const lookTool = <const Name extends string, const Fields extends Schema.Struct.Fields>(name: Name, description: string, fields: Fields) =>
  contentTool(name, description, fields, { readonly: true, rerunnable: true })

export interface BoardDefFlags {
  readonly rerunnable?: boolean
  readonly reviewers?: boolean
  readonly planning?: boolean
  readonly reviewersOnly?: boolean
  readonly learningOnly?: boolean
  readonly approval?: "project" | "delete_task" | "automation"
}

export const READ_FLAGS: BoardDefFlags = { rerunnable: true, reviewers: true, planning: true }
export const PLAN_READ: BoardDefFlags = { rerunnable: true, planning: true }
export const LEARN_FLAGS: BoardDefFlags = { planning: true, learningOnly: true }

export const boardDefOf = <const Name extends string, const Fields extends Schema.Struct.Fields, Success extends Schema.Top>(
  name: Name,
  description: string,
  fields: Fields,
  success: Success,
  flags?: BoardDefFlags,
) => {
  let t = Tool.make(name, { description, parameters: Schema.Struct(fields), success })
  if (flags?.rerunnable) t = t.annotate(Rerunnable, true)
  if (flags?.reviewers) t = t.annotate(ForReviewers, true)
  if (flags?.planning) t = t.annotate(ForPlanning, true)
  if (flags?.reviewersOnly) t = t.annotate(ReviewersOnly, true)
  if (flags?.learningOnly) t = t.annotate(LearningOnly, true)
  if (flags?.approval) t = t.annotate(ApprovalKind, flags.approval)
  return t
}

export const boardDef = <const Name extends string, const Fields extends Schema.Struct.Fields>(
  name: Name,
  description: string,
  fields: Fields,
  flags?: BoardDefFlags,
) => boardDefOf(name, description, fields, Schema.Unknown, flags)
