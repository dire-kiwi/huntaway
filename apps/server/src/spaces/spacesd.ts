import { Effect, Option, Schema } from "effect"
import { FetchHttpClient, HttpClientRequest } from "effect/http"
import type { HttpClient } from "effect/http"
import { isRecord } from "../desktop/cua.ts"
import { truncate } from "../git/paths.ts"
import { bytesOf, headerRefusal, intOf, pbBytes, pbFrame, pbKey, readFields, unframeRaw, varint } from "./teleport/wire.ts"

export const CREATE_VIEWER_TICKET = "/cua.env.v1.SystemService/CreateViewerTicket"
export const POLICY_VIEW_ONLY = 1
export const POLICY_ALLOW_ACTIVATION = 3
export const SANDBOX = "sandbox allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock"
export const NO_REDIRECTS: RequestInit = { redirect: "error" }

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const viewerTicketRequest = (o: {
  readonly ttlSeconds: number
  readonly policy: number
  readonly clipboard: boolean
  readonly filesRoot: string
}): Uint8Array =>
  pbFrame([
    ...pbBytes(1, [...pbKey(1, 0), ...varint(o.ttlSeconds)]),
    ...pbKey(2, 0),
    ...varint(o.policy),
    ...(o.clipboard ? [...pbKey(3, 0), 1] : []),
    ...(o.filesRoot === "" ? [] : pbBytes(4, encoder.encode(o.filesRoot))),
  ])

export type ViewerTicket = { readonly ticket: string; readonly expiresAt: number }

export const parseViewerTicket = (body: Uint8Array): ViewerTicket | string => {
  const r = unframeRaw(body)
  if ("bad" in r) return "spacesd's answer didn't parse"
  if ("refused" in r) return `spacesd refused a viewer ticket (${r.refused})`
  if (r.message === null) return "spacesd answered without a viewer ticket"
  const fields = readFields(r.message)
  const ticket = fields === null ? null : bytesOf(fields, 1)
  if (fields === null || ticket === null || ticket.length === 0) return "spacesd's viewer ticket didn't parse"
  const exp = bytesOf(fields, 2)
  const expFields = exp === null ? null : readFields(exp)
  return { ticket: decoder.decode(ticket), expiresAt: expFields === null ? 0 : intOf(expFields, 1) }
}

export const headerStatus = (headers: Readonly<Record<string, string | undefined>>): string | null => {
  const r = headerRefusal(headers)
  return r === null ? null : `spacesd refused a viewer ticket (${r})`
}

export const postGrpc = (http: HttpClient.HttpClient, port: number, token: string, path: string, body: Uint8Array) =>
  http
    .execute(
      HttpClientRequest.post(`http://127.0.0.1:${port}${path}`).pipe(
        HttpClientRequest.setHeaders({ authorization: `Bearer ${token}`, "x-grpc-web": "1", accept: "application/grpc-web+proto" }),
        HttpClientRequest.bodyUint8Array(body, "application/grpc-web+proto"),
      ),
    )
    .pipe(
      Effect.provideService(FetchHttpClient.RequestInit, NO_REDIRECTS),
      Effect.flatMap((r) => Effect.map(r.arrayBuffer, (buf) => ({ status: r.status, headers: r.headers, body: new Uint8Array(buf) }))),
    )

const HOP_BY_HOP = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "host",
  "content-length",
  "content-encoding",
])
const DROPPED = new Set(["set-cookie", "set-cookie2", "service-worker-allowed", "clear-site-data"])

export const requestHeaders = (headers: Readonly<Record<string, string | undefined>>): Record<string, string> =>
  Object.fromEntries(
    Object.entries(headers).flatMap(([k, v]) => {
      const key = k.toLowerCase()
      return v === undefined || HOP_BY_HOP.has(key) || key === "cookie" || key === "origin" || key === "referer" ? [] : [[key, v]]
    }),
  )

export const sandboxedCsp = (csp: string | null): string =>
  [
    ...(csp ?? "").split(",").flatMap((policy) => {
      const kept = policy
        .split(";")
        .map((d) => d.trim())
        .filter((d) => d !== "" && !/^(sandbox|frame-ancestors)(\s|$)/iu.test(d))
      return kept.length === 0 ? [] : [kept.join("; ")]
    }),
    `frame-ancestors 'self'; ${SANDBOX}`,
  ].join(", ")

export const responseHeaders = (headers: Readonly<Record<string, string | undefined>>, prefix: string): Record<string, string> => {
  const csps: Array<string> = []
  const passed: Array<readonly [string, string]> = []
  for (const [k, v] of Object.entries(headers)) {
    const key = k.toLowerCase()
    if (v === undefined) continue
    if (key === "content-security-policy") csps.push(v)
    else if (!HOP_BY_HOP.has(key) && !DROPPED.has(key)) passed.push([key, key === "location" && v.startsWith("/") && !v.startsWith("//") ? `${prefix}${v}` : v])
  }
  return Object.fromEntries([...passed, ["content-security-policy", sandboxedCsp(csps.length === 0 ? null : csps.join(", "))]])
}

// Embedded Cua Driver MCP protocol helpers (spacesd /mcp).
export const MCP_PATH = "/mcp"
export const MCP_PROTOCOL = "2025-06-18"
export const INITIALIZE = { protocolVersion: MCP_PROTOCOL, capabilities: {}, clientInfo: { name: "huntaway", version: "1" } }
export const HIDDEN_TOOLS: ReadonlySet<string> = new Set([
  "create_space",
  "fork_space",
  "list_spaces",
  "delete_space",
  "stop_space",
  "start_space",
  "space_bash",
  "share_tcp_port",
  "list_tcp_shares",
  "stop_tcp_share",
])
const Json = Schema.fromJsonString(Schema.Unknown)
const encodeJson = Schema.encodeOption(Json)
const decodeJson = Schema.decodeUnknownOption(Json)
const encodePretty = Schema.encodeOption(Schema.fromJsonString(Schema.Unknown, { space: 2 }))
export const notification = (method: string): string => Option.getOrElse(encodeJson({ jsonrpc: "2.0", method }), () => "{}")
export const requestBody = (id: number, method: string, params: unknown): string =>
  Option.getOrElse(encodeJson({ jsonrpc: "2.0", id, method, params }), () => "{}")
export type DriverAnswer = { readonly result: unknown } | { readonly error: string }
export const parseAnswer = (contentType: string, body: string, id: number): DriverAnswer => {
  const messages: Array<unknown> = contentType.includes("text/event-stream")
    ? body.split(/\r?\n\r?\n/u).flatMap((event) => {
        const data = event
          .split(/\r?\n/u)
          .filter((l) => l.startsWith("data:"))
          .map((l) => l.slice(5).trimStart())
          .join("\n")
        return data === "" ? [] : Option.toArray(decodeJson(data))
      })
    : Option.toArray(decodeJson(body))
  for (const m of messages.flatMap((x) => (Array.isArray(x) ? x : [x]))) {
    if (!isRecord(m) || m["id"] !== id) continue
    const error = m["error"]
    if (isRecord(error)) return { error: `Cua Driver: ${typeof error["message"] === "string" ? error["message"] : "error"}` }
    return "result" in m ? { result: m["result"] } : { error: "Cua Driver answered without a result" }
  }
  return { error: "Cua Driver's answer didn't parse" }
}
export const DriverTool = Schema.Struct({
  name: Schema.String,
  description: Schema.optional(Schema.String),
  inputSchema: Schema.optional(Schema.Unknown),
  annotations: Schema.optional(Schema.Struct({ readOnlyHint: Schema.optional(Schema.Boolean) })),
})
export type DriverTool = typeof DriverTool.Type
const decodeList = Schema.decodeUnknownOption(Schema.Struct({ tools: Schema.Array(Schema.Unknown) }))
const decodeTool = Schema.decodeUnknownOption(DriverTool)
export const driverTools = (result: unknown): ReadonlyArray<DriverTool> =>
  Option.match(decodeList(result), {
    onNone: () => [],
    onSome: (l) => l.tools.flatMap((t) => Option.toArray(decodeTool(t))).filter((t) => !HIDDEN_TOOLS.has(t.name)),
  })
export const readOnly = (tool: DriverTool): boolean => tool.annotations?.readOnlyHint === true
const argsOf = (tool: DriverTool): ReadonlyArray<string> => {
  const s = tool.inputSchema
  const props = isRecord(s) && isRecord(s["properties"]) ? Object.keys(s["properties"]) : []
  const req = isRecord(s) && Array.isArray(s["required"]) ? s["required"].filter((r): r is string => typeof r === "string") : []
  return [...req.filter((r) => props.includes(r)), ...props.filter((p) => !req.includes(p) && p !== "session").toSorted()]
}
export const toolsSummary = (tools: ReadonlyArray<DriverTool>): string =>
  tools
    .map(
      (t) =>
        `- ${t.name}${readOnly(t) ? " (read-only)" : ""}(${argsOf(t).join(", ")}): ${truncate(((t.description ?? "").split("\n")[0] ?? "").split(/(?<=\.)\s/u)[0] ?? "", 160)}`,
    )
    .join("\n")
export const toolDetail = (tool: DriverTool): string =>
  `${tool.name}${readOnly(tool) ? " (read-only)" : ""}\n\n${tool.description ?? ""}\n\nArguments (JSON Schema):\n${truncate(
    Option.getOrElse(encodePretty(tool.inputSchema ?? {}), () => "{}"),
    30_000,
  )}`
