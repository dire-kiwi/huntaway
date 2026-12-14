import { Context, Effect, Schema } from "effect"
import { Tool } from "effect/ai"
import type { CallId, PermissionMode, Profile, Task } from "@huntaway/contracts"
import { toJson } from "../platform/columns.ts"
import type { Run } from "../runs/Run.ts"

export const BuiltInServer = Schema.Literals(["huntaway", "gh", "desktop", "spaces", "browser", "settings"])
export type BuiltInServer = typeof BuiltInServer.Type
export const ServerName = Schema.String.check(Schema.isPattern(/^[a-z][a-z0-9_]{0,31}$/))
export type ServerName = typeof ServerName.Type
export const isBuiltInServer = Schema.is(BuiltInServer)
export const Blank = Schema.String.pipe(Schema.refine((s): s is "" => s === "", { expected: "an empty string", toJsonSchema: () => ({ maxLength: 0 }) }))
export const BOARD_SERVER: ServerName = "huntaway"
/** HE-164: the dedicated settings server, served to the profile's assistant only. */
export const SETTINGS_SERVER: ServerName = "settings"

const flag = (name: string) => Context.Reference<boolean>(`huntaway-server/mcp/tool/${name}`, { defaultValue: () => false })
export const Rerunnable = flag("Rerunnable")
export const ForReviewers = flag("ForReviewers")
export const ReviewersOnly = flag("ReviewersOnly")
export const LearningOnly = flag("LearningOnly")
export const AssistantOnly = flag("AssistantOnly")
export const ForPlanning = flag("ForPlanning")
export const ApprovalKind = Context.Reference<"project" | "delete_task" | "automation" | null>("huntaway-server/mcp/tool/ApprovalKind", {
  defaultValue: () => null,
})

export const CONTENT_MARK = "huntaway/content"
export const BoardContent = Schema.Struct({
  content: Schema.Array(Schema.Unknown),
  isError: Schema.optional(Schema.Boolean),
  _meta: Schema.Struct({ [CONTENT_MARK]: Schema.Literal(true) }),
})
export type BoardContent = typeof BoardContent.Type
export const boardContent = (content: { readonly content: ReadonlyArray<unknown>; readonly isError?: boolean | undefined }): BoardContent => ({
  ...content,
  _meta: { [CONTENT_MARK]: true },
})
export const annotation = <A>(tool: Tool.Any, key: Context.Reference<A>): A => Context.get(tool.annotations, key)

export interface CallerProfile {
  readonly id: Profile["id"] | null
  readonly name: string
}
export interface McpCaller {
  readonly call_id: CallId
  readonly server: ServerName
  readonly run: Run | null
  readonly task: Task | null
  readonly profile: CallerProfile
  readonly mode: PermissionMode
  readonly hops: number
  /** The caller's project has `unlimited_agent_messages` on (HE-173). */
  readonly unlimited_hops: boolean
}
export interface LocalCaller extends McpCaller {
  readonly run: Run
  readonly task: Task
}

export const isLocal = (caller: McpCaller): caller is LocalCaller => caller.run !== null && caller.task !== null

export const THREAD_TOOLS: ReadonlyArray<string> = [
  "permission_prompt",
  "request_user_input",
  "finish_work",
  "request_connection",
  "suggest_task_actions",
  "submit_review",
  "wait",
  "background_wait",
  "track_work",
  "untrack_work",
  "list_tracked_work",
  "html_preview",
  "html_render",
  "learning_get",
  "learning_set",
  "quiz_ask",
  "quiz_prepare",
  "quiz_hint",
  "quiz_mark",
  "learning_finish",
]

export const onlyOnItsHost = (tool: string) => `${tool} only works on the host the agent runs on`
export const ownThread = (caller: McpCaller, tool: string): Effect.Effect<LocalCaller, ToolError> =>
  isLocal(caller) ? Effect.succeed(caller) : Effect.fail(ToolError.other(onlyOnItsHost(tool)))

export class ToolError extends Schema.TaggedError<ToolError, { readonly brand: unique symbol }>()("ToolError", {
  message: Schema.String,
  notFound: Schema.Boolean,
}) {
  static readonly other = (message: string) => new ToolError({ message, notFound: false })
  static readonly notFound = (message: string) => new ToolError({ message, notFound: true })
}

export type ToolHandler<T extends Tool.Any> = (params: Tool.Parameters<T>, caller: McpCaller) => Effect.Effect<Tool.Success<T>, ToolError>
export type ToolHandlers<Tools extends Record<string, Tool.Any>> = { readonly [K in keyof Tools]: ToolHandler<Tools[K]> }
export type ToolResult =
  | { readonly _tag: "Ok"; readonly value: unknown }
  | { readonly _tag: "Err"; readonly message: string; readonly notFound?: boolean | undefined }

export const ToolResult = {
  ok: (value: unknown): ToolResult => ({ _tag: "Ok", value }),
  err: (message: string, notFound?: boolean): ToolResult => (notFound === true ? { _tag: "Err", message, notFound } : { _tag: "Err", message }),
}

export interface ListedTool {
  readonly name: string
  readonly description?: string
  readonly inputSchema: Readonly<Record<string, unknown>>
  readonly annotations?: Readonly<Record<string, unknown>>
}

const InputShape = Schema.Struct({
  properties: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
  required: Schema.optional(Schema.Array(Schema.String)),
})
const isObject = Schema.is(Schema.Record(Schema.String, Schema.Unknown))

export const inputSchema = (tool: Tool.Any): Readonly<Record<string, unknown>> => {
  const { not: _not, ...schema }: Record<string, unknown> = { ...Tool.getJsonSchema(tool) }
  schema["type"] = "object"
  schema["properties"] ??= {}
  return schema
}

export const listed = (tool: Tool.Any): ListedTool => {
  const description = Tool.getDescription(tool)
  return { name: tool.name, ...(description === undefined ? {} : { description }), inputSchema: inputSchema(tool) }
}

export interface ToolArguments {
  readonly names: ReadonlyArray<string>
  readonly required: ReadonlyArray<string>
}

export const toolArguments = (tool: Tool.Any): ToolArguments => {
  const shape = Schema.decodeOption(InputShape)(inputSchema(tool))
  return {
    names: Object.keys(shape._tag === "Some" ? (shape.value.properties ?? {}) : {}).toSorted(),
    required: shape._tag === "Some" ? (shape.value.required ?? []) : [],
  }
}

const HINT = "If you haven't loaded this tool's schema (e.g. with ToolSearch), load it first."

export const checkArgs = Effect.fnUntraced(function* (tool: string, shape: ToolArguments, args: unknown) {
  const names = shape.names.join(", ")
  const given = args ?? {}
  if (!isObject(given)) return yield* ToolError.other(`${tool}'s arguments must be an object`)
  const extra = Object.keys(given)
    .toSorted()
    .find((key) => !shape.names.includes(key) && key !== "host")
  if (extra !== undefined) return yield* ToolError.other(`${tool} has no argument ${yield* toJson(extra)}; its arguments are ${names}. ${HINT}`)
  for (const name of shape.required) {
    const value = given[name]
    if (value === undefined || value === null || value === "") return yield* ToolError.other(`${tool} needs ${name} (its arguments are ${names}). ${HINT}`)
  }
  return given
})
