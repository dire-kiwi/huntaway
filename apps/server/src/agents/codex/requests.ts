import { BOARD_SERVER_NAMES, BOARD_TOOLS } from "@huntaway/shared"
import { Effect } from "effect"
import { toJson } from "../../platform/columns.ts"
import { isRecord } from "../adapterSupport.ts"
import type { BoardManifest } from "../claude/launch.ts"
import { displayCommand, field, fileChanges, strField, toolPrefix } from "./items.ts"

export const CODEX_QUESTIONS = "request_user_input"
export const isBoardServer = (name: string): boolean => BOARD_SERVER_NAMES.includes(name)

export interface CodexAsk {
  readonly id: string | number
  readonly method: string
  readonly permissions?: unknown
}

export interface CodexRequest {
  readonly id: string | number
  readonly method: string
  readonly params: unknown
  readonly item?: unknown
}

export const requestId = (id: string | number): Effect.Effect<string> =>
  typeof id === "string" ? Effect.map(toJson(id), (j) => `codex:${j}`) : Effect.succeed(`codex:${id}`)

export type Classified =
  | { readonly _tag: "Prompt"; readonly tool_name: string; readonly input: unknown; readonly tool_use_id: string | null; readonly ask: CodexAsk }
  | { readonly _tag: "Tool"; readonly tool: string; readonly args: unknown }
  | { readonly _tag: "Answer"; readonly answer: CodexAnswer }

export type CodexAnswer = { readonly result: unknown } | { readonly error: { readonly code: number; readonly message: string } }

const unsupported = (method: string): CodexAnswer => ({ error: { code: -32601, message: `Method not supported by Huntaway: ${method}` } })

export const toolAnswer = (result: unknown): unknown => {
  const content = field(result, "content")
  const text = (Array.isArray(content) ? content : []).map((c: unknown) => strField(c, "text") ?? "").join("\n")
  return { contentItems: [{ type: "inputText", text }], success: field(result, "isError") !== true }
}

const noTool = (namespace: string | null, tool: string): CodexAnswer => ({
  result: toolAnswer({ content: [{ type: "text", text: `There's no tool ${namespace !== null ? `${namespace}.` : ""}${tool}.` }], isError: true }),
})

const elicitation = (r: CodexRequest, prompt: (tool: string, input: unknown) => Classified): Classified => {
  const p = r.params
  const props = field(field(p, "requestedSchema"), "properties")
  const fields = isRecord(props) ? Object.keys(props).length : 0
  const server = strField(p, "serverName") ?? "mcp"
  const message = strField(p, "message") ?? ""
  const m = /tool "([^"]*)"/.exec(message)
  const tool = m?.[1] ?? "elicitation"
  const params = field(field(p, "_meta"), "tool_params")
  const cmd = (strField(params, "command") ?? "").trim()
  if (field(p, "mode") === "url" || fields > 0) return { _tag: "Answer", answer: { result: { action: "decline" } } }
  if (isBoardServer(server) && tool === "wait" && (cmd !== "" || !isRecord(params))) {
    if (cmd !== "") {
      const reason = strField(params, "reason")
      return prompt("Bash", { command: cmd, description: `Run while waiting${reason === null ? "" : `: ${reason}`}` })
    }
    return prompt(`${toolPrefix(server)}__wait`, { message })
  }
  if (isBoardServer(server)) return { _tag: "Answer", answer: { result: { action: "accept", content: {} } } }
  return prompt(`${toolPrefix(server)}__${tool}`, isRecord(params) ? { message, arguments: params } : { message })
}

const ACP_TOOL_PREFIX = "mcp__acp__"
const ACP_TOOL_MAP: Readonly<Record<string, string>> = {
  read: "Read",
  edit: "Edit",
  delete: "Edit",
  move: "Edit",
  search: "Grep",
  fetch: "WebFetch",
  execute: "Bash",
  think: "Think",
  invoke_subagent: "Agent",
  update_steps: "TodoWrite",
}

export const acpTool = (tool: string): string => {
  const kind = tool.startsWith(ACP_TOOL_PREFIX) ? tool.slice(ACP_TOOL_PREFIX.length) : tool
  return ACP_TOOL_MAP[kind] ?? (kind === "" ? "tool" : tool)
}

export const classify = (r: CodexRequest): Classified => {
  const p = r.params
  const ask: CodexAsk = { id: r.id, method: r.method }
  const prompt = (tool_name: string, input: unknown, extra: Partial<CodexAsk> = {}): Classified => ({
    _tag: "Prompt",
    tool_name,
    input,
    tool_use_id: strField(p, "itemId"),
    ask: { ...ask, ...extra },
  })
  switch (r.method) {
    case "item/commandExecution/requestApproval": {
      const command = strField(p, "command")
      const reason = strField(p, "reason")
      return prompt("Bash", {
        command: command === null ? "" : displayCommand(command),
        cwd: field(p, "cwd"),
        ...(reason === null ? {} : { description: reason }),
      })
    }
    case "item/fileChange/requestApproval": {
      const reason = strField(p, "reason")
      const root = strField(p, "grantRoot")
      return prompt("ApplyPatch", {
        changes: fileChanges(r.item ?? null),
        ...(reason === null ? {} : { reason }),
        ...(root === null ? {} : { grant_root: root }),
      })
    }
    case "item/permissions/requestApproval":
      return prompt(
        "Permissions",
        { permissions: field(p, "permissions"), reason: field(p, "reason"), cwd: field(p, "cwd") },
        { permissions: field(p, "permissions") },
      )
    case "mcpServer/elicitation/request":
      return elicitation(r, prompt)
    case "item/tool/requestUserInput": {
      const asked = field(p, "questions")
      const questions = (Array.isArray(asked) ? asked : []).map((q: unknown) => {
        const options = field(q, "options")
        return {
          id: field(q, "id"),
          header: field(q, "header"),
          question: field(q, "question"),
          multiSelect: false,
          options: Array.isArray(options) ? options : [],
          isOther: field(q, "isOther"),
          isSecret: field(q, "isSecret"),
        }
      })
      return prompt(CODEX_QUESTIONS, { questions })
    }
    case "acp/requestPermission": {
      const tool = acpTool(strField(p, "tool") ?? "")
      const server = strField(p, "server")
      const serverTool = strField(p, "server_tool")
      if (server !== null && isBoardServer(server) && serverTool !== null && BOARD_TOOLS.includes(serverTool) && field(p, "server_named") === true)
        return { _tag: "Answer", answer: { result: { decision: "accept" } } }
      const title = strField(p, "title")
      const given = field(p, "input")
      const input: Record<string, unknown> = isRecord(given) ? { ...given } : given === undefined || given === null ? {} : { input: given }
      if (tool === "Bash" && typeof input["command"] !== "string") input["command"] = title ?? ""
      if (title !== null && title !== "" && input["description"] === undefined) input["description"] = title
      return prompt(tool, input)
    }
    case "item/tool/call": {
      const tool = strField(p, "tool") ?? ""
      const namespace = strField(p, "namespace")
      if (namespace === null || !isBoardServer(namespace)) return { _tag: "Answer", answer: noTool(namespace, tool) }
      return { _tag: "Tool", tool, args: field(p, "arguments") }
    }
    default:
      return { _tag: "Answer", answer: unsupported(r.method) }
  }
}

interface DecisionLike {
  readonly behavior: "allow" | "deny"
  readonly updatedInput?: unknown
}

export const promptAnswer = (ask: CodexAsk, decision: DecisionLike): unknown => {
  const ok = decision.behavior === "allow"
  switch (ask.method) {
    case "item/permissions/requestApproval":
      return { permissions: ok ? (ask.permissions ?? {}) : {}, scope: "turn" }
    case "mcpServer/elicitation/request":
      return { action: ok ? "accept" : "decline", content: ok ? {} : null }
    case "item/tool/requestUserInput": {
      const answers = ok ? field(decision.updatedInput, "answers") : {}
      return { answers: isRecord(answers) ? answers : {} }
    }
    default:
      return { decision: ok ? "accept" : "decline" }
  }
}

export const codexResponse = (id: string | number, answer: CodexAnswer): Effect.Effect<string> => toJson({ type: "codex_response", id, ...answer })

export const NAMESPACE_DESCRIPTION_MAX = 1024

export const boardTools = (manifest: BoardManifest): Readonly<Record<string, unknown>> => {
  const tools = manifest.toolsListResult.tools.flatMap((t: unknown) => {
    const name = strField(t, "name")
    if (name === null || name === "permission_prompt") return []
    const schema = field(t, "inputSchema")
    return [{ type: "function", name, description: strField(t, "description") ?? "", inputSchema: schema === null ? { type: "object" } : schema }]
  })
  const instructions = strField(manifest.initializeResult, "instructions") ?? ""
  return { type: "namespace", name: BOARD_SERVER_NAMES[0] ?? "huntaway", description: fitted(instructions, NAMESPACE_DESCRIPTION_MAX), tools }
}

export const fitted = (text: string, max: number): string => {
  const chars = Array.from(text)
  if (chars.length <= max) return text
  const head = chars.slice(0, max + 1).join("")
  let cut = -1
  for (const m of head.matchAll(/[.!?](?=\s+\p{Lu})/gu)) if (m.index < head.length - 1) cut = m.index
  return cut >= 0 ? head.slice(0, cut + 1) : chars.slice(0, max).join("")
}
