import { createServer } from "node:http"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Schema, type Scope } from "effect"
import { Base64 } from "effect/encoding"
import { SecureRandom } from "effect/crypto"
import { CallId } from "@huntaway/contracts"
import { fakeAgent, systemChrome, TestBoard, type FakeAgent } from "@huntaway/testing"
import { htmlRenderAttachment } from "@huntaway/shared"
import { callResult } from "../mcp/jsonrpc.ts"
import { McpServers } from "../mcp/McpServers.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Attachments } from "../tasks/Attachments.ts"
import { SHOWN } from "./HtmlRender.ts"

const counter = Effect.acquireRelease(
  Effect.callback<{ readonly url: string; readonly hits: Array<string>; readonly close: () => void }>((resume) => {
    const hits: Array<string> = []
    const server = createServer((req, res) => {
      hits.push(req.url ?? "")
      res.writeHead(200, { "content-type": "text/html" }).end("<!doctype html><title>Got it</title><p>got it</p>")
    })
    server.listen(0, "127.0.0.1", () => {
      const a = server.address()
      resume(Effect.succeed({ url: `http://127.0.0.1:${typeof a === "object" && a !== null ? a.port : 0}`, hits, close: () => server.close() }))
    })
  }),
  (s) => Effect.sync(() => s.close()),
)

const board = TestBoard({ chromeBin: systemChrome ?? "", chromeSandbox: false }).pipe(Layer.provideMerge(NodeServices.layer))
type BoardEnv = Layer.Success<typeof board> | Scope.Scope

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })
const bytesOf = (b64: string) => Base64.decode(b64).pipe((r) => (r._tag === "Success" ? r.success : new Uint8Array()))
const PNG = bytesOf("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")

const call = (agent: FakeAgent, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const r = yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: agent.run.id, server: "huntaway", tool, args }), "huntaway")
    if (!Schema.is(Said)(r)) return assert.fail("not a tool's result")
    return {
      text: r.content.flatMap((c) => (Schema.is(TextPart)(c) ? [c.text] : [])).join("\n"),
      error: r.isError === true,
      images: r.content.filter(Schema.is(ImagePart)),
    }
  })

type Go = (tool: string, args: unknown) => ReturnType<typeof call>
const htmlTest = (
  name: string,
  f: (go: Go, dir: string) => Generator<Effect.Effect<unknown, object | string | void, BoardEnv>, void, never>,
  timeout = 60_000,
) =>
  it.live(
    name,
    () =>
      Effect.gen(function* () {
        const [agent, fs] = [yield* fakeAgent(), yield* FileSystem.FileSystem]
        const dir = yield* fs.makeTempDirectoryScoped()
        yield* fs.writeFile(`${dir}/shot.png`, PNG)
        return yield* Effect.gen(() => f((tool, args) => call(agent, tool, args), dir))
      }).pipe(Effect.scoped, Effect.provide(board)),
    timeout,
  )

describe("html_render", () => {
  htmlTest("keeps the page as an attachment with inlined images, and refuses viewport sizing or bad images", function* (go, dir) {
    yield* (yield* FileSystem.FileSystem).writeFileString(`${dir}/key.png`, "-----BEGIN OPENSSH PRIVATE KEY-----")
    assert.includeMembers(
      (yield* (yield* McpServers).tools("huntaway", "thread")).map((t) => t.name),
      ["html_preview", "html_render"],
    )
    const said = yield* go("html_render", { title: "Shots", html: `<h2>Shots</h2><img src="${dir}/shot.png">`, height: 120 })
    assert.isFalse(said.error, said.text)
    assert.include(said.text, SHOWN)
    const kept = htmlRenderAttachment(said.text) ?? assert.fail(`no attachment in: ${said.text}`)
    assert.strictEqual(kept.name, "Shots.html")
    const page = new TextDecoder().decode(bytesOf((yield* (yield* Attachments).get(kept.id, kept.name)).data))
    assert.include(page, '<img src="data:image/png;base64,iVBORw0KGgo')
    assert.notInclude(page, dir)
    const tall = yield* go("html_render", { title: "Tall", html: "<style>main{height:100vh}</style><main>x</main>" })
    const key = yield* go("html_render", { title: "Key", html: `<img src="${dir}/key.png"><img src="${dir}/gone.png">` })
    assert.deepStrictEqual([tall.error, key.error], [true, true])
    assert.include(tall.text, "viewport height unit (100vh)")
    assert.include(key.text, `${dir}/key.png, ${dir}/gone.png`)
  })
})

describe.skipIf(systemChrome === null)("html_preview", () => {
  htmlTest(
    "loads in theme with height, console, CSP-allowed features, and blocks external navigation/dialogs",
    function* (go, dir) {
      const html =
        '<div style="height:300px;background:var(--panel)">x</div>' +
        "<script>console.log('bg', getComputedStyle(document.documentElement).getPropertyValue('--bg')); console.warn('careful'); undefinedThing()</script>" +
        '<img style="position:absolute;top:0" src="https://example.com/remote.png">'
      const said = yield* go("html_preview", { html, width: 400 })
      assert.isFalse(said.error, said.text)
      assert.deepStrictEqual([said.images.length, said.images[0]?.mimeType], [1, "image/png"])
      for (const part of ["Width 400px; the page is 300px tall", "[log] bg #0b0b0e", "[warning] careful"]) assert.include(said.text, part)
      assert.match(said.text, /\[exception\] ReferenceError: undefinedThing is not defined/)
      assert.match(said.text, /\[error\] .*remote\.png/)
      assert.isTrue((yield* go("html_preview", { html: "<div style='height:50svh'></div>" })).error)

      const allowed = yield* go("html_preview", {
        html:
          `<img src="${dir}/shot.png" onload="console.log('image loaded')" onerror="console.log('image FAILED')">` +
          "<script>console.log('eval', eval('1 + 1'))</script>" +
          "<script>const w = new Worker(URL.createObjectURL(new Blob(['postMessage(6 * 7)']))); w.onmessage = (e) => console.log('worker', e.data)</script>",
      })
      assert.isFalse(allowed.error, allowed.text)
      for (const part of ["[log] image loaded", "[log] eval 2", "[log] worker 42"]) assert.include(allowed.text, part)
      assert.notInclude(allowed.text, "violates")

      const site = yield* counter
      for (const way of [
        `<script>location = "${site.url}/location?d=secret"</script>`,
        `<script>top.location = "${site.url}/top"</script>`,
        `<script>window.open("${site.url}/open")</script>`,
        `<meta http-equiv="refresh" content="0;url=${site.url}/refresh">`,
        `<iframe src="${site.url}/frame"></iframe>`,
      ]) {
        const res = yield* go("html_preview", { html: `<p style="margin:0;height:50px">hi</p>${way}` })
        assert.isFalse(res.error, res.text)
      }
      const alerted = yield* go("html_preview", { html: '<p style="margin:0;height:50px">hi</p><script>alert("x"); console.log("after")</script>' })
      assert.isFalse(alerted.error, alerted.text)
      assert.include(alerted.text, "the page is 50px tall")
      assert.include(alerted.text, "[log] after")
      yield* Effect.sleep("500 millis")
      assert.deepStrictEqual(site.hits, [])
    },
    90_000,
  )
})
