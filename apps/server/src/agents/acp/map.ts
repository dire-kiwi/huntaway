import { BOARD_SERVER_NAMES, BOARD_TOOLS } from "@huntaway/shared"
import { Predicate } from "effect"
import { jsonText } from "../claude/tools.ts"
import { MODEL_METHOD, toolUse } from "../codex/items.ts"
import { unifiedDiff } from "./diff.ts"
import { blockText } from "./protocol.ts"
import type { PermissionOption, PermissionRequest, PromptUsage, SessionUpdate, ToolCallFields } from "./protocol.ts"
import {
  INVOKE_SUBAGENT,
  MANAGE_SUBAGENTS,
  PLAN_STATUS,
  SEND_MESSAGE,
  UPDATE_STEPS,
  parseCreatedSubagent,
  parseSubagentInput,
  parseUpdateSteps,
  subagentClosedLine,
  subagentFailedLine,
  subagentStartedLines,
  subagentStatusLine,
} from "./subagents.ts"
import type { SubagentLaunchInput } from "./subagents.ts"

// An ACP session's messages as a Codex run's output lines (the contract at the top of spec.ts), as a pure function of
// the mapping's state and one message: `(state, message) → (state, lines)`. The adapter (adapter/run.ts) writes the
// lines to the run's output, where the board reads them as it reads `codex-run`'s (`agents/codex/lines.ts`,
// `translate.ts`). Item ids start with the run's `seed`, so a resumed session's next run doesn't reuse the ids of the
// thread's items: `<seed>:msg:<n>` (an agent message), `<seed>:think:<n>` (reasoning), `<seed>:tool:<toolCallId>`.
//
// - Text chunks make one item each run of chunks: an `agentMessage` (with `item/agentMessage/delta`s, for the reply
//   being written) or a `reasoning` item, completed when another kind of update (a tool call, a plan, the other kind of
//   text) comes, or the turn ends.
// - A tool call is an item from its first `tool_call` (once it says enough: an `execute` call its command, an edit its
//   changes; or a permission is asked about it, or it's done) to the `tool_call_update` that says it's `completed` or
//   `failed`: a `commandExecution` (kind `execute`, or a command in Antigravity's `rawInput` keys), a `fileChange` (a
//   `diff` content, or kind `edit`/`delete`/`move`), an `mcpToolCall` (Antigravity's `call_mcp_tool`, whatever its kind,
//   or `_meta.is_mcp_tool_call`, or an `mcp__<server>__<tool>` title), else a `dynamicToolCall` in namespace `acp` named for its kind (or its title). A call
//   whose permission the board refused is `declined` (denied in the thread).
// - A plan (or Antigravity's `update_steps` tool call) is `turn/plan/updated`; a `usage_update` (the context's size)
//   and the prompt's `usage` (the turn's tokens) `thread/tokenUsage/updated`, whose `total` adds up the run's turns.
// - A permission request is one of Codex's requests (an id of the mapping's own), with its item as `item`.

/** A line of output (a Codex-shaped notification or request), to write as JSON. */
export type Line = Readonly<Record<string, unknown>>

/** Token counts as Codex's `thread/tokenUsage/updated` has them (`inputTokens` with the cached ones). */
export interface Tokens {
  readonly inputTokens: number
  readonly cachedInputTokens: number
  readonly outputTokens: number
  readonly reasoningOutputTokens: number
  readonly totalTokens: number
}

const zero: Tokens = { inputTokens: 0, cachedInputTokens: 0, outputTokens: 0, reasoningOutputTokens: 0, totalTokens: 0 }

type ItemType = "commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall"

/** A tool call of the turn: what the agent said of it so far, and how far the board has seen it. */
export interface Tool {
  readonly itemId: string
  readonly fields: ToolCallFields
  /** Fixed when its item starts. */
  readonly type: ItemType | null
  readonly started: boolean
  readonly done: boolean
  /** The board refused its permission: it ends `declined`. */
  readonly rejected: boolean
}

/** The text item being streamed. */
interface Text {
  readonly type: "agentMessage" | "reasoning"
  readonly id: string
  readonly text: string
}

/** A subagent launched via Antigravity's `invoke_subagent`, tracked across turns for status, resume and kill updates. */
export interface TrackedSubagent {
  readonly toolCallId: string
  /** The Codex thread id emitted to the board (its Antigravity `conversationId`, or `<seed>:sub:<toolCallId>`). */
  readonly threadId: string
  /** Its Antigravity `conversationId`, once known from `rawOutput` or `transcript.jsonl`. */
  readonly conversationId: string | null
  readonly input: SubagentLaunchInput
  /** Whether a live transcript watcher owns its completion updates. */
  readonly watched: boolean
  /** Whether an unwatched subagent has already been closed at a turn's end. */
  readonly settled: boolean
}

export interface AcpState {
  readonly seed: string
  /** The ACP session: the Codex thread. */
  readonly threadId: string
  /** The MCP server names given to the session, to split Antigravity's `mcp_<server>_<tool>` names. */
  readonly servers: ReadonlyArray<string>
  readonly turnId: string | null
  readonly turns: number
  /** Text items so far, for their ids. */
  readonly texts: number
  readonly text: Text | null
  /** The turn's tool calls, by ACP `toolCallId`. */
  readonly tools: ReadonlyMap<string, Tool>
  /** Subagents launched during this run, by their Codex `threadId`. */
  readonly subagents: ReadonlyMap<string, TrackedSubagent>
  /** The run's tokens so far. */
  readonly total: Tokens
  /** The context's latest size (`usage_update`). */
  readonly context: { readonly used: number; readonly size: number } | null
  /** Requests so far, for their ids. */
  readonly requests: number
}

export interface Step {
  readonly state: AcpState
  readonly lines: ReadonlyArray<Line>
}

export const initialState = (seed: string, threadId: string, servers: ReadonlyArray<string> = []): AcpState => ({
  seed,
  threadId,
  servers,
  turnId: null,
  turns: 0,
  texts: 0,
  text: null,
  tools: new Map(),
  subagents: new Map(),
  total: zero,
  context: null,
  requests: 0,
})

const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)
const str = (v: unknown, key: string): string | null => {
  const x = isRecord(v) ? v[key] : undefined
  return typeof x === "string" ? x : null
}
const firstStr = (v: unknown, keys: ReadonlyArray<string>): string | null => {
  for (const k of keys) {
    const s = str(v, k)
    if (s !== null && s.trim() !== "") return s
  }
  return null
}
const int = (v: unknown, keys: ReadonlyArray<string>): number | null => {
  for (const k of keys) {
    const x = isRecord(v) ? v[k] : undefined
    if (typeof x === "number" && Number.isInteger(x)) return x
  }
  return null
}

// ---------- lines ----------

/** The session started (or was resumed): its id is the thread's. */
export const threadStarted = (state: AcpState): Line => ({ method: "thread/started", params: { thread: { id: state.threadId } } })

/** The model the session runs on, for the board's token counts. */
export const modelLine = (state: AcpState, model: string): Line => ({ method: MODEL_METHOD, params: { threadId: state.threadId, model } })

/** A warning for the thread. */
export const warning = (message: string): Line => ({ method: "warning", params: { message } })

const params = (state: AcpState, rest: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> => ({
  threadId: state.threadId,
  ...(state.turnId === null ? {} : { turnId: state.turnId }),
  ...rest,
})
const itemLine = (state: AcpState, method: "item/started" | "item/completed", item: unknown): Line => ({ method, params: params(state, { item }) })

// ---------- text ----------

const textItem = (t: Text, done: boolean): Line =>
  t.type === "agentMessage"
    ? { type: "agentMessage", id: t.id, text: done ? t.text : "" }
    : { type: "reasoning", id: t.id, summary: done && t.text !== "" ? [t.text] : [], content: [] }

/** The text item being streamed, completed. */
const closeText = (state: AcpState): Step =>
  state.text === null ? { state, lines: [] } : { state: { ...state, text: null }, lines: [itemLine(state, "item/completed", textItem(state.text, true))] }

const chunk = (state: AcpState, type: Text["type"], text: string): Step => {
  if (text === "") return { state, lines: [] }
  const closed = state.text !== null && state.text.type !== type ? closeText(state) : { state, lines: [] }
  let s = closed.state
  const lines: Array<Line> = [...closed.lines]
  if (s.text === null) {
    const n = s.texts + 1
    const t: Text = { type, id: `${s.seed}:${type === "agentMessage" ? "msg" : "think"}:${n}`, text: "" }
    s = { ...s, texts: n, text: t }
    lines.push(itemLine(s, "item/started", textItem(t, false)))
  }
  const open = s.text ?? { type, id: "", text: "" }
  s = { ...s, text: { ...open, text: open.text + text } }
  if (type === "agentMessage") lines.push({ method: "item/agentMessage/delta", params: params(s, { itemId: open.id, delta: text }) })
  return { state: s, lines }
}

// ---------- tool calls ----------

const COMMAND_KEYS = ["CommandLine", "command_line", "commandLine", "command", "cmd"]
const CWD_KEYS = ["Cwd", "WorkingDirectory", "working_dir", "workingDir", "cwd"]

const meta = (f: ToolCallFields): unknown => f._meta

/** The command an `execute` call runs: Antigravity's `rawInput` keys, else its title (without the backticks round it). */
const commandOf = (f: ToolCallFields, execute: boolean): string | null => {
  const raw = firstStr(f.rawInput, COMMAND_KEYS) ?? firstStr(f.rawOutput, ["commandLine", "command_line"])
  if (raw !== null) return raw.trim()
  if (!execute) return null
  const title = (f.title ?? "").trim().replace(/^`(.*)`$/su, "$1")
  return title === "" ? null : title
}

interface Change {
  readonly path: string
  readonly kind: { readonly type: "add" | "delete" | "update" }
  readonly diff: string | null
}

const changesOf = (f: ToolCallFields): ReadonlyArray<Change> => {
  const diffs = (f.content ?? []).flatMap((c): ReadonlyArray<Change> => {
    if (!isRecord(c) || c["type"] !== "diff") return []
    const path = str(c, "path")
    if (path === null) return []
    const before = str(c, "oldText")
    const after = str(c, "newText") ?? ""
    const type = before === null ? "add" : f.kind === "delete" && after === "" ? "delete" : "update"
    return [{ path, kind: { type }, diff: unifiedDiff(before, after) }]
  })
  if (diffs.length > 0) return diffs
  return (f.locations ?? []).flatMap((l): ReadonlyArray<Change> => {
    const path = str(l, "path")
    return path === null ? [] : [{ path, kind: { type: f.kind === "delete" ? "delete" : "update" }, diff: null }]
  })
}

/** The board's own MCP server, which a call of one of its tools is on when the agent doesn't say. */
const BOARD = BOARD_SERVER_NAMES[0] ?? "huntaway"

/** An MCP server's tool call. */
interface Mcp {
  readonly server: string
  readonly tool: string
  readonly args: Readonly<Record<string, unknown>>
  /**
   * The agent named its server (`rawInput`, `_meta` or the title). A call of one of the board's tools on a server it
   * doesn't name is shown as the board's, but isn't allowed as the board's own without asking: a project's MCP server
   * can have a tool of the same name.
   */
  readonly named: boolean
}

const sanitizeServer = (name: string): string => name.replaceAll(/[^A-Za-z0-9_]/gu, "_")

/**
 * Split Antigravity's single-underscore `mcp_<server>_<tool>` name against the session's known MCP servers.
 * Validates `candidate` as a bare identifier first so free-text titles never match. Exact and sanitized server prefixes
 * are ranked together by longest prefix first; if more than one configured server matches the winning prefix (including
 * exact vs sanitized ties), `named` is false. When `fromName` is true (the call's explicit `name` field, not a title)
 * and no known server matches (e.g. a user's global MCP server), falls back to the first `_` with `named: false`.
 */
const singleUnderscoreMcp = (
  candidate: string,
  servers: ReadonlyArray<string>,
  raw: Readonly<Record<string, unknown>> | undefined,
  fromName: boolean,
): Mcp | null => {
  if (!/^mcp_[A-Za-z0-9_-]+$/u.test(candidate) || candidate.startsWith("mcp__")) return null
  const rest = candidate.slice(4)
  if (servers.length > 0) {
    const matches = servers
      .flatMap((server) => {
        if (server === "") return []
        const prefixes = [server]
        const san = sanitizeServer(server)
        if (san !== server && san !== "") prefixes.push(san)
        return prefixes.filter((p) => rest.startsWith(`${p}_`) && rest.length > p.length + 1).map((prefix) => ({ server, prefix }))
      })
      .toSorted((a, b) => b.prefix.length - a.prefix.length)
    const first = matches[0]
    if (first !== undefined) {
      const top = matches.filter((m) => m.prefix.length === first.prefix.length)
      const distinct = new Set(top.map((m) => m.server))
      return { server: first.server, tool: rest.slice(first.prefix.length + 1), args: raw ?? {}, named: distinct.size === 1 }
    }
  }
  if (!fromName) return null
  const split = /^([A-Za-z0-9-]+)_([A-Za-z0-9_-]+)$/u.exec(rest)
  if (split === null) return null
  const [server = "", tool = ""] = [split[1], split[2]]
  return { server, tool, args: raw ?? {}, named: false }
}

/**
 * Antigravity's own tool for calling an MCP tool it loads on demand, as it does all of a session's from 1.5.26. The call's
 * kind is `execute` and its title `MCP Tool <tool>`; the server, tool and arguments are in `rawInput`.
 */
const CALL_MCP_TOOL = "call_mcp_tool"
const callsMcpTool = (f: ToolCallFields): boolean => (f.name ?? "").trim() === CALL_MCP_TOOL

/** What a `call_mcp_tool` calls, once it says; `named` only for one of the session's servers, not a user's global one. */
const calledMcpTool = (f: ToolCallFields, servers: ReadonlyArray<string>): Mcp | null => {
  const server = firstStr(f.rawInput, ["ServerName"])
  const tool = firstStr(f.rawInput, ["ToolName"])
  if (server === null || tool === null) return null
  const given = isRecord(f.rawInput) ? f.rawInput["Arguments"] : undefined
  const args = isRecord(given) ? given : given === undefined || given === null ? {} : { input: given }
  return { server, tool, args, named: servers.includes(server) }
}

/**
 * An MCP server's tool call: its server, tool and arguments, if it is one. Antigravity calls them with `call_mcp_tool`
 * (1.5.26, `calledMcpTool`); one it was given up front, and every one in 1.5.25, it names
 * `mcp_<server>_<tool>` (with `title: "Run mcp_<server>_<tool>"` and the call's arguments directly in `rawInput`);
 * earlier/other agents mark them `_meta.is_mcp_tool_call` with `rawInput: {server, tool, arguments}` or title them
 * `mcp__<server>__<tool>`. A call of one of the board's tools on a server it doesn't name is the board's.
 */
const mcpOf = (f: ToolCallFields, servers: ReadonlyArray<string>): Mcp | null => {
  if (callsMcpTool(f)) return calledMcpTool(f, servers)
  const raw = isRecord(f.rawInput) ? f.rawInput : undefined
  const name = (f.name ?? "").trim()
  const title = (f.title ?? "")
    .trim()
    .replace(/^(?:Running|Run|Calling|Call)\s+/u, "")
    .replace(/\?$/u, "")
    .trim()
  // Only a bare `mcp__<server>__<tool>` names an MCP call: a title can be a command's text. It names the server only
  // when it splits one way (one `__` after `mcp__`): `mcp__huntaway__x__run` may be server `huntaway__x`'s `run`.
  for (const candidate of [name, title]) {
    if (candidate === "") continue
    const prefixed = /^mcp__([\w-]+?)__([\w-]+)$/u.exec(candidate)
    if (prefixed !== null) {
      const [server = "", tool = ""] = [prefixed[1], prefixed[2]]
      return { server, tool, args: raw ?? {}, named: !tool.includes("__") }
    }
  }
  // Antigravity's `mcp_<server>_<tool>` (single underscore): `name` first, else stripped `title` against known servers.
  const fromName = name === "" ? null : singleUnderscoreMcp(name, servers, raw, true)
  if (fromName !== null) return fromName
  const fromTitle = title === "" ? null : singleUnderscoreMcp(title, servers, raw, false)
  if (fromTitle !== null) return fromTitle
  const m = meta(f)
  if (!isRecord(m) || m["is_mcp_tool_call"] !== true) return null
  const rawServer = firstStr(raw, ["server", "server_name", "serverName"])
  const rawTool = firstStr(raw, ["tool", "tool_name", "toolName"])
  // Antigravity's wrapper: the call's own arguments are inside it.
  const wrapped = (rawServer !== null || rawTool !== null) && raw !== undefined
  const inner = wrapped ? raw["arguments"] : undefined
  const args = wrapped ? (isRecord(inner) ? inner : {}) : (raw ?? {})
  const split = /^([\w-]+)\s*[./:]\s*([\w-]+)$/u.exec(title)
  const bare = /^([A-Za-z0-9_]+)(?::\s*\{.*)?$/su.exec(title)?.[1]
  const tool = rawTool ?? firstStr(m, ["tool_name", "toolName", "tool"]) ?? split?.[2] ?? bare ?? (title === "" ? "tool" : title)
  const named = rawServer ?? firstStr(m, ["server_name", "serverName", "mcp_server", "server"]) ?? split?.[1] ?? null
  const server = named ?? (BOARD_TOOLS.includes(tool) ? BOARD : "mcp")
  return { server: server.trim(), tool: tool.trim(), args, named: named !== null }
}

/** `acp/requestPermission`'s fields for an MCP call: its `server` and `server_tool`, and `server_named`. */
const mcpFields = (mcp: Mcp | null) => (mcp === null ? { server_named: false } : { server: mcp.server, server_tool: mcp.tool, server_named: mcp.named })

/**
 * What a call is. `call_mcp_tool` by its name (the agent's own, not text the model wrote); else a command or an edit by its
 * kind (or content) first, whatever its title says.
 */
const typeOf = (f: ToolCallFields, servers: ReadonlyArray<string>): ItemType => {
  if (callsMcpTool(f)) return "mcpToolCall"
  if (f.kind === "execute") return "commandExecution"
  if ((f.content ?? []).some((c) => isRecord(c) && c["type"] === "diff") || ["edit", "delete", "move"].includes(f.kind ?? "")) return "fileChange"
  if (mcpOf(f, servers) !== null) return "mcpToolCall"
  if ((f.kind === undefined || f.kind === null) && commandOf(f, false) !== null) return "commandExecution"
  return "dynamicToolCall"
}

/** Whether a call says enough to be shown: a command its command, an edit its changes, a `call_mcp_tool` its tool. */
const ready = (f: ToolCallFields, type: ItemType): boolean => {
  if (type === "commandExecution") return commandOf(f, true) !== null
  if (type === "fileChange") return changesOf(f).length > 0
  return !callsMcpTool(f) || calledMcpTool(f, []) !== null
}

/** What a call's result says, as text: its text content, else Antigravity's output keys, else its raw output. */
const outputOf = (f: ToolCallFields): string => {
  const texts = (f.content ?? []).flatMap((c) => {
    if (!isRecord(c) || c["type"] !== "content") return []
    const t = blockText(c["content"])
    return t === "" ? [] : [t]
  })
  if (texts.length > 0) return texts.join("\n")
  const raw = f.rawOutput
  if (raw === undefined || raw === null) return ""
  if (typeof raw === "string") return raw
  const known = firstStr(raw, ["combinedOutput", "combined_output", "output", "stdout", "result", "text"])
  if (known !== null) return known
  return jsonText(raw)
}

const statusOf = (tool: Tool): string => {
  const s = tool.fields.status
  if (s === "completed") return "completed"
  if (s === "failed") return tool.rejected ? "declined" : "failed"
  return tool.rejected && tool.done ? "declined" : "inProgress"
}

const argumentsOf = (f: ToolCallFields): Readonly<Record<string, unknown>> => {
  const raw = f.rawInput
  const paths = (f.locations ?? []).flatMap((l) => {
    const p = str(l, "path")
    return p === null ? [] : [p]
  })
  return {
    ...(f.title === undefined || f.title === null ? {} : { title: f.title }),
    ...(isRecord(raw) ? raw : raw === undefined || raw === null ? {} : { input: raw }),
    ...(paths.length > 0 ? { paths } : {}),
  }
}

/** The Codex item a tool call is, as far as it has gone. */
const codexItem = (tool: Tool, servers: ReadonlyArray<string>): Readonly<Record<string, unknown>> => {
  const f = tool.fields
  const type = tool.type ?? typeOf(f, servers)
  const status = statusOf(tool)
  const finished = status !== "inProgress"
  const base = { id: tool.itemId, status }
  if (type === "commandExecution") {
    const exit = int(f.rawOutput, ["exitCode", "exit_code"])
    return {
      type,
      ...base,
      command: commandOf(f, true) ?? "",
      cwd: firstStr(f.rawInput, CWD_KEYS) ?? firstStr(f.rawOutput, ["workingDir", "working_dir"]),
      ...(finished ? { aggregatedOutput: outputOf(f), exitCode: exit } : {}),
    }
  }
  if (type === "fileChange") return { type, ...base, changes: changesOf(f) }
  if (type === "mcpToolCall") {
    const mcp = mcpOf(f, servers) ?? { server: "mcp", tool: "tool", args: {}, named: false }
    const text = outputOf(f)
    return {
      type,
      ...base,
      server: mcp.server,
      tool: mcp.tool,
      arguments: mcp.args,
      ...(finished
        ? status === "completed"
          ? { result: { content: [{ type: "text", text }] }, error: null }
          : { result: null, error: { message: text !== "" ? text : status === "declined" ? "The call was declined." : "The call failed." } }
        : {}),
    }
  }
  const kind = f.kind ?? "other"
  const name = kind !== "other" ? kind : (f.title ?? "").trim() || "other"
  return {
    type,
    ...base,
    namespace: "acp",
    tool: name,
    arguments: argumentsOf(f),
    ...(finished ? { contentItems: [{ type: "inputText", text: outputOf(f) }], success: status === "completed" } : {}),
  }
}

/** Fields of an update over what was known: those it gives replace the earlier. */
const merged = (was: ToolCallFields, next: ToolCallFields): ToolCallFields => {
  const out: Record<string, unknown> = { ...was }
  for (const [k, v] of Object.entries(next)) if (v !== undefined && v !== null) out[k] = v
  return { ...was, ...out, toolCallId: was.toolCallId }
}

/** Antigravity's questions share the permission method; their tool calls aren't tools. */
export const isQuestion = (toolCallId: string): boolean => toolCallId.startsWith("interaction_")

/** Antigravity's `invoke_subagent` tool call, mapped to a Codex subagent thread rather than a plain `dynamicToolCall`. */
export const isInvokeSubagent = (f: ToolCallFields): boolean => (f.name ?? "").trim() === INVOKE_SUBAGENT

/** Antigravity's `update_steps` tool call, mapped to `turn/plan/updated` (TodoWrite) rather than a plain `dynamicToolCall`. */
export const isUpdateSteps = (f: ToolCallFields): boolean => (f.name ?? "").trim() === UPDATE_STEPS

const isManageSubagents = (f: ToolCallFields): boolean => (f.name ?? "").trim() === MANAGE_SUBAGENTS
const isSendMessage = (f: ToolCallFields): boolean => (f.name ?? "").trim() === SEND_MESSAGE

/** Find a tracked subagent by its Antigravity `conversationId`, Codex `threadId`, or launching `toolCallId`. */
const findSubagent = (subagents: ReadonlyMap<string, TrackedSubagent>, id: string): TrackedSubagent | undefined => {
  const direct = subagents.get(id)
  if (direct !== undefined) return direct
  for (const s of subagents.values()) if (s.conversationId === id || s.toolCallId === id) return s
  return undefined
}

/** Mark a spawned subagent as watched by the live transcript tailer (and record its Antigravity `conversationId`). */
export const markSubagentWatched = (state: AcpState, toolCallId: string, conversationId: string): AcpState => {
  const found = findSubagent(state.subagents, toolCallId)
  if (found === undefined) return state
  return {
    ...state,
    subagents: new Map([...state.subagents, [found.threadId, { ...found, conversationId, watched: true }]]),
  }
}

/** Side effects of `manage_subagents` (`kill` / `kill_all`) and `send_message` on tracked subagents. */
const subagentControlLines = (state: AcpState, tool: Tool): ReadonlyArray<Line> => {
  const f = tool.fields
  if (f.status !== "completed" || !isRecord(f.rawInput)) return []
  if (isManageSubagents(f)) {
    const action = firstStr(f.rawInput, ["Action", "action"])
    if (action === "kill_all") {
      // Watched subagents are closed by the transcript watcher (`markKilled("all")`) so completed ones stay
      // completed and nested/resumed subagents are closed too.
      return [...state.subagents.values()].filter((sub) => !sub.watched).map((sub) => subagentClosedLine(sub.threadId))
    }
    if (action === "kill" && Array.isArray(f.rawInput["ConversationIds"])) {
      const out: Array<Line> = []
      for (const rawId of f.rawInput["ConversationIds"]) {
        if (typeof rawId !== "string") continue
        const sub = findSubagent(state.subagents, rawId)
        out.push(subagentClosedLine(sub?.threadId ?? rawId))
      }
      return out
    }
  }
  if (isSendMessage(f)) {
    const recipient = firstStr(f.rawInput, ["Recipient", "recipient"])
    if (recipient !== null) {
      const sub = findSubagent(state.subagents, recipient)
      if (sub !== undefined) return [subagentStatusLine(state.threadId, sub.threadId, `${tool.itemId}:resume`, "running", null)]
    }
  }
  return []
}

/** A tool call's fields taken in; its item started (if it says enough, or `force`) or completed as they say. */
const onTool = (state: AcpState, fields: ToolCallFields, force: boolean): Step => {
  if (isQuestion(fields.toolCallId)) return { state, lines: [] }
  const closed = closeText(state)
  let s = closed.state
  const lines: Array<Line> = [...closed.lines]
  const was = s.tools.get(fields.toolCallId)
  if (was?.done === true) return { state: s, lines }
  const f = was === undefined ? fields : merged(was.fields, fields)
  const finished = f.status === "completed" || f.status === "failed"
  let tool: Tool =
    was === undefined
      ? { itemId: `${s.seed}:tool:${fields.toolCallId}`, fields: f, type: null, started: false, done: false, rejected: false }
      : { ...was, fields: f }
  if (isInvokeSubagent(f)) {
    if (finished) {
      tool = { ...tool, type: "dynamicToolCall", done: true }
      const input = parseSubagentInput(f.rawInput)
      if (f.status === "failed" || tool.rejected) {
        lines.push(subagentFailedLine(s.threadId, tool.itemId, input))
      } else {
        const created = parseCreatedSubagent(f.rawOutput) ?? parseCreatedSubagent(outputOf(f))
        const threadId = created?.conversationId ?? `${s.seed}:sub:${fields.toolCallId}`
        lines.push(...subagentStartedLines({ parentThreadId: s.threadId, threadId, input, itemId: tool.itemId }))
        const tracked: TrackedSubagent = {
          toolCallId: fields.toolCallId,
          threadId,
          conversationId: created?.conversationId ?? null,
          input,
          watched: false,
          settled: false,
        }
        s = { ...s, subagents: new Map([...s.subagents, [threadId, tracked]]) }
      }
    }
    s = { ...s, tools: new Map([...s.tools, [fields.toolCallId, tool]]) }
    return { state: s, lines }
  }
  if (isUpdateSteps(f)) {
    if (finished) {
      tool = { ...tool, type: "dynamicToolCall", done: true }
      if (f.status === "completed" && !tool.rejected) {
        const plan = parseUpdateSteps(f.rawInput)
        if (plan !== null) lines.push({ method: "turn/plan/updated", params: params(s, { plan }) })
      }
    }
    s = { ...s, tools: new Map([...s.tools, [fields.toolCallId, tool]]) }
    return { state: s, lines }
  }
  if (!tool.started && (force || finished || ready(f, typeOf(f, s.servers)))) {
    tool = { ...tool, type: typeOf(f, s.servers), started: true }
    lines.push(itemLine(s, "item/started", codexItem(tool, s.servers)))
  }
  if (finished && tool.started) {
    tool = { ...tool, done: true }
    lines.push(itemLine(s, "item/completed", codexItem(tool, s.servers)))
    lines.push(...subagentControlLines(s, tool))
  }
  s = { ...s, tools: new Map([...s.tools, [fields.toolCallId, tool]]) }
  return { state: s, lines }
}

// ---------- the turn ----------

/** A turn starts (a `session/prompt` is sent). */
export const startTurn = (state: AcpState): Step => {
  // Text the agent sent after the last turn's end is completed before this one starts.
  const closed = closeText(state)
  const n = closed.state.turns + 1
  const s: AcpState = { ...closed.state, turns: n, turnId: `${state.seed}:turn:${n}`, tools: new Map(), text: null }
  return {
    state: s,
    lines: [...closed.lines, { method: "turn/started", params: { threadId: s.threadId, turn: { id: s.turnId, status: "inProgress", items: [] } } }],
  }
}

/** The text item being streamed, completed: when the adapter is done, for text the agent sent after its last turn ended. */
export const settle = (state: AcpState): Step => closeText(state)

const usageLine = (state: AcpState, last: Tokens): Line => ({
  method: "thread/tokenUsage/updated",
  params: params(state, { tokenUsage: { total: state.total, last, ...(state.context === null ? {} : { modelContextWindow: state.context.size }) } }),
})

/** One `session/update` of the session's. */
export const update = (state: AcpState, u: SessionUpdate): Step => {
  switch (u._tag) {
    case "AgentMessage":
      return chunk(state, "agentMessage", u.text)
    case "AgentThought":
      return chunk(state, "reasoning", u.text)
    case "ToolCall":
    case "ToolCallUpdate":
      return onTool(state, u.fields, false)
    case "Plan": {
      const closed = closeText(state)
      const plan = u.entries.map((e) => ({ step: str(e, "content") ?? "", status: PLAN_STATUS[str(e, "status") ?? ""] ?? "pending" }))
      return { state: closed.state, lines: [...closed.lines, { method: "turn/plan/updated", params: params(closed.state, { plan }) }] }
    }
    case "Usage": {
      // The context's size, for the context meter; no tokens of the run's (the prompt's usage counts those).
      const s: AcpState = { ...state, context: { used: u.used, size: u.size } }
      return { state: s, lines: [usageLine(s, { ...zero, totalTokens: u.used })] }
    }
    // Only a `session/load`'s history has the user's messages, and the adapter drops that.
    case "UserMessage":
    case "Other":
      break
  }
  return { state, lines: [] }
}

/** How a turn ended: the prompt's answer, or its failure (an error, or the agent gone). */
export type TurnEnd =
  | { readonly _tag: "Stopped"; readonly stopReason: string; readonly usage: PromptUsage | null }
  | { readonly _tag: "Failed"; readonly message: string }

const STOPPED: Readonly<Record<string, string>> = {
  max_tokens: "The agent stopped: it reached its token limit.",
  max_turn_requests: "The agent stopped: it reached its limit of requests in a turn.",
  refusal: "The agent refused to go on.",
}

/** A turn's tokens, as Codex counts them: its input with the cached tokens (ACP's agents differ on whether theirs are). */
export const turnTokens = (u: PromptUsage): Tokens => {
  const input = u.inputTokens ?? 0
  const cached = u.cachedReadTokens ?? 0
  const output = u.outputTokens ?? 0
  const total = u.totalTokens ?? input + cached + output
  // A total that has the cached tokens on top of the input's says the input hasn't them.
  const separate = total >= input + cached + output
  return {
    inputTokens: separate ? input + cached : input,
    cachedInputTokens: cached,
    outputTokens: output,
    reasoningOutputTokens: u.thoughtTokens ?? 0,
    totalTokens: total,
  }
}

const plus = (a: Tokens, b: Tokens): Tokens => ({
  inputTokens: a.inputTokens + b.inputTokens,
  cachedInputTokens: a.cachedInputTokens + b.cachedInputTokens,
  outputTokens: a.outputTokens + b.outputTokens,
  reasoningOutputTokens: a.reasoningOutputTokens + b.reasoningOutputTokens,
  totalTokens: a.totalTokens + b.totalTokens,
})

/** The turn ended: its text completed, its refused calls declined, its tokens, and `turn/completed`. */
export const endTurn = (state: AcpState, end: TurnEnd): Step => {
  if (state.turnId === null) return { state, lines: [] }
  const closed = closeText(state)
  let s = closed.state
  const lines: Array<Line> = [...closed.lines]
  for (const tool of s.tools.values()) {
    if (tool.rejected && !tool.done) {
      if (isInvokeSubagent(tool.fields)) lines.push(subagentFailedLine(s.threadId, tool.itemId, parseSubagentInput(tool.fields.rawInput)))
      else if (tool.started) lines.push(itemLine(s, "item/completed", codexItem({ ...tool, done: true }, s.servers)))
    }
  }
  const status = end._tag === "Failed" ? "failed" : end.stopReason === "end_turn" ? "completed" : end.stopReason === "cancelled" ? "interrupted" : "failed"
  // Any unwatched subagent (no live transcript watcher linked to it) settles when the turn ends so it doesn't stay spinning.
  const unwatchedEnd: "completed" | "failed" | "stopped" = status === "completed" ? "completed" : status === "interrupted" ? "stopped" : "failed"
  const settledSubagents = new Map(s.subagents)
  for (const sub of s.subagents.values()) {
    if (!sub.watched && !sub.settled) {
      lines.push(subagentStatusLine(s.threadId, sub.threadId, `${s.seed}:subend:${sub.toolCallId}:${s.turns}`, unwatchedEnd, null))
      settledSubagents.set(sub.threadId, { ...sub, settled: true })
    }
  }
  s = { ...s, subagents: settledSubagents }
  if (end._tag === "Stopped" && end.usage !== null) {
    const turn = turnTokens(end.usage)
    s = { ...s, total: plus(s.total, turn) }
    // The context's size is what the meter shows: the latest `usage_update`'s, else the turn's total.
    lines.push(usageLine(s, { ...turn, totalTokens: s.context?.used ?? turn.totalTokens }))
  }
  const message = end._tag === "Failed" ? end.message : (STOPPED[end.stopReason] ?? `The agent stopped (${end.stopReason}).`)
  lines.push({
    method: "turn/completed",
    params: { threadId: s.threadId, turn: { id: s.turnId, status, items: [], error: status === "failed" ? { message } : null } },
  })
  return { state: { ...s, turnId: null, tools: new Map() }, lines }
}

// ---------- permissions ----------

/** A permission request the board (or the adapter) is to answer: its id on the output, and what answering it needs. */
export interface Pending {
  readonly id: number
  /** The agent's JSON-RPC id for it. */
  readonly acpId: unknown
  readonly toolCallId: string
  readonly options: ReadonlyArray<PermissionOption>
  readonly question: boolean
}

/** The question id an Antigravity question is asked under. */
export const QUESTION_ID = "answer"

/** `session/request_permission`: the request line for the board (and the item it's about, started if it wasn't). */
export const askPermission = (state: AcpState, acpId: unknown, req: PermissionRequest): Step & { readonly pending: Pending } => {
  const id = state.requests + 1
  const call = req.toolCall
  const pending: Pending = { id, acpId, toolCallId: call.toolCallId, options: req.options, question: isQuestion(call.toolCallId) }
  if (pending.question) {
    const question = {
      id: QUESTION_ID,
      header: "Question",
      question: (call.title ?? "").trim() || "Choose an option.",
      isOther: false,
      isSecret: false,
      options: req.options.map((o) => ({ label: (o.name ?? "").trim() || o.optionId })),
    }
    const s = { ...state, requests: id }
    return {
      state: s,
      pending,
      lines: [{ id, method: "item/tool/requestUserInput", params: params(s, { itemId: `${s.seed}:q:${call.toolCallId}`, questions: [question] }) }],
    }
  }
  const step = onTool({ ...state, requests: id }, call, true)
  const tool = step.state.tools.get(call.toolCallId)
  if (tool === undefined) return { ...step, pending }
  if (isInvokeSubagent(tool.fields)) {
    const input = parseSubagentInput(tool.fields.rawInput)
    const raw = isRecord(tool.fields.rawInput) ? tool.fields.rawInput : {}
    const label = input.role ?? ((tool.fields.title ?? "").trim() || "Launch subagent")
    const line: Line = {
      id,
      method: "acp/requestPermission",
      params: params(step.state, {
        itemId: tool.itemId,
        tool: "mcp__acp__invoke_subagent",
        title: label,
        input: raw,
        server_named: false,
      }),
      item: { type: "dynamicToolCall", id: tool.itemId, status: "inProgress", namespace: "acp", tool: INVOKE_SUBAGENT, arguments: raw },
    }
    return { state: step.state, pending, lines: [...step.lines, line] }
  }
  if (isUpdateSteps(tool.fields)) {
    const raw = isRecord(tool.fields.rawInput) ? tool.fields.rawInput : {}
    const line: Line = {
      id,
      method: "acp/requestPermission",
      params: params(step.state, {
        itemId: tool.itemId,
        tool: "mcp__acp__update_steps",
        title: (tool.fields.title ?? "").trim() || "Update steps",
        input: raw,
        server_named: false,
      }),
      item: { type: "dynamicToolCall", id: tool.itemId, status: "inProgress", namespace: "acp", tool: UPDATE_STEPS, arguments: raw },
    }
    return { state: step.state, pending, lines: [...step.lines, line] }
  }
  const item = codexItem(tool, step.state.servers)
  const title = (tool.fields.title ?? "").trim()
  let line: Line
  switch (tool.type) {
    case "commandExecution": {
      const command = commandOf(tool.fields, true) ?? ""
      line = {
        id,
        method: "item/commandExecution/requestApproval",
        params: params(step.state, {
          itemId: tool.itemId,
          command,
          cwd: item["cwd"] ?? null,
          ...(title === "" || title === command || title === `\`${command}\`` ? {} : { reason: title }),
        }),
        item,
      }
      break
    }
    case "fileChange":
      line = {
        id,
        method: "item/fileChange/requestApproval",
        params: params(step.state, { itemId: tool.itemId, ...(title === "" ? {} : { reason: title }) }),
        item,
      }
      break
    case "mcpToolCall":
    case "dynamicToolCall":
    case null: {
      const use = toolUse(item)
      line = {
        id,
        method: "acp/requestPermission",
        params: params(step.state, {
          itemId: tool.itemId,
          tool: use?.[0] ?? "tool",
          title: title === "" ? (use?.[0] ?? "tool") : title,
          input: use?.[1] ?? {},
          // The MCP server and tool it calls, each on its own, and whether the agent itself named the server (the board
          // allows its own server's tools and its pre-approved inbuilt MCP tools at once).
          ...mcpFields(tool.type === "mcpToolCall" ? mcpOf(tool.fields, step.state.servers) : null),
        }),
        item,
      }
    }
  }
  return { state: step.state, pending, lines: [...step.lines, line] }
}

/** The agent's answer to a permission request: an option it offered, or cancelled. */
export type Outcome =
  | { readonly outcome: { readonly outcome: "selected"; readonly optionId: string } }
  | { readonly outcome: { readonly outcome: "cancelled" } }

export const cancelled: Outcome = { outcome: { outcome: "cancelled" } }

const pick = (options: ReadonlyArray<PermissionOption>, kinds: ReadonlyArray<string>): Outcome => {
  for (const k of kinds) {
    const o = options.find((x) => x.kind === k)
    if (o !== undefined) return { outcome: { outcome: "selected", optionId: o.optionId } }
  }
  return cancelled
}

/** A decision as the adapter takes it: from the board's answer, or its own (no board, a full-access mode). */
export type Decision = "allow" | "allowAlways" | "reject"

/** The option for a decision: `allow_once` (or `allow_always`), `reject_once` (or `reject_always`). */
export const outcomeFor = (pending: Pending, decision: Decision): Outcome =>
  decision === "reject"
    ? pick(pending.options, ["reject_once", "reject_always"])
    : decision === "allowAlways"
      ? pick(pending.options, ["allow_always", "allow_once"])
      : pick(pending.options, ["allow_once", "allow_always"])

/** The board's answer (a `codex_response`'s `result`, or its `error`) as the agent's outcome; a refusal marks the call declined. */
export const answerPermission = (
  state: AcpState,
  pending: Pending,
  answer: { readonly result?: unknown; readonly error?: unknown },
): { readonly state: AcpState; readonly outcome: Outcome } => {
  if (pending.question) {
    const answers = isRecord(answer.result) && isRecord(answer.result["answers"]) ? answer.result["answers"][QUESTION_ID] : undefined
    const list = isRecord(answers) && Array.isArray(answers["answers"]) ? answers["answers"] : []
    const chosen = list.find((a: unknown): a is string => typeof a === "string")
    const option = pending.options.find((o) => o.optionId === chosen) ?? pending.options.find((o) => ((o.name ?? "").trim() || o.optionId) === chosen)
    return { state, outcome: option === undefined ? cancelled : { outcome: { outcome: "selected", optionId: option.optionId } } }
  }
  const decision = str(answer.result, "decision")
  const d: Decision =
    answer.error === undefined && (decision === "accept" || decision === "acceptForSession") ? (decision === "accept" ? "allow" : "allowAlways") : "reject"
  return { state: d === "reject" ? rejected(state, pending.toolCallId) : state, outcome: outcomeFor(pending, d) }
}

/** The call's permission was refused: it ends declined. */
export const rejected = (state: AcpState, toolCallId: string): AcpState => {
  const tool = state.tools.get(toolCallId)
  return tool === undefined ? state : { ...state, tools: new Map([...state.tools, [toolCallId, { ...tool, rejected: true }]]) }
}

/** The board's request `pending` no longer needs answering (the turn was cancelled). */
export const resolvedLine = (state: AcpState, pending: Pending): Line => ({
  method: "serverRequest/resolved",
  params: { threadId: state.threadId, requestId: pending.id },
})
