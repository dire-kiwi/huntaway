import type { Item, Snapshot, ThreadRequest, ToolCall } from "@huntaway/contracts"
import { type DocRef, publishedDoc } from "./pages"

export interface ToolRow {
  readonly type: "tool"
  readonly key: string
  readonly name: string
  readonly summary: string
  readonly status: ToolCall["status"]
}

export type Row =
  | { readonly type: "user" | "text" | "failed"; readonly key: string; readonly text: string }
  | ToolRow
  | { readonly type: "doc"; readonly key: string; readonly doc: DocRef }
  | { readonly type: "notice"; readonly key: string; readonly level: "info" | "warning" | "error"; readonly text: string }
  | { readonly type: "report"; readonly key: string; readonly automation: string; readonly outcome: string; readonly text: string }
  | { readonly type: "request"; readonly key: string; readonly request: ThreadRequest }

export type Shown = Exclude<Row, ToolRow> | { readonly type: "tools"; readonly key: string; readonly calls: ReadonlyArray<ToolRow> }

const meta = (it: { readonly metadata?: Readonly<Record<string, unknown>> }, key: string): string | undefined => {
  const v = it.metadata?.[key]
  return typeof v === "string" ? v : undefined
}

export const toolName = (t: Pick<ToolCall, "name" | "kind" | "server">): string =>
  t.kind === "mcp" && t.server !== undefined ? `mcp__${t.server}__${t.name}` : t.kind === "app" ? `mcp__app__${t.name}` : t.name

export const shortToolName = (name: string): string => (name.startsWith("mcp__") ? name.slice(name.lastIndexOf("__") + 2) : name)

export const toolSummary = (t: Pick<ToolCall, "command" | "path" | "query" | "url" | "title" | "changes">): string => {
  const line = (t.command ?? t.path ?? t.changes?.[0]?.path ?? t.query ?? t.url ?? t.title ?? "").trim().split("\n")[0] ?? ""
  return line.length > 90 ? `${line.slice(0, 89)}…` : line
}

export const inputText = (input: unknown): string => {
  if (typeof input !== "object" || input === null) return ""
  for (const f of ["command", "file_path", "path", "url", "query", "description", "prompt"]) {
    const v: unknown = Reflect.get(input, f)
    if (typeof v === "string" && v.trim() !== "") return v.length > 400 ? `${v.slice(0, 399)}…` : v
  }
  return ""
}

export const isOpen = (r: ThreadRequest): boolean => r.resolution === undefined
export const isBoardQuestion = (r: ThreadRequest): boolean => r.type === "question" && r.id.startsWith("legacy:")

function rowOf(it: Item): Row | null {
  switch (it.type) {
    case "user_message":
      return it.text.trim() ? { type: "user", key: it.id, text: it.text } : null
    case "assistant_message":
      return it.text.trim() && it.metadata?.["from_result"] !== true ? { type: "text", key: it.id, text: it.text } : null
    case "tool_call": {
      const name = toolName(it)
      const doc = name === "mcp__docs__publish_document" && it.status === "completed" && it.result ? publishedDoc(it.result.content) : null
      return doc ? { type: "doc", key: it.id, doc } : { type: "tool", key: it.id, name, summary: toolSummary(it), status: it.status }
    }
    case "notice":
      if (it.code === "interrupted") return null
      if (it.code === "routine_report")
        return {
          type: "report",
          key: it.id,
          automation: meta(it, "automation") ?? "A routine",
          outcome: meta(it, "outcome") ?? "reported",
          text: meta(it, "text") ?? it.text,
        }
      if (it.level === "error" && it.code !== undefined) return { type: "text", key: it.id, text: it.text }
      return { type: "notice", key: it.id, level: it.level, text: it.text }
    case "turn_result":
      return it.ok || it.interrupted === true ? null : { type: "failed", key: it.id, text: it.error ?? "The run failed." }
    case "reasoning":
    case "compaction":
      return null
  }
  return null
}

export function threadRows(snap: Pick<Snapshot, "items" | "requests" | "context">): ReadonlyArray<Row> {
  const items = snap.items.slice(snap.context?.length ?? 0).filter((it) => it.parent_id === undefined)
  const calls = new Set(items.flatMap((it) => (it.type === "tool_call" ? [it.id] : [])))
  const byCall = new Map<string, Array<ThreadRequest>>()
  const loose: Array<ThreadRequest> = []
  for (const r of snap.requests) {
    if (r.parent_id !== undefined) continue
    if (r.tool_call_id !== undefined && calls.has(r.tool_call_id)) byCall.set(r.tool_call_id, [...(byCall.get(r.tool_call_id) ?? []), r])
    else loose.push(r)
  }
  const out: Array<Row> = []
  let next = 0
  for (const it of items) {
    while (next < loose.length) {
      const r = loose[next]
      if (!r || !it.created_at || !r.created_at || r.created_at >= it.created_at) break
      out.push({ type: "request", key: r.id, request: r })
      next++
    }
    const row = rowOf(it)
    if (row) out.push(row)
    for (const r of byCall.get(it.id) ?? []) out.push({ type: "request", key: r.id, request: r })
  }
  for (const r of loose.slice(next)) out.push({ type: "request", key: r.id, request: r })
  return out
}

export function foldTools(rows: ReadonlyArray<Row>): ReadonlyArray<Shown> {
  const out: Array<Shown> = []
  let run: Array<ToolRow> = []
  const flush = () => {
    if (run.length > 0) out.push({ type: "tools", key: `tools:${run[0]?.key ?? ""}`, calls: run })
    run = []
  }
  for (const row of rows) {
    if (row.type === "tool") run.push(row)
    else {
      flush()
      out.push(row)
    }
  }
  flush()
  return out
}

export function toolsSummary(calls: ReadonlyArray<Pick<ToolRow, "status">>): { readonly label: string; readonly running: boolean; readonly failed: number } {
  const failed = calls.filter((c) => c.status === "failed" || c.status === "denied").length
  const running = calls.some((c) => c.status === "running" || c.status === "pending")
  return { label: `${calls.length} ${calls.length === 1 ? "step" : "steps"}${failed === 0 ? "" : `, ${failed} failed`}`, running, failed }
}
