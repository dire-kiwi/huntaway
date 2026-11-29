#!/usr/bin/env node
// Screenshot the React web UI and the GPUI board (rust/web, HE-141) at the same size and scale, and diff them.
//
//   node scripts/ui-compare.mjs --env $TMPDIR/server-env [options]
//   node scripts/ui-compare.mjs --a <url> --b <url> [options]
//
// With --env (test-server.sh's output, as ui-check.mjs takes it), A is the server's web UI at --path, signed in, and B
// is the GPUI board from --dist (rust/web/dist, built by rust/web/build.sh), served on a free port on 127.0.0.1 and
// pointed at the same server (?server=…&token=…), so both draw the same tasks at the same time. --fixture shows B's
// bundled demo board instead (its times are relative to when it was captured, so they differ).
//
// Options:
//   --out <dir>          where a.png, b.png and diff.png go (default $TMPDIR/ui-compare)
//   --size <w>x<h>       the viewport, default 1600x900
//   --scale <n>          the device scale factor, default 1
//   --path <path>        A's page, default /
//   --tolerance <n>      how far apart (0-255, in any channel) two pixels may be and still match, default 24
//   --timeout <ms>       how long each page may take to settle, default 30000
//   --backend <name>     GPUI's renderer: webgpu or webgl (default: GPUI picks, WebGPU where the browser has it)
//   --chromium <path>    default $CHROMIUM, else /usr/bin/chromium, else Playwright's own (as ui-check.mjs)
//
// It prints the share of pixels that differ by more than the tolerance, overall and outside the text and icons A draws
// (which differ between any two rasterizers; what is left is layout, boxes and colours), and writes diff.png: A faded
// to grey, with the pixels that differ in red: dark red over text and icons, bright red elsewhere (brighter the further
// apart). Exits 1 if a page fails to load.
//
// Chromium runs headless with WebGPU on SwiftShader's Vulkan, so no GPU is needed; $UI_COMPARE_ARGS (space-separated)
// replaces its flags.

import fs from "node:fs"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { defaultChromium, launchOptions, readEnv } from "./ui-check.mjs"

const root = fileURLToPath(new URL("..", import.meta.url))

function parseArgs(argv) {
  const o = {
    out: path.join(process.env.TMPDIR || os.tmpdir(), "ui-compare"),
    size: "1600x900",
    scale: 1,
    path: "/",
    tolerance: 24,
    timeout: 30000,
    dist: path.join(root, "rust/web/dist"),
    chromium: defaultChromium(),
  }
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    const next = () => {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`)
      return argv[++i]
    }
    if (a === "--env") o.env = next()
    else if (a === "--a") o.a = next()
    else if (a === "--b") o.b = next()
    else if (a === "--dist") o.dist = next()
    else if (a === "--out") o.out = next()
    else if (a === "--size") o.size = next()
    else if (a === "--scale") o.scale = Number(next())
    else if (a === "--path") o.path = next()
    else if (a === "--tolerance") o.tolerance = Number(next())
    else if (a === "--timeout") o.timeout = Number(next())
    else if (a === "--backend") o.backend = next()
    else if (a === "--chromium") o.chromium = next()
    else if (a === "--fixture") o.fixture = true
    else if (a === "-h" || a === "--help") {
      const lines = fs
        .readFileSync(fileURLToPath(import.meta.url), "utf8")
        .split("\n")
        .slice(1)
      console.log(
        lines
          .slice(
            0,
            lines.findIndex((l) => !l.startsWith("//")),
          )
          .join("\n"),
      )
      process.exit(0)
    } else throw new Error(`unknown argument ${a}`)
  }
  if (!o.env && !(o.a && o.b)) throw new Error("pass --env <server env>, or --a <url> and --b <url> (see --help)")
  return o
}

function playwright() {
  for (const dir of ["apps/web/", ""]) {
    try {
      return createRequire(path.join(root, dir))("playwright-core")
    } catch {
      /* not installed there; try the next */
    }
  }
  throw new Error(`playwright-core isn't installed; run \`pnpm install\` in ${root}`)
}

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".svg": "image/svg+xml" }

/** Serves `dir` on a free port on 127.0.0.1; answers its URL and a function that stops it. */
async function serveStatic(dir) {
  if (!fs.existsSync(path.join(dir, "index.html"))) throw new Error(`${dir} has no index.html: run rust/web/build.sh first`)
  const server = http.createServer((req, res) => {
    const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "") || "index.html"
    const file = path.resolve(dir, rel)
    if (!file.startsWith(path.resolve(dir)) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404).end()
      return
    }
    res.writeHead(200, { "content-type": TYPES[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store" })
    fs.createReadStream(file).pipe(res)
  })
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve))
  return { url: `http://127.0.0.1:${server.address().port}/`, stop: () => new Promise((r) => server.close(r)) }
}

/** Screenshots until two in a row are the same (the page has settled: fonts, data, the canvas's first frames). */
async function settledShot(page, file, timeout, ready) {
  const deadline = Date.now() + timeout
  await ready(deadline)
  let last = null
  for (;;) {
    const shot = await page.screenshot({ animations: "disabled" })
    if (last && shot.equals(last)) {
      fs.writeFileSync(file, shot)
      return
    }
    if (Date.now() > deadline) {
      fs.writeFileSync(file, shot)
      console.warn(`  ${path.basename(file)}: still changing after ${timeout}ms; kept the last shot`)
      return
    }
    last = shot
    await page.waitForTimeout(300)
  }
}

/** Resizes `page`'s window until its viewport is `width` x `height` CSS pixels (for a page with no emulated viewport). */
async function fitWindow(page, width, height) {
  const cdp = await page.context().newCDPSession(page)
  const { windowId } = await cdp.send("Browser.getWindowForTarget")
  for (let i = 0; i < 5; i++) {
    const [w, h] = await page.evaluate(() => [innerWidth, innerHeight])
    if (w === width && h === height) return
    const { bounds } = await cdp.send("Browser.getWindowBounds", { windowId })
    await cdp.send("Browser.setWindowBounds", { windowId, bounds: { width: bounds.width + width - w, height: bounds.height + height - h } })
    await page.waitForTimeout(100)
  }
  throw new Error(`couldn't size the window to a ${width}x${height} viewport`)
}

function watchErrors(page, name) {
  page.on("pageerror", (e) => console.warn(`  ${name} pageerror: ${e.message}`))
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") console.warn(`  ${name} console.${m.type()}: ${m.text()}`)
  })
}

/** The share of pixels of A and B more than `tolerance` apart, and diff.png, worked out in the browser's own canvas. */
const dataUrl = (f) => `data:image/png;base64,${fs.readFileSync(f).toString("base64")}`
const percent = (n, of) => `${((100 * n) / of).toFixed(2)}%`

async function diff(browser, aFile, bFile, diffFile, tolerance, glyphs = [], scale = 1) {
  const page = await browser.newPage()
  const result = await page.evaluate(
    async ({ a, b, tol, boxes, k }) => {
      const [ia, ib] = await Promise.all(
        [a, b].map(
          (src) =>
            new Promise((resolve, reject) => {
              const img = new Image()
              img.addEventListener("load", () => resolve(img), { once: true })
              img.addEventListener("error", reject, { once: true })
              img.src = src
            }),
        ),
      )
      const w = Math.max(ia.width, ib.width)
      const h = Math.max(ia.height, ib.height)
      const pixels = (img) => {
        const c = new OffscreenCanvas(w, h)
        const ctx = c.getContext("2d")
        ctx.drawImage(img, 0, 0)
        return ctx.getImageData(0, 0, w, h).data
      }
      const pa = pixels(ia)
      const pb = pixels(ib)
      const out = new ImageData(w, h)
      // The pixels A draws text or icons on (padded by a pixel), in device pixels.
      const masked = new Uint8Array(w * h)
      for (const [x, y, rw, rh] of boxes) {
        const x0 = Math.max(0, Math.floor((x - 1) * k))
        const y0 = Math.max(0, Math.floor((y - 1) * k))
        const x1 = Math.min(w, Math.ceil((x + rw + 1) * k))
        const y1 = Math.min(h, Math.ceil((y + rh + 1) * k))
        for (let yy = y0; yy < y1; yy++) masked.fill(1, yy * w + x0, yy * w + x1)
      }
      let differ = 0
      let differOutside = 0
      let outside = 0
      for (let i = 0; i < pa.length; i += 4) {
        const d = Math.max(Math.abs(pa[i] - pb[i]), Math.abs(pa[i + 1] - pb[i + 1]), Math.abs(pa[i + 2] - pb[i + 2]), Math.abs(pa[i + 3] - pb[i + 3]))
        const grey = (pa[i] + pa[i + 1] + pa[i + 2]) / 3
        const inside = masked[i / 4]
        if (!inside) outside++
        if (d > tol) {
          differ++
          if (!inside) differOutside++
          // Over text or an icon in A: dark red; elsewhere bright red, the further apart the brighter.
          out.data.set(inside ? [110, 20, 30, 255] : [155 + Math.min(100, d), 30, 30, 255], i)
        } else {
          out.data.set([grey * 0.35, grey * 0.35, grey * 0.35, 255], i)
        }
      }
      const c = new OffscreenCanvas(w, h)
      c.getContext("2d").putImageData(out, 0, 0)
      const blob = await c.convertToBlob({ type: "image/png" })
      const bytes = new Uint8Array(await blob.arrayBuffer())
      let bin = ""
      for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
      return { differ, differOutside, outside, total: w * h, png: btoa(bin), size: [ia.width, ia.height, ib.width, ib.height] }
    },
    { a: dataUrl(aFile), b: dataUrl(bFile), tol: tolerance, boxes: glyphs, k: scale },
  )
  await page.close()
  fs.writeFileSync(diffFile, Buffer.from(result.png, "base64"))
  return result
}

async function main() {
  const o = parseArgs(process.argv.slice(2))
  const [width, height] = o.size.split("x").map(Number)
  fs.mkdirSync(o.out, { recursive: true })
  const env = o.env ? readEnv(o.env) : null
  const served = o.b ? null : await serveStatic(o.dist)
  const query = new URLSearchParams()
  if (env && !o.fixture) {
    query.set("server", env.url)
    query.set("token", env.token)
  }
  if (o.backend) query.set("backend", o.backend)
  const aUrl = o.a ?? env.url.replace(/\/+$/, "") + o.path
  const bUrl = o.b ?? `${served.url}${query.size ? `?${query}` : ""}`

  // WebGPU in headless Chromium on Linux, on SwiftShader's Vulkan (no GPU needed; with --disable-vulkan-surface the
  // canvas screenshots blank). $UI_COMPARE_ARGS (space-separated) replaces these flags.
  const args = process.env.UI_COMPARE_ARGS
    ? process.env.UI_COMPARE_ARGS.split(" ")
    : ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=swiftshader", "--use-vulkan=swiftshader"]
  if (o.scale !== 1) args.push(`--force-device-scale-factor=${o.scale}`, `--window-size=${width},${height}`)
  const browser = await playwright().chromium.launch({ ...launchOptions(o.chromium), args })
  const failed = []
  try {
    // A scale other than 1 is the browser's own (--force-device-scale-factor, with each window sized to the viewport), not
    // Playwright's emulation of it: under that, ResizeObserver's devicePixelContentBoxSize is in CSS pixels, and gpui_web
    // sizes its canvas from it, drawing the board at twice its size in a quarter of the page.
    const context = await browser.newContext(o.scale === 1 ? { viewport: { width, height } } : { viewport: null })
    if (env)
      await context.addInitScript(
        ([token, origin]) => {
          if (window !== window.top || location.origin !== origin) return
          try {
            // The key the web app reads its token from (as ui-check.mjs sets it).
            localStorage.setItem("ia.token", token)
          } catch {
            /* no storage */
          }
        },
        [env.token, new URL(env.url).origin],
      )

    const a = await context.newPage()
    watchErrors(a, "A")
    console.log(`A: ${aUrl}`)
    if (o.scale !== 1) await fitWindow(a, width, height)
    await a.goto(aUrl)
    await settledShot(a, path.join(o.out, "a.png"), o.timeout, async () => {
      await a.waitForLoadState("networkidle").catch(() => {})
      await a.evaluate(() => document.fonts.ready)
    }).catch((e) => failed.push(`A: ${e.message}`))
    // Where A draws text and icons: their pixels differ with any two rasterizers, so the mismatch is also given without
    // them (what's left is layout, boxes and colours).
    const glyphs = await a
      .evaluate(() => {
        const rects = []
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT)
        const range = document.createRange()
        for (let n = walker.nextNode(); n; n = walker.nextNode()) {
          if (!n.textContent.trim()) continue
          range.selectNodeContents(n)
          for (const r of range.getClientRects()) rects.push([r.x, r.y, r.width, r.height])
        }
        for (const el of document.querySelectorAll("svg, img, input")) {
          const r = el.getBoundingClientRect()
          // An input's placeholder: its box less its border.
          if (el.tagName === "INPUT") rects.push([r.x + 2, r.y + 2, r.width - 4, r.height - 4])
          else rects.push([r.x, r.y, r.width, r.height])
        }
        return rects.filter(([, , w, h]) => w > 0 && h > 0)
      })
      .catch(() => [])

    const b = await context.newPage()
    watchErrors(b, "B")
    console.log(`B: ${bUrl.replace(/token=[^&]+/, "token=…")}`)
    if (o.scale !== 1) await fitWindow(b, width, height)
    await b.goto(bUrl)
    await settledShot(b, path.join(o.out, "b.png"), o.timeout, async (deadline) => {
      // The GPUI board marks the body once it has drawn its data (rust/web); then two frames for it to be presented.
      await b.waitForFunction(() => document.body.dataset.drawn === "1", null, { timeout: Math.max(1, deadline - Date.now()) })
      await b.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))
    }).catch((e) => failed.push(`B: ${e.message}`))
    if (failed.length) throw new Error(failed.join("\n"))

    const r = await diff(browser, path.join(o.out, "a.png"), path.join(o.out, "b.png"), path.join(o.out, "diff.png"), o.tolerance, glyphs, o.scale)
    if (r.size[0] !== r.size[2] || r.size[1] !== r.size[3]) console.warn(`  the shots differ in size: A ${r.size[0]}x${r.size[1]}, B ${r.size[2]}x${r.size[3]}`)
    console.log(`mismatch: ${percent(r.differ, r.total)} (${r.differ} of ${r.total} pixels, tolerance ${o.tolerance})`)
    console.log(`  outside text and icons: ${percent(r.differOutside, r.outside)} (${r.differOutside} of ${r.outside} pixels)`)
    console.log(`wrote ${path.join(o.out, "a.png")}, b.png, diff.png`)
  } finally {
    await browser.close()
    await served?.stop()
  }
}

main().catch((e) => {
  console.error(e.message)
  process.exit(1)
})
