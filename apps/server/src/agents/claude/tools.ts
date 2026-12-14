import type { FileChange, Question, QuestionOption, Timestamp, Todo, ToolCall, ToolKind, TurnResult } from "@huntaway/contracts"
import { Predicate, Result, Schema } from "effect"
import type { ItemMeta } from "../../threads/model.ts"

const APP_SERVER = "app"
export const RESULT_MAX_BYTES = 30_000

export const str = (value: unknown, name: string): string | undefined => {
  const field = Predicate.isObject(value) ? value[name] : undefined
  return typeof field === "string" && field !== "" ? field : undefined
}

export const uint = (value: unknown): number | undefined => (typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : undefined)

const encodeJson = Schema.encodeUnknownResult(Schema.fromJsonString(Schema.Unknown))
export const jsonText = (value: unknown): string => Result.getOrElse(encodeJson(value), () => "")

export const sameJson = (a: unknown, b: unknown): boolean => {
  if (a === b) return true
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((x, i) => sameJson(x, b[i]))
  if (!Predicate.isObject(a) || !Predicate.isObject(b)) return (a ?? null) === (b ?? null)
  const ka = Object.keys(a).filter((k) => a[k] !== undefined)
  const kb = Object.keys(b).filter((k) => b[k] !== undefined)
  return ka.length === kb.length && ka.every((k) => k in b && sameJson(a[k], b[k]))
}

const TOOL_KINDS: Readonly<Record<string, ToolKind>> = {
  Bash: "shell",
  BashOutput: "shell",
  Read: "read",
  NotebookRead: "read",
  Edit: "edit",
  MultiEdit: "edit",
  Write: "edit",
  NotebookEdit: "edit",
  ApplyPatch: "edit",
  Glob: "search",
  Grep: "search",
  WebFetch: "web",
  WebSearch: "web",
  Task: "subagent",
  Agent: "subagent",
  TodoWrite: "todo",
}

export const kindOf = (name: string): ToolKind => TOOL_KINDS[name] ?? "other"

export type ToolFields = Pick<ToolCall, "name" | "kind" | "input" | "server" | "command" | "path" | "query" | "url" | "title" | "changes" | "todos">

const todoStatus = (status: unknown): Todo["status"] => (status === "in_progress" || status === "completed" ? status : "pending")

const patchChanges = (changes: unknown): ReadonlyArray<FileChange> =>
  (Array.isArray(changes) ? changes : []).flatMap((c: unknown): ReadonlyArray<FileChange> => {
    const path = str(c, "path")
    if (path === undefined) return []
    const kind = Predicate.isObject(c) ? c["kind"] : undefined
    const diff = str(c, "diff")
    const to = str(c, "move_path")
    return [
      {
        path,
        op: kind === "add" ? "add" : kind === "delete" ? "delete" : "update",
        ...(diff === undefined ? {} : { diff }),
        ...(to === undefined ? {} : { move_to: to }),
      },
    ]
  })

const todos = (list: unknown): ReadonlyArray<Todo> =>
  (Array.isArray(list) ? list : []).map((x: unknown): Todo => {
    const content = Predicate.isObject(x) ? x["content"] : undefined
    const text = typeof content === "string" ? content : content === null || content === undefined ? "" : jsonText(content)
    return { text, status: todoStatus(Predicate.isObject(x) ? x["status"] : undefined) }
  })

export const toolFields = (name: string, rawInput: unknown): ToolFields => {
  const input = rawInput === null || rawInput === undefined ? {} : rawInput
  let tool = name
  let kind = kindOf(name)
  let server: string | undefined
  if (name.startsWith("mcp__")) {
    const rest = name.slice(5)
    const at = rest.indexOf("__")
    server = (at < 0 ? rest : rest.slice(0, at)) || undefined
    tool = at < 0 ? "" : rest.slice(at + 2)
    kind = server === APP_SERVER ? "app" : "mcp"
    if (server === APP_SERVER) server = undefined
  }
  const fields: { -readonly [K in keyof ToolFields]: ToolFields[K] } = { name: tool, kind, input }
  if (server !== undefined) fields.server = server
  const set = (key: "command" | "path" | "query" | "url" | "title", value: string | undefined) => {
    if (value !== undefined) fields[key] = value
  }
  if (kind === "shell") set("command", Predicate.isObject(input) && typeof input["command"] === "string" ? input["command"] : undefined)
  else if (kind === "read") set("path", str(input, "file_path"))
  else if (kind === "search") {
    set("query", str(input, "pattern"))
    set("path", str(input, "path"))
  } else if (kind === "web") {
    set("url", str(input, "url"))
    set("query", str(input, "query"))
  } else if (kind === "subagent") set("title", str(input, "description"))
  else if (kind === "edit" && name === "ApplyPatch") fields.changes = patchChanges(Predicate.isObject(input) ? input["changes"] : undefined)
  else if (kind === "edit") {
    const path = str(input, "file_path") ?? str(input, "notebook_path")
    if (path !== undefined) fields.changes = [{ path, op: "update" }]
  } else if (kind === "todo") fields.todos = todos(Predicate.isObject(input) ? input["todos"] : undefined)
  return fields
}

export const toolTitle = (fields: ToolFields): string =>
  fields.command || fields.path || (fields.changes?.length ? fields.changes.map((c) => c.path).join(", ") : fields.name)

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const truncate = (text: string, max: number): string => {
  const bytes = encoder.encode(text)
  if (bytes.length <= max) return text
  let end = max
  while (end > 0 && ((bytes[end] ?? 0) & 0xc0) === 0x80) end--
  return `${decoder.decode(bytes.subarray(0, end))}\n… [truncated ${bytes.length - end} bytes]`
}

export const resultText = (content: unknown): string => {
  if (typeof content === "string") return truncate(content, RESULT_MAX_BYTES)
  if (Array.isArray(content)) {
    return content
      .flatMap((part: unknown): ReadonlyArray<string> => {
        if (!Predicate.isObject(part)) return []
        const text = part["text"]
        if (typeof text === "string" && encoder.encode(text).length > RESULT_MAX_BYTES) return [truncate(text, RESULT_MAX_BYTES)]
        if (part["type"] === "text") return [typeof text === "string" ? text : ""]
        if (part["type"] === "image") return ["[image]"]
        if (part["type"] === "tool_reference" && typeof part["tool_name"] === "string") return [part["tool_name"]]
        return []
      })
      .join("\n")
  }
  return content === null || content === undefined ? "" : jsonText(content)
}

export const isTruncated = (text: string): boolean => text.length > RESULT_MAX_BYTES && text.includes("\n… [truncated ")

export const question = (q: unknown, id: string, allowOther = false): Question => {
  const text = Predicate.isObject(q) && typeof q["question"] === "string" ? q["question"] : ""
  const header = str(q, "header")
  const options = (Predicate.isObject(q) && Array.isArray(q["options"]) ? q["options"] : []).flatMap((o: unknown): ReadonlyArray<QuestionOption> => {
    const label = typeof o === "string" ? o : Predicate.isObject(o) && typeof o["label"] === "string" ? o["label"] : undefined
    if (label === undefined) return []
    const description = str(o, "description")
    return [description === undefined ? { label } : { label, description }]
  })
  const flag = (...names: ReadonlyArray<string>) => Predicate.isObject(q) && names.some((n) => q[n] === true)
  return {
    id,
    question: text,
    ...(header === undefined ? {} : { header }),
    ...(options.length > 0 ? { options } : {}),
    ...(flag("multi_select", "multiSelect") ? { multi_select: true } : {}),
    ...(allowOther || flag("allow_other", "isOther") ? { allow_other: true } : {}),
    ...(flag("isSecret", "secret") ? { secret: true } : {}),
  }
}

export const makeTurnResult = (args: {
  readonly id: string
  readonly at: Timestamp
  readonly ok: boolean
  readonly interrupted: boolean
  readonly text: string | undefined
  readonly fallbackError: string
  readonly durationMs: number | undefined
  readonly compact: boolean
  readonly metadata: Readonly<Record<string, unknown>>
}): { readonly item: TurnResult; readonly meta: ItemMeta } => ({
  item: {
    id: args.id,
    type: "turn_result",
    ok: args.ok,
    created_at: args.at,
    ...(args.interrupted ? { interrupted: true } : {}),
    ...(!args.ok && (args.text !== undefined || !args.interrupted) ? { error: args.text ?? args.fallbackError } : {}),
    ...(args.durationMs === undefined ? {} : { duration_ms: args.durationMs }),
    metadata: args.metadata,
  },
  meta: { ...(args.text === undefined ? {} : { result_text: args.text }), ...(args.compact ? { compact: true } : {}) },
})
