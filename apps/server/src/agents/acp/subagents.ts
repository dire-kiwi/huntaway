import { Option, Predicate, Schema } from "effect"
import { jsonText } from "../claude/tools.ts"

// Antigravity's `invoke_subagent` tool calls and `transcript.jsonl` files as Codex-shaped subagent notifications
// (HE-170). Pure functions: parsing `invoke_subagent` inputs and `Created the following subagent:` results, locating
// Antigravity's `brain/<id>/.system_generated/logs/transcript.jsonl`, emitting Codex subagent lifecycle lines
// (`thread/started`, `subAgentActivity`, `collabAgentToolCall`, `thread/closed`), and translating a subagent's
// `transcript.jsonl` steps into child-thread Codex items (`reasoning`, `agentMessage`, `commandExecution`,
// `mcpToolCall`, `dynamicToolCall`, and nested subagents).

/** A Codex-shaped notification line to write as JSON. */
export type SubagentLine = Readonly<Record<string, unknown>>

/** Antigravity's subagent and step-list tool names. */
export const INVOKE_SUBAGENT = "invoke_subagent"
export const SEND_MESSAGE = "send_message"
export const MANAGE_SUBAGENTS = "manage_subagents"
export const UPDATE_STEPS = "update_steps"

/** One step of Codex's `turn/plan/updated` notification. */
export interface PlanStep {
  readonly step: string
  readonly status: "pending" | "inProgress" | "completed"
}

/** Antigravity `update_steps` and ACP `plan` statuses as Codex `turn/plan/updated` statuses (`done` and `skipped` are completed so they don't hold a task open). */
export const PLAN_STATUS: Readonly<Record<string, PlanStep["status"]>> = {
  pending: "pending",
  in_progress: "inProgress",
  inProgress: "inProgress",
  completed: "completed",
  done: "completed",
  skipped: "completed",
}

/** Parse Antigravity's `update_steps` input (`{ steps: [{ title, status }] }`) into Codex `turn/plan/updated` steps; null if `steps` is absent. */
export const parseUpdateSteps = (raw: unknown): ReadonlyArray<PlanStep> | null => {
  if (!isRecord(raw) || !Array.isArray(raw["steps"])) return null
  return raw["steps"].map((e): PlanStep => {
    const status = firstStr(e, ["status"])
    return {
      step: firstStr(e, ["title", "content", "step"]) ?? "",
      status: status !== null ? (PLAN_STATUS[status] ?? "pending") : "pending",
    }
  })
}

/** What `invoke_subagent` was asked to start. */
export interface SubagentLaunchInput {
  readonly role: string | null
  readonly typeName: string | null
  readonly prompt: string | null
  readonly model: string | null
  readonly workspace: string | null
}

/** A subagent created by Antigravity, parsed from `invoke_subagent`'s output or `transcript.jsonl`. */
export interface CreatedSubagent {
  readonly conversationId: string
  readonly logPath: string | null
}

const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)
const decodeJson = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))

const strOf = (v: unknown): string | null => (typeof v === "string" && v.trim() !== "" ? v.trim() : null)
const rawStr = (v: unknown): string | null => (typeof v === "string" && v !== "" ? v : null)

const firstStr = (v: unknown, keys: ReadonlyArray<string>): string | null => {
  if (!isRecord(v)) return null
  for (const k of keys) {
    const s = strOf(v[k])
    if (s !== null) return s
  }
  return null
}

const firstRawStr = (v: unknown, keys: ReadonlyArray<string>): string | null => {
  if (!isRecord(v)) return null
  for (const k of keys) {
    const s = rawStr(v[k])
    if (s !== null) return s
  }
  return null
}

/** `invoke_subagent`'s arguments: its role (title), type, prompt, model (omitting `inherit`) and workspace mode. */
export const parseSubagentInput = (raw: unknown): SubagentLaunchInput => {
  const model = firstStr(raw, ["Model", "model"])
  return {
    role: firstStr(raw, ["Role", "role"]),
    typeName: firstStr(raw, ["TypeName", "typeName", "type_name"]),
    prompt: firstRawStr(raw, ["Prompt", "prompt"]),
    model: model !== null && model.toLowerCase() !== "inherit" ? model : null,
    workspace: firstStr(raw, ["Workspace", "workspace"]),
  }
}

/** A `file://` URI as a local filesystem path; null for any other string. */
export const fileUriToPath = (uri: string): string | null => {
  if (!uri.startsWith("file://")) return null
  const rest = uri.slice(7)
  const path = rest.startsWith("localhost/") ? rest.slice(9) : rest
  if (!path.startsWith("/")) return null
  try {
    return decodeURIComponent(path)
  } catch {
    return path
  }
}

const CreatedPayload = Schema.Struct({
  conversationId: Schema.optionalKey(Schema.String),
  conversation_id: Schema.optionalKey(Schema.String),
  logAbsoluteUri: Schema.optionalKey(Schema.NullOr(Schema.String)),
  log_absolute_uri: Schema.optionalKey(Schema.NullOr(Schema.String)),
  logUri: Schema.optionalKey(Schema.NullOr(Schema.String)),
  log_uri: Schema.optionalKey(Schema.NullOr(Schema.String)),
})
const decodeCreated = Schema.decodeUnknownOption(CreatedPayload)

const createdFromValue = (v: unknown): CreatedSubagent | null => {
  const parsed = Option.getOrUndefined(decodeCreated(v))
  if (parsed === undefined) return null
  const id = strOf(parsed.conversationId ?? parsed.conversation_id)
  if (id === null) return null
  const uri = strOf(parsed.logAbsoluteUri ?? parsed.log_absolute_uri ?? parsed.logUri ?? parsed.log_uri)
  const logPath = uri === null ? null : (fileUriToPath(uri) ?? (uri.startsWith("/") ? uri : null))
  return { conversationId: id, logPath }
}

/** Extract `{ conversationId, logPath }` from a JSON value or Antigravity's `Created the following subagent: { ... }` text. */
export const parseCreatedSubagent = (raw: unknown): CreatedSubagent | null => {
  if (isRecord(raw)) return createdFromValue(raw)
  if (typeof raw !== "string" || raw.trim() === "") return null
  const direct = Option.getOrUndefined(decodeJson(raw))
  if (direct !== undefined) {
    const found = createdFromValue(direct)
    if (found !== null) return found
  }
  const marker = raw.indexOf("{")
  if (marker < 0) return null
  let depth = 0
  let inString = false
  let escaped = false
  for (let i = marker; i < raw.length; i++) {
    const ch = raw[i]
    if (inString) {
      if (escaped) escaped = false
      else if (ch === "\\") escaped = true
      else if (ch === '"') inString = false
      continue
    }
    if (ch === '"') inString = true
    else if (ch === "{") depth++
    else if (ch === "}") {
      depth--
      if (depth === 0) {
        const obj = Option.getOrUndefined(decodeJson(raw.slice(marker, i + 1)))
        return obj === undefined ? null : createdFromValue(obj)
      }
    }
  }
  return null
}

/** Where Antigravity writes a conversation's transcripts, preferring `transcript_full.jsonl` over `transcript.jsonl`. */
export const transcriptPaths = (sessionId: string, homes: ReadonlyArray<string>): ReadonlyArray<string> => {
  if (!/^[A-Za-z0-9_-]+$/u.test(sessionId)) return []
  const dirs = [...new Set(homes.map((h) => h.trim().replace(/\/+$/u, "")).filter((h) => h !== ""))].flatMap((base) =>
    ["antigravity-cli", "antigravity-acp"].map((app) => `${base}/${app}/brain/${sessionId}/.system_generated/logs`),
  )
  return [...dirs.map((d) => `${d}/transcript_full.jsonl`), ...dirs.map((d) => `${d}/transcript.jsonl`)]
}

/** Sibling `transcript_full.jsonl` for a `transcript.jsonl` path (or the path itself if already full); null otherwise. */
export const fullTranscriptPath = (path: string): string | null => {
  if (path.endsWith("/transcript_full.jsonl") || path === "transcript_full.jsonl") return path
  if (path.endsWith("/transcript.jsonl")) return `${path.slice(0, -"/transcript.jsonl".length)}/transcript_full.jsonl`
  if (path === "transcript.jsonl") return "transcript_full.jsonl"
  return null
}

/** Whether `path` points to Antigravity's untruncated `transcript_full.jsonl` (whose `tool_calls[].args` are already decoded). */
export const isFullTranscript = (path: string): boolean => path.endsWith("/transcript_full.jsonl") || path === "transcript_full.jsonl"

/** Sibling transcript paths for `conversationId` derived from a parent transcript path, full first then compact. */
export const siblingTranscriptPaths = (parentTranscriptPath: string, conversationId: string): ReadonlyArray<string> => {
  if (!/^[A-Za-z0-9_-]+$/u.test(conversationId)) return []
  const idx = parentTranscriptPath.lastIndexOf("/brain/")
  if (idx < 0) return []
  const dir = `${parentTranscriptPath.slice(0, idx)}/brain/${conversationId}/.system_generated/logs`
  return [`${dir}/transcript_full.jsonl`, `${dir}/transcript.jsonl`]
}

/** Sibling compact transcript path for `conversationId`, derived from a parent transcript's path (`.../brain/<parent>/...`). */
export const siblingTranscriptPath = (parentTranscriptPath: string, conversationId: string): string | null =>
  siblingTranscriptPaths(parentTranscriptPath, conversationId)[1] ?? null

// ---------- Codex-shaped subagent lines ----------

const CODEX_SUBAGENT_STATE: Readonly<Record<"running" | "completed" | "failed" | "stopped", string>> = {
  running: "running",
  completed: "completed",
  failed: "errored",
  stopped: "shutdown",
}

/** Codex lines announcing a subagent thread started (with its title, type, prompt and optional model). */
export const subagentStartedLines = (args: {
  readonly parentThreadId: string
  readonly threadId: string
  readonly input: SubagentLaunchInput
  readonly itemId: string
}): ReadonlyArray<SubagentLine> => {
  const { parentThreadId, threadId, input, itemId } = args
  const lines: Array<SubagentLine> = [
    {
      method: "thread/started",
      params: {
        thread: {
          id: threadId,
          parentThreadId,
          ...(input.role === null ? {} : { title: input.role }),
          ...(input.typeName === null ? {} : { agentRole: input.typeName }),
          ...(input.prompt === null ? {} : { preview: input.prompt }),
        },
      },
    },
  ]
  if (input.model !== null) lines.push(subagentModelLine(parentThreadId, threadId, `${itemId}:model`, input.model))
  return lines
}

/** Updates a running subagent's resolved model without overwriting its title or prompt. */
export const subagentModelLine = (parentThreadId: string, threadId: string, itemId: string, model: string): SubagentLine => ({
  method: "item/completed",
  params: {
    threadId: parentThreadId,
    item: { type: "subAgentActivity", id: itemId, kind: "started", agentThreadId: threadId, model },
  },
})

/**
 * Updates a subagent's status and optional report without adding a tool call to the parent thread (`spawnAgent` with
 * empty `receiverThreadIds` only applies `agentsStates`, and `toolUse` ignores completed `spawnAgent` items).
 */
export const subagentStatusLine = (
  parentThreadId: string,
  threadId: string,
  itemId: string,
  status: "running" | "completed" | "failed" | "stopped",
  summary: string | null,
): SubagentLine => ({
  method: "item/completed",
  params: {
    threadId: parentThreadId,
    item: {
      type: "collabAgentToolCall",
      id: itemId,
      tool: "spawnAgent",
      status: "completed",
      senderThreadId: parentThreadId,
      receiverThreadIds: [],
      agentsStates: { [threadId]: { status: CODEX_SUBAGENT_STATE[status], message: summary } },
    },
  },
})

/** Marks a subagent thread stopped (e.g. killed via `manage_subagents`). */
export const subagentClosedLine = (threadId: string): SubagentLine => ({
  method: "thread/closed",
  params: { threadId },
})

/** A failed `invoke_subagent` call (shown as a failed `spawnAgent` call, creating no subagent). */
export const subagentFailedLine = (parentThreadId: string, itemId: string, input: SubagentLaunchInput): SubagentLine => ({
  method: "item/completed",
  params: {
    threadId: parentThreadId,
    item: {
      type: "collabAgentToolCall",
      id: itemId,
      tool: "spawnAgent",
      status: "failed",
      senderThreadId: parentThreadId,
      receiverThreadIds: [],
      prompt: input.prompt ?? "",
      model: input.model ?? "",
      agentsStates: {},
    },
  },
})

// ---------- Antigravity transcript.jsonl parsing ----------

const TranscriptToolCall = Schema.Struct({
  name: Schema.String,
  args: Schema.optionalKey(Schema.NullOr(Schema.Unknown)),
})

const TranscriptStep = Schema.Struct({
  step_index: Schema.Finite,
  source: Schema.optionalKey(Schema.NullOr(Schema.String)),
  type: Schema.String,
  status: Schema.optionalKey(Schema.NullOr(Schema.String)),
  model: Schema.optionalKey(Schema.NullOr(Schema.String)),
  thinking: Schema.optionalKey(Schema.NullOr(Schema.String)),
  content: Schema.optionalKey(Schema.NullOr(Schema.String)),
  exit_code: Schema.optionalKey(Schema.NullOr(Schema.Finite)),
  tool_calls: Schema.optionalKey(Schema.NullOr(Schema.Array(TranscriptToolCall))),
})
export type TranscriptStep = typeof TranscriptStep.Type

const decodeStep = Schema.decodeUnknownOption(Schema.fromJsonString(TranscriptStep))

/** Parse one JSONL line from Antigravity's `transcript.jsonl`; null for blank or unreadable lines. */
export const parseTranscriptLine = (line: string): TranscriptStep | null => (line.trim() === "" ? null : Option.getOrNull(decodeStep(line)))

const TRUNCATED_SUFFIX = /\n<truncated \d+ bytes>$/u

/**
 * Unescape a JSON-encoded string from compact `transcript.jsonl` that Antigravity cut off mid-string (e.g.
 * `"Line 1\\nLine 2\n<truncated 1178 bytes>`), preserving any trailing `<truncated N bytes>` marker.
 */
export const unescapeTruncatedJsonString = (raw: string): string => {
  if (!raw.startsWith('"')) return raw
  const match = TRUNCATED_SUFFIX.exec(raw)
  const suffix = match?.[0] ?? ""
  const body = raw.slice(1, match === null ? raw.length : match.index)
  let out = ""
  for (let i = 0; i < body.length; i++) {
    const ch = body[i]
    if (ch !== "\\") {
      if (ch === '"' && suffix === "" && i === body.length - 1) break
      out += ch
      continue
    }
    const next = body[i + 1]
    if (next === undefined) break
    switch (next) {
      case '"':
        out += '"'
        i++
        break
      case "\\":
        out += "\\"
        i++
        break
      case "/":
        out += "/"
        i++
        break
      case "b":
        out += "\b"
        i++
        break
      case "f":
        out += "\f"
        i++
        break
      case "n":
        out += "\n"
        i++
        break
      case "r":
        out += "\r"
        i++
        break
      case "t":
        out += "\t"
        i++
        break
      case "u": {
        const hex = body.slice(i + 2, i + 6)
        if (/^[0-9a-fA-F]{4}$/u.test(hex)) {
          out += String.fromCharCode(Number.parseInt(hex, 16))
          i += 5
        } else {
          // Cut off mid-\uXXXX escape at the truncation point.
          i = body.length
        }
        break
      }
      default:
        out += next
        i++
        break
    }
  }
  return out + suffix
}

/**
 * Decode `tool_calls[i].args`. In `transcript_full.jsonl` (`full === true`), values are already decoded JSON values
 * and strings must not be JSON-parsed. In compact `transcript.jsonl` (`full === false`), each value is a JSON-encoded
 * string (possibly truncated past ~2 KB with `\n<truncated N bytes>`).
 */
export const decodeTranscriptArgs = (raw: unknown, full = false): Readonly<Record<string, unknown>> => {
  if (!isRecord(raw)) return {}
  if (full) return raw
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(raw)) {
    if (typeof v === "string") {
      const parsed = Option.getOrUndefined(decodeJson(v))
      out[k] = parsed === undefined ? unescapeTruncatedJsonString(v) : parsed
    } else {
      out[k] = v
    }
  }
  return out
}

/** Prefix before Antigravity's `\n<truncated N bytes>` marker, or null if `text` is not truncated. */
export const truncatedPrefix = (text: string): string | null => {
  const match = TRUNCATED_SUFFIX.exec(text)
  return match === null ? null : text.slice(0, match.index)
}

/** Extract the background task id from a `RUNNING` `GENERIC` step (e.g. `Tool is running as a background task with task id: ...`). */
export const parseBackgroundTaskId = (content: string): string | null => {
  const m = /Tool is running as a background task with task id:\s*(\S+)/u.exec(content)
  return m?.[1]?.trim() || null
}

/** Strip Antigravity's `Created At:` / `Completed At:` header lines from a `GENERIC` tool result. */
export const stripStepHeader = (content: string): string =>
  content.replace(/^(?:Created At: [^\n]*\n)?(?:Completed At: [^\n]*\n)?/u, "").replace(/\r\n/gu, "\n")

/** Extract the shell output portion from a `run_command` `GENERIC` step. */
const commandOutput = (text: string): string => {
  const marker = "\nCommand output:\n"
  const idx = text.indexOf(marker)
  if (idx >= 0) return text.slice(idx + marker.length)
  return text.startsWith("Command output:\n") ? text.slice("Command output:\n".length) : text
}

/** A `[Message] ... sender=<id> ... content=<text>` delivered in a `SYSTEM_MESSAGE` step. */
export interface IncomingMessage {
  readonly sender: string
  readonly content: string
}

/** Parse a subagent reply delivered to a parent in a `SYSTEM_MESSAGE` step. */
export const parseIncomingMessage = (content: string): IncomingMessage | null => {
  const m = /\[Message\][^\n]*?\bsender=([^\s\n]+)(?:[^\n]*?\bcontent=([\s\S]*?))(?:\n<\/SYSTEM_MESSAGE>|$)/u.exec(content)
  if (m === null) return null
  const sender = m[1]?.trim() ?? ""
  if (sender === "") return null
  return { sender, content: (m[2] ?? "").trim() }
}

// ---------- Parent transcript state (discovers conversationId + replies) ----------

export interface ParentSpawn {
  readonly created: CreatedSubagent
  readonly input: SubagentLaunchInput
}

export interface ParentTranscriptState {
  readonly lastStep: number
  /** Pending tool calls from the latest `PLANNER_RESPONSE`, matched 1:1 to subsequent `GENERIC` steps. */
  readonly pending: ReadonlyArray<{ readonly name: string; readonly args: Readonly<Record<string, unknown>> }>
}

export const initialParentTranscriptState: ParentTranscriptState = { lastStep: -1, pending: [] }

/** Advance the parent conversation's transcript state by one step; returns newly created subagents and incoming messages. */
export const stepParentTranscript = (
  state: ParentTranscriptState,
  step: TranscriptStep,
  full = false,
): {
  readonly state: ParentTranscriptState
  readonly spawns: ReadonlyArray<ParentSpawn>
  readonly messages: ReadonlyArray<IncomingMessage>
} => {
  if (step.step_index <= state.lastStep) return { state, spawns: [], messages: [] }
  const nextBase: ParentTranscriptState = { ...state, lastStep: step.step_index }
  if (step.type === "PLANNER_RESPONSE") {
    const calls = (step.tool_calls ?? []).map((tc) => ({ name: tc.name, args: decodeTranscriptArgs(tc.args, full) }))
    return { state: { ...nextBase, pending: calls }, spawns: [], messages: [] }
  }
  if (step.type === "GENERIC") {
    const [head, ...rest] = state.pending
    const next: ParentTranscriptState = { ...nextBase, pending: rest }
    if (head?.name === INVOKE_SUBAGENT && typeof step.content === "string") {
      const created = parseCreatedSubagent(stripStepHeader(step.content))
      if (created !== null) return { state: next, spawns: [{ created, input: parseSubagentInput(head.args) }], messages: [] }
    }
    return { state: next, spawns: [], messages: [] }
  }
  if (step.type === "SYSTEM_MESSAGE" && typeof step.content === "string") {
    const msg = parseIncomingMessage(step.content)
    return { state: nextBase, spawns: [], messages: msg === null ? [] : [msg] }
  }
  return { state: nextBase, spawns: [], messages: [] }
}

// ---------- Subagent transcript state (turns steps into child-thread Codex lines) ----------

type PendingSubagentCall =
  | { readonly kind: "parent_reply" }
  | { readonly kind: "update_steps"; readonly plan: ReadonlyArray<PlanStep> | null }
  | { readonly kind: "invoke_subagent"; readonly input: SubagentLaunchInput; readonly step: number; readonly index: number }
  | {
      readonly kind: "tool"
      readonly itemId: string
      readonly itemType: "commandExecution" | "mcpToolCall" | "dynamicToolCall"
      readonly startedItem: Readonly<Record<string, unknown>>
      /** Daemon commands (`IsDaemon: true`) stay running intentionally and should not hold the subagent open. */
      readonly isDaemon: boolean
    }

export interface SubagentTranscriptState {
  readonly conversationId: string
  /** The Codex threadId emitted to Huntaway for this subagent (usually `conversationId`, or a fallback `<seed>:sub:<toolCallId>`). */
  readonly threadId: string
  readonly parentThreadId: string
  readonly parentConversationId: string
  readonly itemPrefix: string
  readonly lastStep: number
  readonly status: "running" | "completed" | "failed" | "stopped"
  readonly model: string | null
  readonly summary: string | null
  readonly pending: ReadonlyArray<PendingSubagentCall>
  /** Non-daemon background tasks (e.g. `run_command` / `schedule` returning `GENERIC` `RUNNING`) still awaited by this subagent. */
  readonly backgroundTasks: ReadonlySet<string>
  /** Nested child subagent conversationIds started by this subagent that haven't messaged back or been killed yet. */
  readonly activeChildren: ReadonlySet<string>
}

export const initialSubagentTranscriptState = (args: {
  readonly conversationId: string
  readonly threadId: string
  readonly parentThreadId: string
  readonly parentConversationId: string
  readonly itemPrefix: string
  readonly model: string | null
}): SubagentTranscriptState => ({
  ...args,
  lastStep: -1,
  status: "running",
  summary: null,
  pending: [],
  backgroundTasks: new Set(),
  activeChildren: new Set(),
})

const mapSubagentTool = (
  itemId: string,
  name: string,
  args: Readonly<Record<string, unknown>>,
): { readonly itemType: "commandExecution" | "mcpToolCall" | "dynamicToolCall"; readonly item: Readonly<Record<string, unknown>> } => {
  if (name === "run_command") {
    return {
      itemType: "commandExecution",
      item: {
        type: "commandExecution",
        id: itemId,
        status: "inProgress",
        command: firstStr(args, ["CommandLine", "command_line", "commandLine", "command"]) ?? "",
        cwd: firstStr(args, ["Cwd", "WorkingDirectory", "cwd"]),
      },
    }
  }
  if (name === "call_mcp_tool") {
    const server = firstStr(args, ["ServerName", "server"]) ?? "mcp"
    const tool = firstStr(args, ["ToolName", "tool"]) ?? "tool"
    const given = args["Arguments"]
    const toolArgs = isRecord(given) ? given : given === undefined || given === null ? {} : { input: given }
    return {
      itemType: "mcpToolCall",
      item: { type: "mcpToolCall", id: itemId, status: "inProgress", server, tool, arguments: toolArgs },
    }
  }
  if (name === "read_file" || name === "view_file") {
    const path = firstStr(args, ["Path", "AbsolutePath", "file_path", "path"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "Read",
        arguments: { ...args, ...(path ? { file_path: path } : {}) },
      },
    }
  }
  if (name === "edit_file" || name === "replace_file_content" || name === "multi_replace_file_content") {
    const path = firstStr(args, ["Path", "TargetFile", "file_path", "path"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "Edit",
        arguments: { ...args, ...(path ? { file_path: path } : {}) },
      },
    }
  }
  if (name === "write_file" || name === "write_to_file") {
    const path = firstStr(args, ["Path", "TargetFile", "file_path", "path"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "Write",
        arguments: { ...args, ...(path ? { file_path: path } : {}) },
      },
    }
  }
  if (name === "grep_search") {
    const pattern = firstStr(args, ["Query", "pattern"])
    const path = firstStr(args, ["SearchPath", "path"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "Grep",
        arguments: { ...args, ...(pattern ? { pattern } : {}), ...(path ? { path } : {}) },
      },
    }
  }
  if (name === "find_by_name") {
    const pattern = firstStr(args, ["Pattern", "pattern"])
    const path = firstStr(args, ["SearchDirectory", "path"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "Glob",
        arguments: { ...args, ...(pattern ? { pattern } : {}), ...(path ? { path } : {}) },
      },
    }
  }
  if (name === "search_web") {
    const query = firstStr(args, ["query", "Query"])
    return {
      itemType: "dynamicToolCall",
      item: {
        type: "dynamicToolCall",
        id: itemId,
        status: "inProgress",
        namespace: "",
        tool: "WebSearch",
        arguments: { ...args, ...(query ? { query } : {}) },
      },
    }
  }
  return {
    itemType: "dynamicToolCall",
    item: { type: "dynamicToolCall", id: itemId, status: "inProgress", namespace: "acp", tool: name, arguments: args },
  }
}

const completeSubagentTool = (call: Extract<PendingSubagentCall, { readonly kind: "tool" }>, step: TranscriptStep): Readonly<Record<string, unknown>> => {
  const text = typeof step.content === "string" ? stripStepHeader(step.content) : ""
  const stepFailed = step.status === "ERROR" || step.status === "FAILED"
  if (call.itemType === "commandExecution") {
    const exitCode = typeof step.exit_code === "number" && Number.isInteger(step.exit_code) ? step.exit_code : null
    const failed = stepFailed || (exitCode !== null && exitCode !== 0)
    return { ...call.startedItem, status: failed ? "failed" : "completed", aggregatedOutput: commandOutput(text), exitCode }
  }
  if (call.itemType === "mcpToolCall") {
    return stepFailed
      ? { ...call.startedItem, status: "failed", result: null, error: { message: text !== "" ? text : "The call failed." } }
      : { ...call.startedItem, status: "completed", result: { content: [{ type: "text", text }] }, error: null }
  }
  return { ...call.startedItem, status: stepFailed ? "failed" : "completed", contentItems: [{ type: "inputText", text }], success: !stepFailed }
}

const childItemLine = (threadId: string, method: "item/started" | "item/completed", item: Readonly<Record<string, unknown>>): SubagentLine => ({
  method,
  params: { threadId, item },
})

/** Advance one subagent's transcript state by one step; returns Codex lines to emit, nested spawns, and killed child ids. */
export const stepSubagentTranscript = (
  state: SubagentTranscriptState,
  step: TranscriptStep,
  full = false,
): {
  readonly state: SubagentTranscriptState
  readonly lines: ReadonlyArray<SubagentLine>
  readonly spawned: ReadonlyArray<ParentSpawn>
  readonly killed: ReadonlyArray<string> | "all"
} => {
  if (step.step_index <= state.lastStep) return { state, lines: [], spawned: [], killed: [] }
  const lines: Array<SubagentLine> = []
  const spawned: Array<ParentSpawn> = []
  let killed: Array<string> | "all" = []
  let next: SubagentTranscriptState = { ...state, lastStep: step.step_index }
  const n = step.step_index

  if (step.type === "SYSTEM_MESSAGE") {
    const incoming = typeof step.content === "string" ? parseIncomingMessage(step.content) : null
    if (incoming !== null) {
      if (incoming.sender === "system" && incoming.content.includes("background tasks have been stopped")) {
        next = { ...next, backgroundTasks: new Set(), activeChildren: new Set() }
      } else {
        // A NotificationTimeoutSeconds ping says "is still running"; only clear the task once it finishes.
        const stillRunning = /\bis still running\b/iu.test(incoming.content)
        if (!stillRunning && next.backgroundTasks.has(incoming.sender)) {
          const tasks = new Set(next.backgroundTasks)
          tasks.delete(incoming.sender)
          next = { ...next, backgroundTasks: tasks }
        }
        if (next.activeChildren.has(incoming.sender)) {
          const children = new Set(next.activeChildren)
          children.delete(incoming.sender)
          next = { ...next, activeChildren: children }
        }
      }
    }
    // A new incoming message after this subagent had finished wakes it back up.
    if (n > 0 && next.status !== "running") {
      next = { ...next, status: "running", summary: null }
      lines.push(subagentStatusLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:resume:${n}`, "running", null))
    }
    return { state: next, lines, spawned, killed }
  }

  if (step.type === "PLANNER_RESPONSE") {
    // Complete any leftover calls from an earlier planner response so none stay dangling as running.
    for (const leftover of next.pending) {
      if (leftover.kind === "tool") {
        lines.push(
          childItemLine(next.threadId, "item/completed", completeSubagentTool(leftover, { step_index: n, type: "GENERIC", status: "DONE", content: "" })),
        )
      }
    }
    next = { ...next, pending: [] }

    const model = strOf(step.model)
    if (model !== null && model !== next.model && next.status === "running") {
      next = { ...next, model }
      lines.push(subagentModelLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:model:${n}`, model))
    }

    const thinking = rawStr(step.thinking)
    if (thinking !== null && thinking.trim() !== "") {
      lines.push(
        childItemLine(next.threadId, "item/completed", { type: "reasoning", id: `${next.itemPrefix}:think:${n}`, summary: [thinking.trim()], content: [] }),
      )
    }

    const calls = step.tool_calls ?? []
    const pending: Array<PendingSubagentCall> = []
    calls.forEach((tc, i) => {
      const args = decodeTranscriptArgs(tc.args, full)
      if (tc.name === SEND_MESSAGE && firstStr(args, ["Recipient", "recipient"]) === next.parentConversationId) {
        const message = firstRawStr(args, ["Message", "message"])
        if (message !== null && message.trim() !== "") {
          next = { ...next, summary: message }
          lines.push(childItemLine(next.threadId, "item/completed", { type: "agentMessage", id: `${next.itemPrefix}:reply:${n}:${i}`, text: message }))
        }
        pending.push({ kind: "parent_reply" })
        return
      }
      if (tc.name === INVOKE_SUBAGENT) {
        pending.push({ kind: "invoke_subagent", input: parseSubagentInput(args), step: n, index: i })
        return
      }
      if (tc.name === UPDATE_STEPS) {
        pending.push({ kind: "update_steps", plan: parseUpdateSteps(args) })
        return
      }
      if (tc.name === MANAGE_SUBAGENTS) {
        const action = firstStr(args, ["Action", "action"])
        if (action === "kill_all") {
          killed = "all"
          next = { ...next, activeChildren: new Set() }
        } else if (action === "kill" && Array.isArray(args["ConversationIds"])) {
          const children = new Set(next.activeChildren)
          for (const id of args["ConversationIds"]) {
            if (typeof id === "string" && id.trim() !== "") {
              const trimmed = id.trim()
              if (killed !== "all") killed.push(trimmed)
              children.delete(trimmed)
            }
          }
          next = { ...next, activeChildren: children }
        }
      }
      if (tc.name === "manage_task" && firstStr(args, ["Action", "action"]) === "kill") {
        const taskId = firstStr(args, ["TaskId", "taskId", "task_id"])
        if (taskId !== null && next.backgroundTasks.has(taskId)) {
          const tasks = new Set(next.backgroundTasks)
          tasks.delete(taskId)
          next = { ...next, backgroundTasks: tasks }
        }
      }
      const itemId = `${next.itemPrefix}:tool:${n}:${i}`
      const mapped = mapSubagentTool(itemId, tc.name, args)
      lines.push(childItemLine(next.threadId, "item/started", mapped.item))
      pending.push({ kind: "tool", itemId, itemType: mapped.itemType, startedItem: mapped.item, isDaemon: args["IsDaemon"] === true })
    })
    next = { ...next, pending }

    const waiting = next.backgroundTasks.size > 0 || next.activeChildren.size > 0
    const content = rawStr(step.content)
    if (content !== null && content.trim() !== "") {
      // Avoid duplicating a trailing message that repeats the report already emitted from `send_message`.
      const duplicateReport = calls.length === 0 && next.summary !== null && content.trim() === next.summary.trim()
      if (!duplicateReport) {
        lines.push(childItemLine(next.threadId, "item/completed", { type: "agentMessage", id: `${next.itemPrefix}:msg:${n}`, text: content }))
      }
      // Don't treat an idle waiting message ("Waiting for vp check to finish.") as the final report.
      if (calls.length === 0 && !waiting && next.summary === null) next = { ...next, summary: content }
    }

    const st = step.status ?? ""
    if (st === "ERROR" || st === "FAILED") {
      next = { ...next, status: "failed" }
      lines.push(subagentStatusLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:end:${n}`, "failed", next.summary))
    } else if (st === "CANCELED" || st === "CANCELLED") {
      next = { ...next, status: "stopped" }
      lines.push(subagentStatusLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:end:${n}`, "stopped", next.summary))
    } else if (st === "DONE" && calls.length === 0 && !waiting) {
      next = { ...next, status: "completed" }
      lines.push(subagentStatusLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:end:${n}`, "completed", next.summary))
    }
    return { state: next, lines, spawned, killed }
  }

  if (step.type === "GENERIC") {
    const [head, ...rest] = next.pending
    next = { ...next, pending: rest }
    if (head === undefined || head.kind === "parent_reply") return { state: next, lines, spawned, killed }
    if (head.kind === "update_steps") {
      if (head.plan !== null && step.status !== "ERROR" && step.status !== "FAILED") {
        lines.push({ method: "turn/plan/updated", params: { threadId: next.threadId, turnId: `${next.itemPrefix}:plan`, plan: head.plan } })
      }
      return { state: next, lines, spawned, killed }
    }
    if (head.kind === "invoke_subagent") {
      if (typeof step.content === "string") {
        const created = parseCreatedSubagent(stripStepHeader(step.content))
        if (created !== null) {
          const children = new Set(next.activeChildren)
          children.add(created.conversationId)
          next = { ...next, activeChildren: children }
          spawned.push({ created, input: head.input })
          return { state: next, lines, spawned, killed }
        }
      }
      return { state: next, lines, spawned, killed }
    }
    if (!head.isDaemon) {
      const bgId =
        typeof step.content === "string"
          ? (parseBackgroundTaskId(step.content) ?? (step.status === "RUNNING" ? `running:${n}` : null))
          : step.status === "RUNNING"
            ? `running:${n}`
            : null
      if (bgId !== null) {
        const tasks = new Set(next.backgroundTasks)
        tasks.add(bgId)
        next = { ...next, backgroundTasks: tasks }
      }
    }
    lines.push(childItemLine(next.threadId, "item/completed", completeSubagentTool(head, step)))
    return { state: next, lines, spawned, killed }
  }

  if (step.status === "ERROR" || step.status === "FAILED") {
    const summary = typeof step.content === "string" && step.content.trim() !== "" ? stripStepHeader(step.content) : next.summary
    next = { ...next, status: "failed", summary }
    lines.push(subagentStatusLine(next.parentThreadId, next.threadId, `${next.itemPrefix}:end:${n}`, "failed", summary))
  }
  return { state: next, lines, spawned, killed }
}

/** Encode a subagent's raw output as JSON text for diagnostics/fallbacks. */
export const formatSubagentValue = (value: unknown): string => (typeof value === "string" ? value : jsonText(value))
