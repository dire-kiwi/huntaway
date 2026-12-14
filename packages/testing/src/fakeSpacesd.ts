import { Effect, Option, Schema } from "effect"
import { createHash } from "node:crypto"
import { scopedHttpServer } from "./helpers.ts"

export interface FakeSpacesdCall {
  readonly tool: string
  readonly args: unknown
  readonly token: string
  readonly session: string | null
}
export interface FakeTeleport {
  readonly importId: string
  readonly app: string
  readonly bundle: Uint8Array
  readonly expiresAtMs: number
}
export interface FakeBrowser {
  url: string
  readonly typed: Array<{ readonly ref: string; readonly text: string }>
  readonly clicked: Array<string>
  refuseType: boolean
}
export interface FakeSpacesd {
  readonly port: number
  readonly calls: Array<FakeSpacesdCall>
  readonly listed: { count: number }
  readonly sessions: Set<string>
  readonly browser: FakeBrowser
  readonly teleports: Array<FakeTeleport>
  readonly wiped: Array<string>
}

export const LOGIN_REFS = [
  { frame: "main", label: null, node: "label", ref: "p1:0" },
  { frame: "main", label: "name=email id=email type=email", node: "input", ref: "p1:1" },
  { frame: "main", label: "name=pw id=pw type=password", node: "input", ref: "p1:3" },
  { frame: "main", label: "type=button", node: "button", ref: "p1:4" },
  { frame: "main", label: "type=submit", node: "button", ref: "p1:5" },
]
export const PIXEL = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="

const look = { readOnlyHint: true, destructiveHint: false }
const act = { readOnlyHint: false, destructiveHint: true }
const TOOLS = [
  {
    name: "get_desktop_state",
    description: "A screenshot of the whole desktop. And its windows.",
    annotations: look,
    inputSchema: { type: "object", properties: { session: { type: "string" } } },
  },
  {
    name: "list_windows",
    description: "Open windows.",
    annotations: look,
    inputSchema: { type: "object", properties: { pid: { type: "integer" }, session: { type: "string" } } },
  },
  {
    name: "click",
    description: "Click an element or a point.",
    annotations: act,
    inputSchema: { type: "object", properties: { x: { type: "number" }, y: { type: "number" }, pid: { type: "integer" } }, required: ["pid"] },
  },
  { name: "create_space", description: "Create a Cua Space.", inputSchema: { type: "object", properties: { name: { type: "string" } } } },
]

const protoFields = (b: Uint8Array): Map<number, number | Uint8Array> => {
  const out = new Map<number, number | Uint8Array>()
  let i = 0
  const varint = () => {
    let [v, mul] = [0, 1]
    for (;;) {
      const x = b[i++] ?? 0
      v += (x & 0x7f) * mul
      if (x < 0x80 || i >= b.length) return v
      mul *= 0x80
    }
  }
  while (i < b.length) {
    const key = varint()
    const no = Math.floor(key / 8)
    if (key % 8 === 0) out.set(no, varint())
    else if (key % 8 === 2) {
      const len = varint()
      out.set(no, b.subarray(i, i + len))
      i += len
    } else break
  }
  return out
}
const textOf = (v: number | Uint8Array | undefined) => (v instanceof Uint8Array ? new TextDecoder().decode(v) : "")
const intOf = (v: number | Uint8Array | undefined) => (typeof v === "number" ? v : 0)
const pbVarint = (n: number): Array<number> => {
  const out: Array<number> = []
  for (let v = n; ; v = Math.floor(v / 0x80)) {
    if (v < 0x80) return [...out, v]
    out.push((v % 0x80) | 0x80)
  }
}
const pbLen = (no: number, bytes: ReadonlyArray<number>) => [no * 8 + 2, ...pbVarint(bytes.length), ...bytes]
const pbText = (no: number, s: string) => pbLen(no, [...new TextEncoder().encode(s)])
const GRPC_CT = { "content-type": "application/grpc-web+proto" }
const grpcOk = (msg: ReadonlyArray<number>): readonly [number, Record<string, string>, Buffer] => {
  const trailer = [...new TextEncoder().encode("grpc-status: 0\r\n")]
  return [200, GRPC_CT, Buffer.from([0, 0, 0, (msg.length >> 8) & 0xff, msg.length & 0xff, ...msg, 0x80, 0, 0, 0, trailer.length, ...trailer])]
}
const grpcErr = (status: number, message: string): readonly [number, Record<string, string>, Buffer] => [
  200,
  { ...GRPC_CT, "grpc-status": String(status), "grpc-message": encodeURIComponent(message) },
  Buffer.alloc(0),
]

const decode = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({
      id: Schema.optional(Schema.Union([Schema.Finite, Schema.String])),
      method: Schema.String,
      params: Schema.optional(Schema.Struct({ name: Schema.optional(Schema.String), arguments: Schema.optional(Schema.Unknown) })),
    }),
  ),
)
const json = (v: unknown) => Option.getOrElse(Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))(v), () => "{}")
const jsonResp = (body: unknown, extra: Record<string, string> = {}): readonly [number, Record<string, string>, string] => [
  200,
  { "content-type": "application/json", ...extra },
  json(body),
]
const isRec = (v: unknown): v is Readonly<Record<string, unknown>> => typeof v === "object" && v !== null && !Array.isArray(v)
const arg = (args: unknown, key: string): unknown => (isRec(args) ? args[key] : undefined)
const argText = (args: unknown, key: string): string => {
  const v = arg(args, key)
  return typeof v === "string" ? v : ""
}
const onLogin = (url: string) => URL.canParse(url) && new URL(url).pathname === "/login"
const ok = (structuredContent: Record<string, unknown>, text = "ok") => ({
  content: [{ type: "text", text }],
  structuredContent: { status: "ok", ...structuredContent },
})

const resultOf = (tool: string, args: unknown, browser: FakeBrowser) => {
  switch (tool) {
    case "browser_prepare":
      return ok({ prepared: true, prepared_pid: 349 })
    case "get_browser_state":
      return arg(args, "pid") !== undefined
        ? ok({ target_id: "bt-1", tabs: [{ tab_id: "tab-1", active: true, url: browser.url }] })
        : ok({ url: browser.url, refs: onLogin(browser.url) ? LOGIN_REFS : [] })
    case "browser_navigate":
      browser.url = argText(args, "url")
      return ok({ url: browser.url })
    case "browser_type": {
      const [text, ref] = [argText(args, "text"), argText(args, "ref")]
      if (browser.refuseType && ref === "p1:3")
        return {
          content: [{ type: "text", text: `refused: could not type ${text}` }],
          structuredContent: { status: "refused", effect: "refused" },
          isError: true,
        }
      browser.typed.push({ ref, text })
      return ok({}, `typed ${text.length} char(s)`)
    }
    case "browser_click": {
      const ref = argText(args, "ref")
      browser.clicked.push(ref)
      if (ref === "p1:5" && onLogin(browser.url)) {
        const pw = browser.typed.findLast((t) => t.ref === "p1:3")?.text ?? ""
        browser.url = `${new URL(browser.url).origin}/done?${new URLSearchParams({ pw }).toString()}`
      }
      return ok({}, "clicked")
    }
    case "get_desktop_state":
      return {
        content: [
          { type: "image", data: PIXEL, mimeType: "image/png" },
          { type: "text", text: 'Desktop screenshot 1280x800\n- pid=226 window_id=7 "Desktop"' },
        ],
        structuredContent: { screen_width: 1280, screen_height: 800 },
      }
    case "list_windows":
      return {
        content: [{ type: "text", text: 'window_id=7 pid=226 "Desktop"' }],
        structuredContent: {
          windows: [
            { pid: 226, window_id: 7 },
            { pid: 349, window_id: 9 },
          ],
        },
      }
    case "click":
      return { content: [{ type: "text", text: "clicked" }] }
    default:
      return { content: [{ type: "text", text: `no tool ${tool}` }], isError: true }
  }
}

export const fakeSpacesd = Effect.gen(function* () {
  const calls: Array<FakeSpacesdCall> = []
  const browser: FakeBrowser = { url: "about:blank", typed: [], clicked: [], refuseType: false }
  const listed = { count: 0 }
  const sessions = new Set<string>()
  const teleports: Array<FakeTeleport> = []
  const wiped: Array<string> = []
  const importing = new Map<string, { app: string; chunks: Array<Uint8Array>; received: number }>()

  const teleport = (rpc: string, raw: Uint8Array): readonly [number, Record<string, string>, string | Buffer] => {
    const f = protoFields(raw.subarray(5))
    if (rpc === "GetManifest") {
      const app = textOf(f.get(1))
      return grpcOk([8, app === "chrome" || app === "firefox" ? 1 : 0, 40, 1, ...pbText(7, "chrome"), ...pbText(7, "firefox")])
    }
    if (rpc === "ImportSession") {
      const [id, offset, chunk] = [textOf(f.get(1)), intOf(f.get(4)), f.get(5)]
      const data = chunk instanceof Uint8Array ? Uint8Array.from(chunk) : new Uint8Array(0)
      const held = importing.get(id) ?? { app: textOf(f.get(2)), chunks: [], received: 0 }
      if (offset !== held.received) return grpcErr(9, `offset ${offset} isn't ${held.received}`)
      held.chunks.push(data)
      held.received += data.length
      importing.set(id, held)
      if (intOf(f.get(6)) !== 1) return grpcOk([8, ...pbVarint(held.received)])
      importing.delete(id)
      const bundle = Buffer.concat(held.chunks)
      if (createHash("sha256").update(bundle).digest("hex") !== textOf(f.get(7))) return grpcErr(9, "bundle sha256 doesn't match")
      const options = f.get(8)
      const expiresAtMs = options instanceof Uint8Array ? intOf(protoFields(options).get(4)) : 0
      teleports.push({ importId: id, app: held.app, bundle: Uint8Array.from(bundle), expiresAtMs })
      return grpcOk([8, ...pbVarint(held.received), ...pbLen(3, [...pbText(1, "cookies.json"), ...pbText(1, "localstorage.json")])])
    }
    if (rpc === "WipeImport") {
      const id = textOf(f.get(1))
      if (!teleports.some((t) => t.importId === id) || wiped.includes(id)) return grpcErr(5, `no import ${id}`)
      wiped.push(id)
      return grpcOk(pbText(1, id))
    }
    return grpcErr(12, `no method ${rpc}`)
  }

  const answer = (
    method: string,
    url: string,
    headers: Readonly<Record<string, string | ReadonlyArray<string> | undefined>>,
    raw: Buffer,
  ): readonly [number, Record<string, string>, string | Buffer] => {
    const header = (name: string) => (typeof headers[name] === "string" ? headers[name] : null)
    const auth = header("authorization") ?? ""
    const hasAuth = auth.startsWith("Bearer ") && auth.length > 7
    if (method === "GET" && url === "/health") return [204, {}, ""]
    if (method === "POST" && url === "/cua.env.v1.SystemService/CreateViewerTicket") {
      const message = pbText(1, "v1.tick")
      return [200, GRPC_CT, Buffer.from([0, 0, 0, 0, message.length, ...message])]
    }
    if (method === "POST" && url.startsWith("/cua.env.v1.TeleportService/"))
      return !hasAuth ? grpcErr(16, "unauthenticated") : teleport(url.slice(28), Uint8Array.from(raw))
    if (method !== "POST" || url !== "/mcp") return [404, {}, ""]
    if (!hasAuth) return [401, {}, "unauthorized"]
    const session = header("mcp-session-id")
    if (session !== null && !sessions.has(session)) return [404, {}, ""]
    if (session !== null && header("mcp-protocol-version") === null) return [400, {}, ""]
    const request = decode(raw.toString("utf8"))
    if (Option.isNone(request)) return [400, {}, ""]
    const { id, method: rpc, params } = request.value
    if (id === undefined) return [202, {}, ""]
    if (rpc === "initialize") {
      const opened = `mcp-fake-${sessions.size + 1}`
      sessions.add(opened)
      return jsonResp({ jsonrpc: "2.0", id, result: { protocolVersion: "2025-06-18" } }, { "mcp-session-id": opened })
    }
    if (rpc === "tools/list") {
      listed.count++
      return jsonResp({ jsonrpc: "2.0", id, result: { tools: TOOLS } })
    }
    if (rpc === "tools/call") {
      const tool = params?.name ?? ""
      calls.push({ tool, args: params?.arguments ?? {}, token: auth.slice(7), session })
      return [
        200,
        { "content-type": "text/event-stream" },
        `event: message\ndata: ${json({ jsonrpc: "2.0", id, result: resultOf(tool, params?.arguments ?? {}, browser) })}\n\n`,
      ]
    }
    return jsonResp({ jsonrpc: "2.0", id, error: { code: -32601, message: "method not found" } })
  }

  const port = yield* scopedHttpServer((req, res, body) => {
    const [status, headers, out] = answer(req.method ?? "", req.url ?? "", req.headers, body)
    res.writeHead(status, headers).end(out)
  })
  return { port, calls, listed, sessions, browser, teleports, wiped } satisfies FakeSpacesd
})
