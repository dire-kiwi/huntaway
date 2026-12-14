import { execFileSync } from "node:child_process"
import { createServer } from "node:http"
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeServices from "@effect/platform-node/NodeServices"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Fiber, FileSystem, Layer, Option, PubSub, Queue, Schema, type Scope } from "effect"
import { HttpRouter, HttpServer } from "effect/http"
import { SecureRandom } from "effect/crypto"
import { Socket } from "effect/socket"
import { CallId, type TaskId } from "@huntaway/contracts"
import { fakeAgent, fakeSocket, fakeSocks, hostEcho, systemChrome, TestBoard, type FakeAgent, type FakeSocket, type SentFrame } from "@huntaway/testing"
import { paneParts } from "@huntaway/shared"
import { BrowserRoute } from "../http/browser.ts"
import { MAX_MESSAGE, websocketOptions } from "../http/websocket.ts"
import { callResult } from "../mcp/jsonrpc.ts"
import { BROWSER_INSTRUCTIONS, McpServers } from "../mcp/McpServers.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Browsers } from "./Browsers.ts"
import { ChromeInstall } from "./ChromeInstall.ts"
import { isRecord, jsonText, nextEvent, pageOf, str } from "./cdp.ts"
import { navigate } from "./page.ts"
import { startChrome } from "./chrome.ts"

const PAGES: Readonly<Record<string, string>> = {
  "/": `<!doctype html><title>Form</title><h1>Sign up</h1><label>Name <input id="name"></label><button style="position:absolute;left:10px;top:200px;width:200px;height:60px" onclick="document.title = 'Hello ' + document.getElementById('name').value">Greet</button><a href="/second">Next page</a>`,
  "/second": "<!doctype html><title>Second</title><p>second page</p>",
  "/blank": `<!doctype html><title>Opener</title><a href="/second" target="_blank">New window</a>`,
  "/alert": `<!doctype html><title>Alerts</title><button onclick="alert('hi')">Alert</button><input id="field">`,
}

const site = Effect.acquireRelease(
  Effect.callback<{ readonly url: string; readonly close: () => void }>((resume) => {
    const server = createServer((req, res) => {
      const body = PAGES[req.url ?? "/"]
      res.writeHead(body === undefined ? 404 : 200, { "content-type": "text/html" }).end(body ?? "not found")
    })
    server.listen(0, "127.0.0.1", () => {
      const a = server.address()
      resume(Effect.succeed({ url: `http://127.0.0.1:${typeof a === "object" && a !== null ? a.port : 0}`, close: () => server.close() }))
    })
  }),
  (s) => Effect.sync(() => s.close()),
)

const TIMEOUT = 60_000
const boardLayer = (chromeBin = systemChrome ?? "") => TestBoard({ chromeBin, chromeSandbox: false }).pipe(Layer.provideMerge(NodeServices.layer))
type BoardEnv = Layer.Success<ReturnType<typeof boardLayer>> | Scope.Scope
type TestErr = object | string | void

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })
const JsonUnknown = Schema.fromJsonString(Schema.Unknown)
const decodeCmd = Schema.decodeUnknownOption(
  Schema.fromJsonString(Schema.Struct({ id: Schema.Int, method: Schema.String, params: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)) })),
)

const call = (agent: FakeAgent, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const r = yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: agent.run.id, server: "browser", tool, args }), "browser")
    if (!Schema.is(Said)(r)) return assert.fail("not a tool's result")
    const text = r.content.flatMap((c) => (Schema.is(TextPart)(c) ? [c.text] : [])).join("\n")
    return { text, error: r.isError === true, images: r.content.flatMap((c) => (Schema.is(ImagePart)(c) ? [c.mimeType] : [])) }
  })

const refOf = (outline: string, text: string) => {
  const line = outline.split("\n").find((l) => l.includes(text)) ?? assert.fail(`no ${text} in:\n${outline}`)
  return /\[ref=(e\d+)\]/u.exec(line)?.[1] ?? assert.fail(`no ref on: ${line}`)
}

const nextWhere = <A>(sock: FakeSocket, pick: (f: SentFrame) => A | undefined) =>
  Effect.gen(function* () {
    for (;;) {
      const hit = pick(yield* Queue.take(sock.sent))
      if (hit !== undefined) return hit
    }
  })
const nextJson = (sock: FakeSocket, type: string) =>
  nextWhere(sock, (f) => {
    const v: unknown = typeof f === "string" ? Option.getOrUndefined(Schema.decodeOption(JsonUnknown)(f)) : undefined
    return isRecord(v) && v["type"] === type ? v : undefined
  })
const nextFrame = (sock: FakeSocket) => nextWhere(sock, (f) => (f instanceof Uint8Array ? f : undefined))
const vp = (width: number, height: number) => ({ type: "viewport", width, height })
type ViewOpts = { readonly width: number; readonly height: number; readonly url: string | null }
const attach = (task: TaskId, kind: "view" | "desktop", opts: ViewOpts = { width: 640, height: 480, url: null }) =>
  Effect.gen(function* () {
    const [browsers, sock] = [yield* Browsers, yield* fakeSocket]
    const ticket = yield* browsers.ticket(task, kind)
    return { sock, ticket, fiber: yield* browsers.serve(ticket, opts, Effect.succeed(sock.socket)).pipe(Effect.scoped, Effect.forkChild) }
  })

const mkCtx = (url: string) =>
  Effect.gen(function* () {
    const [browsers, agent] = [yield* Browsers, yield* fakeAgent()]
    return { url, browsers, task: agent.run.task_id, go: (tool: string, args: unknown = {}) => call(agent, tool, args) }
  })
type Ctx = Effect.Success<ReturnType<typeof mkCtx>>
const withBrowser = (f: (ctx: Ctx) => Generator<Effect.Effect<unknown, TestErr, BoardEnv>, void, never>, chromeBin = systemChrome ?? "") =>
  Effect.scoped(Effect.flatMap(site, (s) => Effect.flatMap(mkCtx(s.url), (ctx) => Effect.gen(() => f(ctx))))).pipe(Effect.provide(boardLayer(chromeBin)))
const browserTest = (name: string, f: (ctx: Ctx) => Generator<Effect.Effect<unknown, TestErr, BoardEnv>, void, never>) =>
  it.live(name, () => withBrowser(f), TIMEOUT)

describe.skipIf(systemChrome === null)("a task's browser", () => {
  browserTest("tools open, read, act, handle dialogs/errors, and reopen after close", function* ({ url, browsers, task, go }) {
    const servers = yield* McpServers
    assert.deepStrictEqual([yield* servers.serves("browser"), servers.initializeResult("browser", "2025-06-18")["instructions"]], [true, BROWSER_INSTRUCTIONS])
    assert.isNull(yield* browsers.state(task))
    const opened = yield* go("navigate", { url })
    assert.isFalse(opened.error, opened.text)
    assert.include(opened.text, `The page is now Form (${url}/)`)
    const outline = (yield* go("snapshot")).text
    assert.include(outline, '- button "Greet"')
    assert.include((yield* go("type", { ref: refOf(outline, 'textbox "Name"'), text: "Ada" })).text, "Typed 3 characters")
    assert.include((yield* go("click", { ref: refOf(outline, 'button "Greet"') })).text, "The page is now Hello Ada")
    assert.include((yield* go("click", { ref: refOf(outline, 'link "Next page"') })).text, `The page is now Second (${url}/second)`)
    assert.include((yield* go("navigate", { go: "back" })).text, "The page is now Hello Ada")
    assert.deepStrictEqual(yield* go("evaluate", { expression: "1 + 1" }), { text: "2", error: false, images: [] })
    assert.deepStrictEqual((yield* go("screenshot")).images, ["image/png"])
    assert.isTrue((yield* go("navigate", { url: "file:///etc/passwd" })).error)
    assert.include((yield* go("click", { ref: "e999999" })).text, "take a new snapshot")
    assert.include((yield* go("press", { key: "Hyper+q" })).text, "isn't a key")
    const state = yield* browsers.state(task)
    assert.deepStrictEqual([state?.backend, state?.url, state?.title], ["headless", `${url}/`, "Hello Ada"])
    assert.include((yield* go("close")).text, "Closed")
    assert.isNull(yield* browsers.state(task))
    assert.include((yield* go("snapshot")).text, `Form (${url}/)`)
    yield* go("navigate", { url: `${url}/alert` })
    const alertOutline = (yield* go("snapshot")).text
    assert.include((yield* go("click", { ref: refOf(alertOutline, 'button "Alert"') })).text, "The page showed a dialog, which was accepted: alert: hi")
    assert.notInclude((yield* go("type", { ref: refOf(alertOutline, "textbox"), text: "x" })).text, "dialog")
    assert.isTrue((yield* go("navigate", { url: "http://127.0.0.1:2/" })).error)
    assert.strictEqual((yield* browsers.state(task))?.url, "http://127.0.0.1:2/")
  })

  browserTest("viewer frames, single-use ticket, mouse clicks, non-web blocking, and close/reconnect", function* ({ url, browsers, task, go }) {
    const { sock, fiber: viewer, ticket } = yield* attach(task, "view", { width: 640, height: 480, url })
    assert.deepStrictEqual(yield* nextJson(sock, "viewport"), vp(640, 480))
    const first = yield* nextFrame(sock)
    assert.deepStrictEqual([first[0], first[1]], [0xff, 0xd8])
    yield* sock.send('{"type":"ack"}')
    assert.strictEqual(
      (yield* Effect.flip(browsers.serve(ticket, { width: 1, height: 1, url: null }, Effect.succeed(sock.socket)).pipe(Effect.scoped)))._tag,
      "BrowserTicketInvalid",
    )
    yield* go("type", { ref: refOf((yield* go("snapshot")).text, 'textbox "Name"'), text: "Bo" })
    for (const a of ["down", "up"])
      yield* sock.send(`{"type":"mouse","action":"${a}","x":110,"y":230,"button":"left","buttons":${a === "down" ? 1 : 0},"clickCount":1,"modifiers":0}`)
    yield* sock.send('{"type":"ack"}')
    while ((yield* nextJson(sock, "page"))["title"] !== "Hello Bo") yield* sock.send('{"type":"ack"}')
    assert.strictEqual((yield* browsers.state(task))?.watching, 1)
    for (const bad of ["file:///etc/hostname", "chrome://version"]) {
      yield* sock.send(`{"type":"navigate","url":"${bad}"}`)
      assert.include(str(yield* nextJson(sock, "error"), "message"), "isn't a web address")
    }
    yield* go("close")
    assert.strictEqual(yield* nextWhere(sock, (f) => (Socket.isCloseEvent(f) ? f.code : undefined)), 1012)
    yield* Fiber.join(viewer)
    assert.strictEqual((yield* browsers.state(task))?.watching ?? 0, 0)
    const fresh = (yield* fakeAgent()).run.task_id
    const { sock: blank, fiber: bf } = yield* attach(fresh, "view", { width: 640, height: 480, url: "file:///etc/hostname" })
    yield* nextJson(blank, "viewport")
    assert.strictEqual((yield* browsers.state(fresh))?.url, "about:blank")
    yield* blank.hangUp
    yield* Fiber.join(bf)
    yield* go("navigate", { url: `${url}/second` })
    const { sock: again } = yield* attach(task, "view")
    const frame = yield* nextFrame(again)
    assert.deepStrictEqual([frame[0], frame[1], (yield* browsers.state(task))?.title], [0xff, 0xd8, "Second"])
    yield* again.hangUp
  })

  browserTest("desktop pane takes over the page, tells viewers, and falls back to headless", function* ({ url, browsers, task, go }) {
    yield* go("navigate", { url: `${url}/second` })
    const { sock: watcher, fiber: watching } = yield* attach(task, "view")
    yield* nextJson(watcher, "viewport")
    const desk = yield* startChrome({
      executable: systemChrome ?? "",
      profileDir: yield* (yield* FileSystem.FileSystem).makeTempDirectoryScoped(),
      sandbox: false,
      proxy: null,
    })
    const { targetId } = yield* desk.cdp.send("Target.createTarget", { url: "about:blank" })
    const sessionId = str(yield* desk.cdp.send("Target.attachToTarget", { targetId, flatten: true }), "sessionId")
    const pane = pageOf(desk.cdp, sessionId)
    yield* pane.send("Page.enable")
    yield* navigate(pane, `${url}/`)
    const loads = yield* pane.subscribe
    const { sock, fiber: attached } = yield* attach(task, "desktop", { width: 1, height: 1, url: null })
    yield* Effect.gen(function* () {
      const sub = yield* desk.cdp.subscribe
      yield* PubSub.take(sub).pipe(
        Effect.flatMap((e) => (e.sessionId === sessionId ? sock.send(jsonText({ method: e.method, params: e.params })) : Effect.void)),
        Effect.forever,
        Effect.forkScoped,
      )
      for (;;) {
        const f = yield* Queue.take(sock.sent)
        if (typeof f !== "string") continue
        const m = Option.getOrThrow(decodeCmd(f))
        const ans = yield* pane.send(m.method, m.params ?? {}).pipe(Effect.result)
        yield* sock.send(jsonText(ans._tag === "Success" ? { id: m.id, result: ans.success } : { id: m.id, error: { message: ans.failure.reason } }))
      }
    }).pipe(Effect.forkScoped)
    assert.deepStrictEqual(yield* nextJson(watcher, "desktop"), { type: "desktop" })
    yield* Fiber.join(watching)
    yield* nextEvent(pane, loads, (e) => e.method === "Page.loadEventFired", "15 seconds")
    const titleOf = () => pane.send("Runtime.evaluate", { expression: "document.title", returnByValue: true }).pipe(Effect.map((r) => r["result"]))
    assert.deepStrictEqual([yield* titleOf(), (yield* browsers.state(task))?.backend], [{ type: "string", value: "Second" }, "desktop"])
    assert.include((yield* go("navigate", { url: `${url}/` })).text, "(in the user's desktop app, beside the thread)")
    assert.deepStrictEqual(yield* titleOf(), { type: "string", value: "Form" })
    assert.include((yield* go("close")).text, "it's theirs to close")
    yield* sock.hangUp
    yield* Fiber.join(attached)
    assert.include((yield* go("snapshot")).text, `Form (${url}/)`)
    assert.strictEqual((yield* browsers.state(task))?.backend, "headless")
  })

  it.live(
    "a reap while Chrome is starting leaves that Chrome alone, and a desktop pane attaching meanwhile keeps its address",
    () =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem
        const dir = yield* fs.makeTempDirectoryScoped()
        execFileSync("mkfifo", [`${dir}/started`, `${dir}/go`])
        const bin = `${dir}/chrome`
        yield* fs.writeFileString(bin, `#!/bin/sh\necho started > ${dir}/started\nread line < ${dir}/go\nexec ${systemChrome ?? ""} "$@"\n`)
        yield* fs.chmod(bin, 0o755)
        return yield* withBrowser(function* ({ url, browsers, task, go }) {
          const fakeDesktop = (t: typeof task, pageUrl: string) =>
            Effect.gen(function* () {
              const { sock, fiber } = yield* attach(t, "desktop", { width: 1, height: 1, url: null })
              const navigated = yield* Deferred.make<void>()
              yield* Effect.gen(function* () {
                for (;;) {
                  const f = yield* Queue.take(sock.sent)
                  if (typeof f !== "string") continue
                  const m = Option.getOrThrow(decodeCmd(f))
                  yield* sock.send(jsonText({ id: m.id, result: {} }))
                  if (m.method === "Page.getFrameTree") {
                    yield* sock.send(jsonText({ method: "Page.frameNavigated", params: { frame: { id: "F", url: pageUrl } } }))
                    yield* Deferred.succeed(navigated, undefined)
                  }
                }
              }).pipe(Effect.forkScoped)
              yield* Deferred.await(navigated)
              return { sock, fiber }
            })
          const waitUrl = (t: typeof task, expected: string) =>
            Effect.gen(function* () {
              for (let i = 0; i < 100 && (yield* browsers.state(t))?.url !== expected; i++) yield* Effect.sleep("10 millis")
            })
          const opening = yield* browsers.page(task, url).pipe(Effect.forkChild)
          yield* fs.readFileString(`${dir}/started`)
          const reaping = yield* browsers.reap.pipe(Effect.forkChild)
          const other = (yield* fakeAgent()).run.task_id
          const otherPane = yield* fakeDesktop(other, "http://127.0.0.1:9/elsewhere")
          yield* waitUrl(other, "http://127.0.0.1:9/elsewhere")
          assert.deepStrictEqual([(yield* browsers.state(other))?.backend, (yield* browsers.state(other))?.url], ["desktop", "http://127.0.0.1:9/elsewhere"])
          yield* otherPane.sock.hangUp
          yield* Fiber.join(otherPane.fiber)

          const samePane = yield* fakeDesktop(task, `${url}/second`)
          yield* waitUrl(task, `${url}/second`)
          yield* fs.writeFileString(`${dir}/go`, "go\n")
          assert.strictEqual((yield* Fiber.join(opening)).backend, "desktop")
          yield* Fiber.join(reaping)
          assert.deepStrictEqual([(yield* browsers.state(task))?.backend, (yield* browsers.state(task))?.url], ["desktop", `${url}/second`])

          yield* samePane.sock.hangUp
          yield* Fiber.join(samePane.fiber)
          assert.strictEqual((yield* browsers.page(task)).backend, "headless")
          assert.deepStrictEqual([(yield* browsers.state(task))?.backend, (yield* browsers.state(task))?.url], ["headless", `${url}/second`])
          assert.include((yield* go("snapshot")).text, "Second")
        }, bin)
      }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
    TIMEOUT,
  )

  browserTest("two viewers follow size, and target=_blank opens in the same page", function* ({ url, browsers, task, go }) {
    yield* go("navigate", { url })
    const { sock: a } = yield* attach(task, "view", { width: 400, height: 700, url: null })
    assert.deepStrictEqual(yield* nextJson(a, "viewport"), vp(400, 700))
    const { sock: b } = yield* attach(task, "view", { width: 1200, height: 800, url: null })
    assert.deepStrictEqual([yield* nextJson(b, "viewport"), yield* nextJson(a, "viewport")], [vp(1200, 800), vp(1200, 800)])
    yield* a.send('{"type":"resize","width":500,"height":600}')
    assert.deepStrictEqual(yield* nextJson(b, "viewport"), vp(500, 600))
    yield* b.hangUp
    yield* go("navigate", { url: `${url}/blank` })
    yield* go("click", { ref: refOf((yield* go("snapshot")).text, 'link "New window"') })
    for (;;) {
      const p = yield* nextJson(a, "page")
      if (p["url"] === `${url}/second` && p["loading"] === false) break
    }
    assert.strictEqual(yield* browsers.openPages, 1)
    yield* a.hangUp
  })

  browserTest("non-web URL reported by desktop pane isn't kept", function* ({ browsers, task, go }) {
    const { sock: pane, fiber: attached } = yield* attach(task, "desktop", { width: 1, height: 1, url: null })
    for (;;) {
      const f = yield* Queue.take(pane.sent)
      if (typeof f !== "string") continue
      const m = Option.getOrThrow(decodeCmd(f))
      yield* pane.send(jsonText({ id: m.id, result: {} }))
      if (m.method === "Page.getFrameTree") {
        yield* pane.send(jsonText({ method: "Page.frameNavigated", params: { frame: { id: "F", url: "file:///etc/os-release" } } }))
        yield* pane.hangUp
        break
      }
    }
    yield* Fiber.join(attached)
    yield* go("snapshot")
    assert.strictEqual((yield* browsers.state(task))?.url, "about:blank")
  })
})

describe.skipIf(systemChrome === null)("SOCKS proxy (HE-67)", () => {
  browserTest("opens remote pages through proxy, loopback without, and follows proxy changes", function* ({ url, go }) {
    const echo = yield* hostEcho
    const [first, second] = [yield* fakeSocks(echo.port), yield* fakeSocks(echo.port)]
    const settings = yield* HostSettings
    yield* settings.update({ socks_proxy: first.url }).pipe(Effect.orDie)
    assert.include((yield* go("navigate", { url: "http://pr-3.preview.test/" })).text, "The page is now pr-3.preview.test")
    assert.include((yield* go("navigate", { url })).text, `The page is now Form (${url}/)`)
    assert.include((yield* go("navigate", { url: "http://pr-3.preview.test/" })).text, "The page is now pr-3.preview.test")
    assert.include(first.asked, "pr-3.preview.test:80")
    assert.isFalse(first.asked.some((a) => a.startsWith("127.0.0.1:")))
    yield* settings.update({ socks_proxy: second.url }).pipe(Effect.orDie)
    assert.include((yield* go("snapshot")).text, "pr-3.preview.test")
    assert.include(second.asked, "pr-3.preview.test:80")
  })
})

describe("pane framing (HE-71) & Chrome install", () => {
  const listener = HttpRouter.serve(BrowserRoute, { disableListenLog: true, disableLogger: true }).pipe(
    Layer.provideMerge(NodeHttpServer.layer(createServer, { port: 0, host: "127.0.0.1", websocket: websocketOptions })),
  )
  browserTest("oversized pane answer arrives in parts and agent snapshot gets all of it", function* ({ browsers, task, go }) {
    yield* Effect.gen(function* () {
      const server = yield* HttpServer.HttpServer
      const port = server.address._tag === "UnixPathAddress" ? 0 : server.address.port
      const ticket = yield* browsers.ticket(task, "desktop")
      const rows = Array.from({ length: 100_000 }, (_, i) => ({ nodeId: `r${i}`, ignored: true, role: { value: "row" }, name: { value: "x".repeat(150) } }))
      const tree = { nodes: [{ nodeId: "1", role: { value: "heading" }, name: { value: "The last row" } }, ...rows] }
      const ws = yield* Effect.acquireRelease(
        Effect.sync(() => new NodeWS.WebSocket(`ws://127.0.0.1:${port}/api/browser/${ticket}`)),
        (m) => Effect.sync(() => m.terminate()),
      )
      const tracking = yield* Deferred.make<void>()
      const sizes: Array<number> = []
      ws.on("message", (data: Uint8Array, binary: boolean) => {
        if (binary) return
        const m = Option.getOrThrow(decodeCmd(data.toString()))
        if (m.method === "Page.getFrameTree") Deferred.doneUnsafe(tracking, Effect.void)
        const text = jsonText({ id: m.id, result: m.method === "Accessibility.getFullAXTree" ? tree : {} })
        if (m.method === "Accessibility.getFullAXTree") sizes.push(text.length)
        for (const part of paneParts(text) ?? []) ws.send(part)
      })
      yield* Deferred.await(tracking)
      const got = yield* go("snapshot")
      assert.isAbove(sizes[0] ?? 0, MAX_MESSAGE)
      assert.include(got.text, 'heading "The last row"')
      assert.strictEqual(ws.readyState, NodeWS.WebSocket.OPEN)
    }).pipe(Effect.provide(listener))
  })

  const brokenInstall = TestBoard({
    chromeBin: null,
    chromeRelease: { version: "0", url: "http://127.0.0.1:2/chrome.zip", bytes: 1, sha256: "0", program: "chrome" },
  }).pipe(Layer.provideMerge(NodeServices.layer))
  it.live(
    "failed Chrome install backs off for five minutes",
    () =>
      Effect.gen(function* () {
        const install = yield* ChromeInstall
        assert.include((yield* Effect.flip(install.executable)).reason, "downloading")
        assert.include((yield* Effect.flip(install.executable)).reason, "tried again five minutes after it failed")
      }).pipe(Effect.provide(brokenInstall)),
    TIMEOUT,
  )
})
