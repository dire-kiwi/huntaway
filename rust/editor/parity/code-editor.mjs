// The code editor typed into the same way on the React page (Monaco) and the GPUI page (huntaway-editor's CodeEditor),
// and the user's copy each kept compared (HE-141, G4.3): what Monaco's typing does (auto-indent, brackets and quotes
// closed and typed over, Tab and Shift+Tab, Home, a pair taken back by Backspace) is what the GPUI editor does, so the
// same keys keep the same file (`learning.saveFile`, read back with `learning.file`). Then the mouse rests on a name in
// each, and both pages are screenshotted with its hover open (hover-a.png, hover-b.png), the React one's text printed.
//
//   node rust/editor/parity/code-editor.mjs --env <test-server env> [--dist rust/web/dist] [--out <dir>]
//
// The server is one tests/parity/ui-seed-learning.sh made (its subject's guide has an editor on `repo:src/add.c` on its
// second page; clangd answers its hovers where it's installed). Exits 1 when the two copies differ.
import fs from "node:fs"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { launchOptions } from "../../../scripts/ui-check.mjs"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const args = process.argv.slice(2)
const arg = (name, dflt) => {
  const i = args.indexOf(name)
  return i >= 0 ? args[i + 1] : dflt
}
const envFile = arg("--env")
if (!envFile) throw new Error("usage: code-editor.mjs --env <test-server env file>")
const dist = path.resolve(arg("--dist", path.join(root, "rust/web/dist")))
const out = arg("--out", path.join(process.env.TMPDIR || os.tmpdir(), "code-editor-parity"))
fs.mkdirSync(out, { recursive: true })

const vars = {}
for (const line of fs.readFileSync(envFile, "utf8").split("\n")) {
  const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
  if (m) vars[m[1]] = m[2].trim()
}
const { HUNTAWAY_TEST_URL: url, HUNTAWAY_TEST_TOKEN: token, HUNTAWAY_TEST_PROJECT: project, HUNTAWAY_TEST_SUBJECT: subject } = vars
if (!subject) throw new Error(`${envFile} has no HUNTAWAY_TEST_SUBJECT: run tests/parity/ui-seed-learning.sh on it`)
const pagePath = `/p/${project}/learn/${subject}/guide/how-it-runs`
const file = { root: "repo", path: "src/add.c" }

async function rpc(tag, payload) {
  const r = await fetch(`${url}/api/rpc`, {
    method: "POST",
    headers: { "content-type": "application/ndjson", authorization: `Bearer ${token}` },
    body: `${JSON.stringify({ _tag: "Request", id: "1", tag, payload, headers: [] })}\n`,
  })
  const exit = JSON.parse((await r.text()).trim().split("\n").at(-1)).exit
  if (exit._tag !== "Success") throw new Error(`${tag}: ${JSON.stringify(exit.cause)}`)
  return exit.value
}

// B: rust/web/dist, any path the page.
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".svg": "image/svg+xml" }
const server = http.createServer((req, res) => {
  const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "")
  let f = path.resolve(dist, rel)
  if (!fs.existsSync(f) || fs.statSync(f).isDirectory()) {
    const own = path.resolve(dist, path.basename(rel))
    f = path.extname(rel) && fs.existsSync(own) ? own : path.resolve(dist, "index.html")
  }
  res.writeHead(200, { "content-type": TYPES[path.extname(f)] ?? "application/octet-stream" })
  fs.createReadStream(f).pipe(res)
})
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
const bBase = `http://127.0.0.1:${server.address().port}`

/**
 * The keys typed, after a click at the end of `return a + b;` (line 5), as a person types them: Monaco decides what a
 * key does from the line's tokens, which it works out a moment after a change, and keys sent at once outrun it (a `{`
 * typed then isn't closed).
 */
async function typeInto(page) {
  const slow = async (f) => {
    await f()
    await page.waitForTimeout(350)
  }
  const k = {
    press: (key) => slow(() => page.keyboard.press(key)),
    type: (text) => slow(() => page.keyboard.type(text, { delay: 150 })),
  }
  await k.press("End")
  await k.press("Enter")
  await k.type("if (a > b) {")
  await k.press("Enter")
  await k.type('puts("big");')
  await k.press("Enter")
  await k.type("x++;")
  await k.press("Home")
  await k.type("// ")
  await k.press("End")
  await k.press("Enter")
  await k.press("Shift+Tab")
  await k.type("y = [1, 2];")
  await k.press("Enter")
  await k.type("(")
  await k.press("Backspace")
  await k.press("Tab")
  await k.type("z;")
}

const require = createRequire(path.join(root, "apps/web/"))
const { chromium } = require("playwright-core")
const browser = await chromium.launch({
  ...launchOptions(),
  args: ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=swiftshader", "--use-vulkan=swiftshader"],
})
const copies = {}
try {
  for (const side of ["a", "b"]) {
    await rpc("learning.resetFile", { id: subject, file })
    const context = await browser.newContext({ viewport: { width: 1600, height: 900 } })
    await context.addInitScript(
      ([t, origin]) => {
        if (window === window.top && location.origin === origin) localStorage.setItem("ia.token", t)
      },
      [token, side === "a" ? new URL(url).origin : bBase],
    )
    const page = await context.newPage()
    page.on("pageerror", (e) => console.warn(`${side} pageerror: ${e.message}`))
    if (side === "a") {
      await page.goto(`${url}${pagePath}`)
      await page.locator("[data-testid=guide-editor] .view-lines").first().waitFor({ timeout: 30000 })
    } else {
      await page.goto(`${bBase}${pagePath}?server=${encodeURIComponent(url)}&token=${token}`)
      await page.waitForFunction(() => document.body.dataset.drawn === "1", null, { timeout: 60000 })
    }
    await page.waitForTimeout(2500)
    // The editor's line 5 (`    return a + b;`), past its end.
    await page.mouse.click(1000, 400)
    await typeInto(page)
    await page.waitForTimeout(1500)
    await page.screenshot({ path: path.join(out, `typed-${side}.png`) })
    const kept = await rpc("learning.file", { id: subject, file })
    copies[side] = kept.content
    console.log(`${side === "a" ? "Monaco" : "GPUI"}: edited=${kept.edited}\n${kept.content}`)
    // The hover over `add` on line 4, once the copy is put back.
    await rpc("learning.resetFile", { id: subject, file })
    await page.reload()
    if (side === "a") await page.locator("[data-testid=guide-editor] .view-lines").first().waitFor({ timeout: 30000 })
    else await page.waitForFunction(() => document.body.dataset.drawn === "1", null, { timeout: 60000 })
    await page.waitForTimeout(3000)
    await page.mouse.move(700, 381)
    await page.waitForTimeout(3000)
    await page.screenshot({ path: path.join(out, `hover-${side}.png`) })
    if (side === "a")
      console.log(`Monaco's hover: ${JSON.stringify(await page.evaluate(() => document.querySelector(".monaco-hover-content")?.innerText ?? null))}`)
    await context.close()
  }
} finally {
  await browser.close()
  server.close()
  await rpc("learning.resetFile", { id: subject, file }).catch(() => {})
}
if (copies.a === copies.b) console.log("the copies agree")
else {
  console.log("DIFFER")
  process.exitCode = 1
}
console.log(`screenshots in ${out}`)
