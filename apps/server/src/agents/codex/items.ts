import { Predicate } from "effect"
import { toolPrefix } from "../claude/access.ts"
import { jsonText } from "../claude/tools.ts"

export const BOARD_TOOLS_METHOD = "huntaway/boardTools"
export const MODEL_METHOD = "huntaway/model"

const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => Predicate.isObject(v) && !Array.isArray(v)

export const strField = (v: unknown, key: string): string | null => {
  const x = isRecord(v) ? v[key] : undefined
  return typeof x === "string" ? x : null
}

export const field = (v: unknown, key: string): unknown => {
  const x = isRecord(v) ? v[key] : undefined
  return x === undefined ? null : x
}

export { toolPrefix }
export const subagentId = (threadId: string): string => `codex-agent-${threadId}`

export const ownThread = (params: unknown, session: string | null): boolean => {
  const id = strField(params, "threadId")
  return id === null || (session !== null && session === id)
}

const shellWord = (s: string): string | null => {
  let out = ""
  const chars = Array.from(s)
  let i = 0
  const next = (): string | null => (i < chars.length ? (chars[i++] ?? null) : null)
  while (true) {
    const c = next()
    if (c === null) return out
    if (c === "'") {
      while (true) {
        const n = next()
        if (n === null) return null
        if (n === "'") break
        out += n
      }
    } else if (c === '"') {
      while (true) {
        const n = next()
        if (n === null) return null
        if (n === '"') break
        if (n === "\\") {
          const e = next()
          if (e === null) return null
          if (e === '"' || e === "\\" || e === "$" || e === "`") out += e
          else if (e !== "\n") out += `\\${e}`
        } else out += n
      }
    } else if (c === "\\") {
      const n = next()
      if (n === null) return null
      out += n
    } else if (/\s/u.test(c)) return null
    else out += c
  }
}

export const displayCommand = (cmd: string): string => {
  for (const flag of [" -lc ", " -c "]) {
    const i = cmd.indexOf(flag)
    if (i < 0) continue
    const shell = cmd.slice(0, i)
    if (shell.endsWith("sh") && !shell.includes(" ")) {
      const script = shellWord(cmd.slice(i + flag.length).trim())
      if (script !== null) return script
    }
  }
  return cmd
}

export const fileChanges = (item: unknown): ReadonlyArray<Readonly<Record<string, unknown>>> =>
  (isRecord(item) && Array.isArray(item["changes"]) ? item["changes"] : []).map((c: unknown) => {
    const kind = field(c, "kind")
    return { path: field(c, "path"), kind: field(kind, "type"), move_path: field(kind, "move_path"), diff: field(c, "diff") }
  })

export const toolUse = (item: unknown): readonly [name: string, input: unknown] | null => {
  switch (strField(item, "type") ?? "") {
    case "commandExecution":
      return ["Bash", { command: displayCommand(strField(item, "command") ?? ""), cwd: field(item, "cwd") }]
    case "fileChange":
      return ["ApplyPatch", { changes: fileChanges(item) }]
    case "mcpToolCall":
      return [`${toolPrefix(strField(item, "server") ?? "")}__${strField(item, "tool") ?? ""}`, field(item, "arguments")]
    case "dynamicToolCall": {
      const ns = strField(item, "namespace")
      const tool = strField(item, "tool") ?? "tool"
      return [ns !== null && ns !== "" ? `${toolPrefix(ns)}__${tool}` : tool, field(item, "arguments")]
    }
    case "webSearch": {
      const url = strField(field(item, "action"), "url")
      return url !== null ? ["WebFetch", { url }] : ["WebSearch", { query: field(item, "query") }]
    }
    case "imageView":
      return ["Read", { file_path: field(item, "path") }]
    case "collabAgentToolCall": {
      const tool = strField(item, "tool")
      if (tool === "spawnAgent" && field(item, "status") !== "failed") return null
      return [tool ?? "collab", { prompt: field(item, "prompt"), receiver_thread_ids: field(item, "receiverThreadIds") }]
    }
    default:
      return null
  }
}

export const shownAtStart = (kind: string): boolean =>
  ["commandExecution", "fileChange", "mcpToolCall", "dynamicToolCall", "collabAgentToolCall"].includes(kind)

export const toolOutput = (item: unknown): readonly [output: string, isError: boolean] => {
  const status = strField(item, "status") ?? "completed"
  switch (strField(item, "type") ?? "") {
    case "commandExecution": {
      let out = strField(item, "aggregatedOutput") ?? ""
      const exit = field(item, "exitCode")
      const code = typeof exit === "number" && Number.isInteger(exit) ? exit : null
      if (status === "declined") return ["The command was declined.", true]
      if (code !== null && code !== 0) out += `${out === "" || out.endsWith("\n") ? "" : "\n"}(exit code ${code})`
      return [out, status === "failed" || (code !== null && code !== 0)]
    }
    case "fileChange":
      return status === "declined" ? ["The change was declined.", true] : status === "failed" ? ["The change couldn't be applied.", true] : ["Applied.", false]
    case "mcpToolCall": {
      const e = strField(field(item, "error"), "message")
      if (e !== null) return [e, true]
      const content = field(field(item, "result"), "content")
      return [
        (Array.isArray(content) ? content : []).map((c: unknown) => strField(c, "text") ?? `[${strField(c, "type") ?? "content"}]`).join("\n"),
        status === "failed",
      ]
    }
    case "dynamicToolCall": {
      const content = field(item, "contentItems")
      const text = (Array.isArray(content) ? content : []).flatMap((c: unknown) => {
        const t = strField(c, "text")
        return t === null ? [] : [t]
      })
      return [text.join("\n"), field(item, "success") === false || status === "failed"]
    }
    case "webSearch": {
      const results = field(item, "results")
      return [Array.isArray(results) ? `${results.length} results` : "", false]
    }
    case "collabAgentToolCall":
      return [indent(field(item, "agentsStates"), ""), status === "failed"]
    default:
      return ["", status === "failed"]
  }
}

const indent = (v: unknown, at: string): string => {
  const inner = `${at}  `
  if (Array.isArray(v)) return v.length === 0 ? "[]" : `[\n${v.map((x) => inner + indent(x, inner)).join(",\n")}\n${at}]`
  if (isRecord(v)) {
    const entries = Object.entries(v).filter(([, x]) => x !== undefined)
    return entries.length === 0 ? "{}" : `{\n${entries.map(([k, x]) => `${inner}${jsonText(k)}: ${indent(x, inner)}`).join(",\n")}\n${at}}`
  }
  return jsonText(v)
}
