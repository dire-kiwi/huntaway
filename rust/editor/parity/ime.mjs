// Types into huntaway-editor's title field in the browser (rust/web's ?page=inputs, built by rust/web/build.sh) the
// way an input method does, through Chromium's own IME events (CDP's Input.imeSetComposition and Input.insertText,
// which gpui_web's hidden <textarea> receives as compositionstart/update/end and input), and screenshots each step:
//
//   node rust/editor/parity/ime.mjs [--out <dir>]     (default $TMPDIR/inputs-ime)
//
// 1-typed.png "Hi " typed; 2-composing.png "ab" being composed (underlined); 3-committed.png "ä" committed in its
// place; 4-undone.png after Ctrl+Z (the composition undone with what it committed); 5-pasted.png after Ctrl+V of
// "pasted" (the browser's paste event); 6-selected.png after Ctrl+A, and Ctrl+C, whose copy it prints. It prints what
// the page's hidden textarea holds after each.
import fs from "node:fs"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { launchOptions } from "../../../scripts/ui-check.mjs"

const root = fileURLToPath(new URL("../../..", import.meta.url))
const args = process.argv.slice(2)
const out = args[0] === "--out" ? args[1] : path.join(process.env.TMPDIR || os.tmpdir(), "inputs-ime")
fs.mkdirSync(out, { recursive: true })

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".svg": "image/svg+xml" }
const server = http.createServer((req, res) => {
  const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "")
  const file = path.resolve(root, rel)
  if (!file.startsWith(root) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) return void res.writeHead(404).end()
  res.writeHead(200, { "content-type": TYPES[path.extname(file)] ?? "application/octet-stream" })
  fs.createReadStream(file).pipe(res)
})
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
const url = `http://127.0.0.1:${server.address().port}/rust/web/dist/index.html?page=inputs&state=empty`

const require = createRequire(path.join(root, "apps/web/"))
const { chromium } = require("playwright-core")
const browser = await chromium.launch({
  ...launchOptions(),
  args: ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=swiftshader", "--use-vulkan=swiftshader"],
})
try {
  const context = await browser.newContext({ viewport: { width: 760, height: 460 } })
  await context.grantPermissions(["clipboard-read", "clipboard-write"])
  const page = await context.newPage()
  page.on("pageerror", (e) => console.warn(`pageerror: ${e.message}`))
  await page.goto(url)
  await page.waitForFunction(() => document.body.dataset.drawn === "1")
  const cdp = await context.newCDPSession(page)
  const mirror = () => page.evaluate(() => document.querySelector("textarea")?.value ?? "(no textarea)")
  const shot = async (name) => {
    await page.waitForTimeout(300)
    await page.screenshot({ path: path.join(out, name), clip: { x: 30, y: 86, width: 440, height: 52 } })
    console.log(`${name}: the IME mirror holds ${JSON.stringify(await mirror())}`)
  }
  // The title field.
  await page.mouse.click(250, 112)
  await page.keyboard.type("Hi ")
  await shot("1-typed.png")
  await cdp.send("Input.imeSetComposition", { text: "a", selectionStart: 1, selectionEnd: 1 })
  await cdp.send("Input.imeSetComposition", { text: "ab", selectionStart: 2, selectionEnd: 2 })
  await shot("2-composing.png")
  await cdp.send("Input.insertText", { text: "ä" })
  await shot("3-committed.png")
  await page.keyboard.press("Control+z")
  await shot("4-undone.png")
  await page.evaluate(() => navigator.clipboard.writeText("pasted"))
  await page.keyboard.press("Control+v")
  await shot("5-pasted.png")
  // Copy: Ctrl+A, then Ctrl+C writes the selection with navigator.clipboard.
  await page.keyboard.press("Control+a")
  await page.keyboard.press("Control+c")
  await page.waitForTimeout(100)
  console.log(`copied: ${JSON.stringify(await page.evaluate(() => navigator.clipboard.readText()))}`)
  await shot("6-selected.png")
} finally {
  await browser.close()
  server.close()
}
