// Calls a tool on the HTTP `settings` MCP server attached inline to the `settings` subagent in `--agents` (HE-164).
// Plain Node, beside `fake-claude.ts` (as `fake-a2ui.ts` and `fake-quiz.ts`).

type Json = Record<string, unknown>

const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)
const field = (v: unknown, name: string): unknown => (isObject(v) ? v[name] : undefined)
const str = (v: unknown): string => (typeof v === "string" ? v : "")
const list = (v: unknown): ReadonlyArray<unknown> => (Array.isArray(v) ? v : [])
const parse = (line: string): unknown => {
  try {
    return JSON.parse(line)
  } catch {
    return undefined
  }
}

export const callFakeSettings = async (
  agentsJson: string | null,
  rpcId: number,
  name: string,
  toolArgs: unknown,
): Promise<{ readonly text: string; readonly isError: boolean }> => {
  const entry = list(field(field(parse(agentsJson ?? ""), "settings"), "mcpServers")).find((s) => isObject(field(s, "settings")))
  const cfg = field(entry, "settings")
  const url = str(field(cfg, "url"))
  if (url === "") return { text: "no settings server", isError: true }
  const hdrs = field(cfg, "headers")
  const headers = isObject(hdrs) ? Object.fromEntries(Object.entries(hdrs).map(([k, v]) => [k, str(v)])) : {}
  const res = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json", accept: "application/json", ...headers },
    body: JSON.stringify({ jsonrpc: "2.0", id: rpcId, method: "tools/call", params: { name, arguments: toolArgs } }),
  })
  const r = parse(await res.text())
  const result = field(r, "result")
  const text =
    list(field(result, "content"))
      .map((c) => str(field(c, "text")))
      .join(" ") || str(field(field(r, "error"), "message"))
  return { text, isError: field(result, "isError") === true }
}
