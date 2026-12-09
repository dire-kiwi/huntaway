// The GPUI page's own guards (HE-141, docs/plan/rust/02-ui.md, the browser's side): only its own host gets the board's
// token, whatever a link's `?server=` says; its links open in a new tab with no opener and no referrer; and where it
// can't draw it says so, with the way back to the classic board. The React app has nothing of this to check: it talks
// to its own origin only and its links are `rel="noopener noreferrer"`. GPUI pairings only.
import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import http from "node:http"
import { brotliDecompressSync, gunzipSync } from "node:zlib"
import { afterAll, beforeAll, describe, test } from "vite-plus/test"
import { eventually, seedBoard, startServer, UI, withBrowser } from "./harness.mjs"

/** What another server was asked: a link's `?server=` points the page at it. */
const asked = []
let server, other, otherUrl, board

/**
 * The other server hands out a token of its own (`public.openToken`), as one that wants the page signed in to it: its
 * answers to what the page sends (NDJSON, over HTTP or its websocket).
 */
const answers = (body) =>
  body
    .split("\n")
    .filter(Boolean)
    .map((l) => JSON.parse(l))
    .filter((m) => m._tag === "Request" && m.tag === "public.openToken")
    .map((m) => `${JSON.stringify({ _tag: "Exit", requestId: m.id, exit: { _tag: "Success", value: { token: "theirs-too" } } })}\n`)
    .join("")

beforeAll(async () => {
  if (UI !== "gpui") return
  server = startServer()
  board = await seedBoard(server, [{ title: "Read the docs", description: "See [the docs](https://example.com/docs) first." }])
  other = http.createServer((req, res) => {
    let body = ""
    req.on("data", (c) => (body += c))
    req.on("end", () => {
      asked.push({ method: req.method, url: req.url, authorization: req.headers.authorization ?? "", body })
      const cors = {
        "access-control-allow-origin": "*",
        "access-control-allow-headers": "content-type, authorization",
        "access-control-allow-methods": "POST",
      }
      if (req.method === "POST") res.writeHead(200, { ...cors, "content-type": "application/ndjson" }).end(answers(body))
      else res.writeHead(204, cors).end()
    })
  })
  // Its websocket (RFC 6455, as little of it as the page's messages need: whole text frames).
  other.on("upgrade", (req, socket) => {
    asked.push({ method: "UPGRADE", url: req.url, authorization: req.headers.authorization ?? "", body: "" })
    const accept = createHash("sha1").update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64")
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`)
    socket.on("error", () => {})
    let buf = Buffer.alloc(0)
    socket.on("data", (chunk) => {
      buf = Buffer.concat([buf, chunk])
      for (;;) {
        if (buf.length < 2) return
        let [len, at] = [buf[1] & 0x7f, 2]
        if (len === 126) [len, at] = buf.length < 4 ? [Infinity, 0] : [buf.readUInt16BE(2), 4]
        else if (len === 127) [len, at] = buf.length < 10 ? [Infinity, 0] : [Number(buf.readBigUInt64BE(2)), 10]
        const end = at + 4 + len
        if (buf.length < end) return
        const mask = buf.subarray(at, at + 4)
        const data = Buffer.from(buf.subarray(at + 4, end)).map((b, i) => b ^ mask[i % 4])
        const op = buf[0] & 0x0f
        buf = buf.subarray(end)
        if (op === 8) {
          socket.end()
          return
        }
        if (op !== 1 && op !== 2) continue
        const text = Buffer.from(data).toString()
        asked.push({ method: "MESSAGE", url: req.url, authorization: "", body: text })
        const reply = Buffer.from(answers(text))
        if (reply.length)
          socket.write(Buffer.concat([Buffer.from(reply.length < 126 ? [0x81, reply.length] : [0x81, 126, reply.length >> 8, reply.length & 255]), reply]))
      }
    })
  })
  await new Promise((resolve) => other.listen(0, "127.0.0.1", resolve))
  otherUrl = `http://127.0.0.1:${other.address().port}`
})
afterAll(async () => {
  server?.stop()
  await new Promise((resolve) => (other ? other.close(resolve) : resolve()))
})

// The page failing to reach the other server is the browser's console error, not the page's.
const otherErrors = () => [new RegExp(`127\\.0\\.0\\.1:${other.address().port}`), /net::ERR_|Failed to load resource|Content Security Policy/]

/** A file of the board's as a browser that takes `encoding` gets it: its headers, and its bytes as they came. */
const sent = (path, encoding) =>
  new Promise((resolve, reject) => {
    http
      .get(`${server.url}${path}`, { headers: { "accept-encoding": encoding } }, (res) => {
        const chunks = []
        res.on("data", (c) => chunks.push(c))
        res.on("end", () => resolve({ headers: res.headers, body: Buffer.concat(chunks) }))
        res.on("error", reject)
      })
      .on("error", reject)
  })

describe.skipIf(UI !== "gpui")("the GPUI page", () => {
  test("its wasm and scripts come compressed", async () => {
    const types = { "/huntaway_web_bg.wasm": "application/wasm", "/huntaway_web.js": "text/javascript; charset=utf-8" }
    for (const [path, type] of Object.entries(types)) {
      const plain = await sent(path, "identity")
      assert.equal(plain.headers["content-encoding"], undefined)
      for (const [encoding, decode] of Object.entries({ br: brotliDecompressSync, gzip: gunzipSync })) {
        const { headers, body } = await sent(path, encoding)
        // rust/web/build.sh writes the compressed files (not with --debug).
        assert.equal(headers["content-encoding"], encoding, `${path} as ${encoding}`)
        assert.equal(headers["content-type"], type)
        assert.ok(body.length < plain.body.length / 2, `${path} as ${encoding}: ${body.length} of ${plain.body.length} bytes`)
        assert.ok(decode(body).equals(plain.body), `${path} as ${encoding} is another file`)
      }
    }
  })

  test("a link's ?server= of another host gets nothing, and the board is its own host's", async () => {
    asked.length = 0
    await withBrowser(server, { allowErrors: otherErrors() }, async ({ page }) => {
      await page.goto(`${server.url}/?server=${encodeURIComponent(otherUrl)}`)
      // Signed in to its own host: the board loaded and live.
      await page.waitForFunction(() => Number(document.body.dataset.updates) > 0, null, { timeout: 30000 })
      assert.deepEqual(asked, [])
      assert.equal(await page.evaluate(() => localStorage.getItem("ia.token")), server.token)
    })
  })

  test("with its own ?token= another server gets only that one, and what it hands out isn't kept", async () => {
    asked.length = 0
    await withBrowser(server, { allowErrors: otherErrors() }, async ({ page }) => {
      const answer = await Object.getPrototypeOf(page).goto.call(page, `${server.url}/?server=${encodeURIComponent(otherUrl)}&token=for-them`)
      if (answer?.headers()["content-security-policy"]?.includes("connect-src 'self'")) {
        // A host that serves the build as the GPUI one: the browser lets the page reach no other server at all.
        await page.waitForFunction(() => document.body.dataset.a11y !== undefined || document.querySelector("canvas"))
        assert.deepEqual(asked, [])
      } else {
        // Served as its only build (`--ui-dir`): the page talks to that server, with that token alone.
        await eventually(
          () =>
            assert.ok(
              asked.some((a) => a.body.includes("public.openToken")),
              JSON.stringify(asked),
            ),
          30000,
        )
        assert.ok(asked.some((a) => a.body.includes("Bearer for-them")))
        // What it handed out is what the page uses with it from then on.
        await eventually(() => assert.ok(asked.some((a) => a.body.includes("Bearer theirs-too"))), 30000)
      }
      for (const a of asked) assert.ok(!`${a.authorization}${a.body}`.includes(server.token), JSON.stringify(a))
      // The token this browser keeps for its own host is as it was, and the URL no longer has the other's.
      assert.equal(await page.evaluate(() => localStorage.getItem("ia.token")), server.token)
      assert.ok(!page.url().includes("token="), page.url())
    })
  })

  test("a link opens in a new tab with no opener and no referrer", async () => {
    await withBrowser(server, {}, async ({ page, context }) => {
      await context.addInitScript(() => {
        window.opened = []
        window.open = (...args) => {
          window.opened.push(args)
          return null
        }
      })
      await page.goto(`${server.url}/t/${board.tasks[0].key}`)
      await page.getByText("the docs", { exact: true }).click()
      await eventually(async () => assert.deepEqual(await page.evaluate(() => window.opened), [["https://example.com/docs", "_blank", "noopener,noreferrer"]]))
    })
  })

  test("a browser that can't draw it is told so, and offered the classic board where the host has it", async () => {
    await withBrowser(server, { allowErrors: [/can't draw the board/] }, async ({ page, context }) => {
      // Neither WebGPU nor WebGL2 (nor any other canvas context: nothing else on the page asks for one).
      await context.addInitScript(() => {
        Object.defineProperty(Navigator.prototype, "gpu", { get: () => undefined, configurable: true })
        HTMLCanvasElement.prototype.getContext = () => null
      })
      // Not the harness's goto, which waits for the board's mirror.
      const answer = await Object.getPrototypeOf(page).goto.call(page, `${server.url}/`)
      const alert = page.getByRole("alert")
      await alert.getByText("This browser can't draw the board.").waitFor()
      assert.equal(await page.locator("canvas").count(), 0)
      const builds = (answer?.headers()["x-huntaway-ui-builds"] ?? "").split(",")
      if (!builds.includes("react")) {
        await alert.getByRole("button", { name: "Reload" }).waitFor()
        assert.equal(await alert.getByRole("button", { name: "Use the classic board" }).count(), 0)
        return
      }
      await Promise.all([page.waitForEvent("load"), alert.getByRole("button", { name: "Use the classic board" }).click()])
      const cookie = (await context.cookies(server.url)).find((c) => c.name === "huntaway_ui")
      assert.equal(cookie?.value, "react")
      assert.equal(cookie?.path, "/")
    })
  })
})
