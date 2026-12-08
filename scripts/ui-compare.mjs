#!/usr/bin/env node
// Screenshot the React web UI and the GPUI board (rust/web, HE-141) at the same size and scale, and diff them.
//
//   node scripts/ui-compare.mjs --env $TMPDIR/server-env [options]
//   node scripts/ui-compare.mjs --a <url> --b <url> [options]
//   node scripts/ui-compare.mjs --env $TMPDIR/server-env --cases tests/parity/ui-cases.json [--only <regex>] [options]
//
// With --env (test-server.sh's output, as ui-check.mjs takes it), A is the server's web UI at --path, signed in, and B
// is the GPUI board from --dist (rust/web/dist, built by rust/web/build.sh), served on a free port on 127.0.0.1 and
// pointed at the same server (?server=…&token=…), so both draw the same tasks at the same time. --fixture shows B's
// bundled demo board instead (`?fixture=1`; its times are relative to when it was captured, so they differ). A is opened
// with the `huntaway_ui=react` cookie, as the server serves the GPUI build at / to a page without it (G6.3).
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
//   --touch              a phone's touch screen on both pages (Playwright's hasTouch and isMobile: pointer: coarse,
//                        hover: none, overlay scrollbars), as a screen's `touch: true`
//
// It prints the share of pixels that differ by more than the tolerance, overall and outside the text and icons A draws
// (which differ between any two rasterizers; what is left is layout, boxes and colours), and writes diff.png: A faded
// to grey, with the pixels that differ in red: dark red over text and icons, bright red elsewhere (brighter the further
// apart). Exits 1 if a page fails to load.
//
// --cases <file> compares several screens, each in a browser of its own, into <out>/<screen>/{a,b,diff}.png, prints a
// table of them (also <out>/table.md) and exits 1 when a screen's mismatch is over its threshold (or a page fails). The
// file is {"screens": [screen...]}; a screen is {name, path (A's page, default /), query (more of B's query string, as
// an object: now, backend…), size (default 1600x900), scale (default 1), threshold (the most mismatch, in percent),
// outside (optional: the most mismatch outside text and icons, in percent), why (what the numbers were measured at),
// storage and session (optional: localStorage and sessionStorage keys set on both pages before they load), actions
// (optional: what to do on both pages before the shot, by position: [{move: [x, y]}, {click: [x, y]}, {rclick: [x, y]},
// {drag: [x1, y1, x2, y2]}, {type: "text"}, {press: "Key"}, {wait: ms}, {deploy: "new"}, {reject: {_tag…}}])}. B is at the
// screen's path too. `deploy` has the page's host serve another build of its UI from then, and the page look at it;
// `reject` is a call's failure in the page that nobody catches.
// A screen's `answers` ({method: {field: value…}}) is put over what the server answers to a method, on both pages.
// A screen's `touch: true` opens both pages as a phone's touch screen (hasTouch, isMobile: `pointer: coarse` and `hover:
// none` match, scrollbars overlay the page) and moves the mouse off the page after each action, as no finger hovers.
// A screen's `mask` (CSS selectors on A) leaves those elements' boxes out of the comparison altogether, on both shots: what
// neither page draws itself, such as the browser's stream of the host's page.
// --only <regex> runs the screens whose name matches. A threshold only goes down (docs/plan/rust/03-testing.md).
// A screen can also have `clip`, a CSS selector on A: only that element of A is compared, and B's page is sized to it (a
// part of a page drawn on its own, e.g. the thread at `?page=thread`); `replay`, done on both pages before the shot:
// "click <text>" clicks the middle of the first element of A whose text has <text> (`click "<text>"`: whose text is
// exactly <text>), or whose label or title is it, and
// B at the same point (relative to the clip), so a click on B lands where B's layout should have it; "wheel <dy>"
// scrolls by <dy> CSS pixels with the mouse over the middle of the clip (or the page); and `steps`, ui-check.mjs's steps
// (click, type, press…) run on the React page only, after opening its path, and `seed`, the script that made its data.
// `${NAME}` in a screen's path (or a query value) is the env file's `export NAME=…`: what a seed script made (a subject's
// id, ui-seed-learning.sh's HUNTAWAY_TEST_SUBJECT).
//
// Chromium runs headless with WebGPU on SwiftShader's Vulkan, so no GPU is needed; $UI_COMPARE_ARGS (space-separated)
// replaces its flags. Its fontconfig (<out>/fonts.conf, over $FONTCONFIG_FILE or the system's) resolves the React page's
// sans-serif to Liberation Sans, which the GPUI page bundles, so the machine's own sans doesn't count.

import fs from "node:fs"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"
import { defaultChromium, launchOptions, open, readEnv } from "./ui-check.mjs"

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
    else if (a === "--touch") o.touch = true
    else if (a === "--cases") o.cases = next()
    else if (a === "--only") o.only = new RegExp(next())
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
  if (o.cases && !o.env) throw new Error("--cases needs --env: each screen's pages are the server's (see --help)")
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

/**
 * How Chromium rasterizes the React page's glyphs, assigned to every font after the system's rules: grey anti-aliasing,
 * slight hinting, no LCD subpixel colours. The thresholds were measured so (Arch's defaults). GitHub's Ubuntu runners
 * turn subpixel `rgba` on, which draws every glyph of the React page with colour fringes the GPUI page (grey, its own
 * rasterizer) never has: 35 of 61 screens of a shard went over their threshold by text alone (guide 6.7% → 11.7%).
 */
const RENDERING = {
  antialias: "<bool>true</bool>",
  hinting: "<bool>true</bool>",
  hintstyle: "<const>hintslight</const>",
  autohint: "<bool>false</bool>",
  rgba: "<const>none</const>",
  lcdfilter: "<const>lcddefault</const>",
  embolden: "<bool>false</bool>",
}

/**
 * A fontconfig file for the browser: the system's, with the sans-serif families the React page falls back to (it asks
 * for Inter, which it doesn't bundle, then the system's sans) resolved to Liberation Sans, which the GPUI page bundles
 * (rust/widgets/assets/fonts). Without it the React page draws in whatever sans the machine has (DejaVu Sans on Ubuntu, so on
 * GitHub's runners): Adwaita Sans in its place took the board from 1.64% to 2.22%. Answers its path, in `dir`.
 * It also pins how Chromium rasterizes the React page's glyphs (RENDERING), whatever the system's fontconfig says.
 */
function fontsConf(dir) {
  const system = process.env.FONTCONFIG_FILE || "/etc/fonts/fonts.conf"
  const families = ["Inter", "sans-serif", "sans", "system-ui", "ui-sans-serif"]
  const fonts = path.join(root, "rust/widgets/assets/fonts")
  // A wrong path here passes on a machine with Liberation Sans installed and fails on one without (GitHub's runners).
  if (!fs.existsSync(path.join(fonts, "LiberationSans-Regular.ttf"))) throw new Error(`${fonts} has no Liberation Sans`)
  const file = path.join(dir, "fonts.conf")
  fs.writeFileSync(
    file,
    `<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">${system}</include>
  <dir>${fonts}</dir>
${families
  .map(
    (f) => `  <match target="pattern">
    <test qual="any" name="family"><string>${f}</string></test>
    <edit name="family" mode="prepend_first" binding="strong"><string>Liberation Sans</string></edit>
  </match>`,
  )
  .join("\n")}
  <match target="font">
${Object.entries(RENDERING)
  .map(([name, value]) => `    <edit name="${name}" mode="assign">${value}</edit>`)
  .join("\n")}
  </match>
</fontconfig>
`,
  )
  return file
}

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".svg": "image/svg+xml" }

/** Serves `dir` on a free port on 127.0.0.1; answers its URL and a function that stops it. */
async function serveStatic(dir) {
  if (!fs.existsSync(path.join(dir, "index.html"))) throw new Error(`${dir} has no index.html: run rust/web/build.sh first`)
  const server = http.createServer((req, res) => {
    const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "") || "index.html"
    let file = path.resolve(dir, rel)
    // The board's routes are the page's (a screen's `path`): a path that's no file is the page, and a file asked for
    // relative to such a path (`/p/x/huntaway_web.js`) is the build's.
    if (!fs.existsSync(file)) {
      const own = path.resolve(dir, path.basename(rel))
      file = path.extname(rel) && fs.existsSync(own) ? own : path.resolve(dir, "index.html")
    }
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

/**
 * Runs a screen's actions on a page: the same on both, by position, as the GPUI page has no DOM to find things in. One
 * is {move: [x, y]}, {click: [x, y]}, {rclick: [x, y]}, {drag: [x1, y1, x2, y2]} (a press, a move in steps and a
 * release), {type: "text"}, {press: "Key"} or {wait: ms}; each is given a moment to be drawn.
 */
async function runActions(page, steps = []) {
  for (const s of steps) {
    if (s.move) await page.mouse.move(...s.move)
    else if (s.click) await page.mouse.click(...s.click)
    else if (s.rclick) await page.mouse.click(...s.rclick, { button: "right" })
    else if (s.drag) {
      const [x1, y1, x2, y2] = s.drag
      await page.mouse.move(x1, y1)
      await page.mouse.down()
      await page.mouse.move(x1 + 8, y1 + 8, { steps: 4 })
      await page.mouse.move(x2, y2, { steps: 20 })
      await page.waitForTimeout(200)
      await page.mouse.up()
    } else if (s.type !== undefined) await page.keyboard.type(s.type)
    else if (s.press) await page.keyboard.press(s.press)
    else if (s.wait) await page.waitForTimeout(s.wait)
    else if (s.deploy) await deploy(page, s.deploy)
    else if (s.reject) await page.evaluate((r) => void Promise.reject(r), s.reject)
    else throw new Error(`a step it doesn't know: ${JSON.stringify(s)}`)
    await page.waitForTimeout(150)
  }
}

/** What the page's host serves at `/` is build `name` from now (either UI's), and the page is looked at again, so it asks. */
async function deploy(page, name) {
  await page.route(
    (url) => url.pathname === "/",
    async (route) => {
      const response = await route.fetch()
      const html = await response.text()
      const body = html.replace(/(\/assets\/index-)[^"]*(\.js")/, `$1${name}$2`).replace(/(name="huntaway-build" content=")[^"]*/, `$1${name}`)
      await route.fulfill({ response, body })
    },
  )
  await page.evaluate(() => {
    window.dispatchEvent(new Event("focus"))
    document.dispatchEvent(new Event("visibilitychange", { bubbles: true }))
  })
}

/** The messages of an RPC socket's frame, one a line. */
const messages = (frame) => String(frame).split("\n").filter(Boolean)

/** Puts `answers[method]`'s fields over what the server answers to `method`, on every RPC socket of the context's pages. */
async function overAnswers(context, answers) {
  await context.routeWebSocket(/\/api\/rpc$/, (ws) => {
    const server = ws.connectToServer()
    const asked = new Map()
    ws.onMessage((message) => {
      for (const r of messages(message).map((l) => JSON.parse(l))) if (r._tag === "Request" && answers[r.tag]) asked.set(r.id, answers[r.tag])
      server.send(message)
    })
    server.onMessage((message) => {
      const out = messages(message).map((line) => {
        const m = JSON.parse(line)
        const over = m._tag === "Exit" && m.exit?._tag === "Success" ? asked.get(m.requestId) : undefined
        return over ? JSON.stringify({ ...m, exit: { ...m.exit, value: { ...m.exit.value, ...over } } }) : line
      })
      ws.send(`${out.join("\n")}\n`)
    })
  })
}

/**
 * Takes the mouse off the page: on a touch screen nothing hovers (`hover: none` leaves the React page's hover styles
 * out), and the GPUI page stops hovering what the last click was over once its pointer leaves the canvas.
 */
async function unhover(page) {
  await page.mouse.move(-10, -10)
  await page.waitForTimeout(150)
}

/** Screenshots until two in a row are the same (the page has settled: fonts, data, the canvas's first frames). */
async function settledShot(page, file, timeout, ready, clip = () => null) {
  const deadline = Date.now() + timeout
  await ready(deadline)
  let last = null
  for (;;) {
    const box = clip()
    const shot = await page.screenshot({ animations: "disabled", ...(box ? { clip: box } : {}) })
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

/** Two animation frames: what a step changed has been drawn. */
const frames = (page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))

/**
 * Does a screen's step (see --help) on A, answering it as B does it: at a point relative to `box` (A's clip, or the
 * page).
 */
async function stepOnA(page, step, box, timeout) {
  const [verb, ...rest] = step.split(" ")
  const arg = rest.join(" ")
  if (verb === "click") {
    // Its text, else its label or title (an icon's button); "<text>" in double quotes is its whole text, exactly.
    const exact = arg.length > 1 && arg.startsWith('"') && arg.endsWith('"')
    const el = page
      .getByText(exact ? arg.slice(1, -1) : arg, { exact })
      .or(page.getByLabel(arg, { exact: true }))
      .or(page.getByTitle(arg, { exact: true }))
      .first()
    await el.waitFor({ timeout })
    const r = await el.boundingBox()
    const at = [r.x + r.width / 2 - box.x, r.y + r.height / 2 - box.y]
    await page.mouse.click(at[0] + box.x, at[1] + box.y)
    await frames(page)
    return { click: at }
  }
  if (verb === "wheel") {
    const at = [box.width / 2, box.height / 2]
    await page.mouse.move(at[0] + box.x, at[1] + box.y)
    await page.mouse.wheel(0, Number(arg))
    await frames(page)
    return { wheel: Number(arg), at }
  }
  throw new Error(`unknown step ${step}`)
}

/** Does on B what `stepOnA` answered. */
async function stepOnB(page, done) {
  if (done.click) await page.mouse.click(...done.click)
  else {
    await page.mouse.move(...done.at)
    await page.mouse.wheel(0, done.wheel)
  }
  await frames(page)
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

async function diff(browser, aFile, bFile, diffFile, tolerance, glyphs = [], scale = 1, holes = []) {
  const page = await browser.newPage()
  const result = await page.evaluate(
    async ({ a, b, tol, boxes, k, masks }) => {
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
      // A screen's `mask`: the pixels that aren't compared at all (a stream's frames), drawn blue.
      const hole = new Uint8Array(w * h)
      for (const [x, y, rw, rh] of masks) {
        const x0 = Math.max(0, Math.floor(x * k))
        const y0 = Math.max(0, Math.floor(y * k))
        const x1 = Math.min(w, Math.ceil((x + rw) * k))
        const y1 = Math.min(h, Math.ceil((y + rh) * k))
        for (let yy = y0; yy < y1; yy++) hole.fill(1, yy * w + x0, yy * w + x1)
      }
      let differ = 0
      let differOutside = 0
      let outside = 0
      let total = 0
      for (let i = 0; i < pa.length; i += 4) {
        if (hole[i / 4]) {
          out.data.set([20, 40, 90, 255], i)
          continue
        }
        total++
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
      return { differ, differOutside, outside, total, png: btoa(bin), size: [ia.width, ia.height, ib.width, ib.height] }
    },
    { a: dataUrl(aFile), b: dataUrl(bFile), tol: tolerance, boxes: glyphs, k: scale, masks: holes },
  )
  await page.close()
  fs.writeFileSync(diffFile, Buffer.from(result.png, "base64"))
  return result
}

/**
 * Screenshots one screen on both pages and diffs them: `screen` is {out, size, scale, path, query, backend}. Answers
 * the diff's counts; throws if a page fails to load.
 */
async function compareScreen(o, env, served, screen) {
  const [width, height] = screen.size.split("x").map(Number)
  fs.mkdirSync(screen.out, { recursive: true })
  const query = new URLSearchParams(screen.query ?? {})
  if (env && !o.fixture) {
    query.set("server", env.url)
    query.set("token", env.token)
  }
  if (o.fixture) query.set("fixture", "1")
  if (screen.backend) query.set("backend", screen.backend)
  const aUrl = o.a ?? env.url.replace(/\/+$/, "") + screen.path
  // B is at the same path (the static server answers any path with the page), so the GPUI page takes its route from it.
  const bPath = screen.path.replace(/^\/+/, "")
  const bUrl = o.b ?? `${served.url}${bPath}${query.size ? `${bPath.includes("?") ? "&" : "?"}${query}` : ""}`

  // WebGPU in headless Chromium on Linux, on SwiftShader's Vulkan (no GPU needed; with --disable-vulkan-surface the
  // canvas screenshots blank). $UI_COMPARE_ARGS (space-separated) replaces these flags.
  const args = process.env.UI_COMPARE_ARGS
    ? process.env.UI_COMPARE_ARGS.split(" ")
    : ["--enable-unsafe-webgpu", "--enable-features=Vulkan", "--use-angle=swiftshader", "--use-vulkan=swiftshader"]
  if (screen.scale !== 1) args.push(`--force-device-scale-factor=${screen.scale}`, `--window-size=${width},${height}`)
  const launch = launchOptions(o.chromium)
  const browser = await playwright().chromium.launch({ ...launch, env: { ...launch.env, FONTCONFIG_FILE: fontsConf(o.out) }, args })
  const failed = []
  try {
    // A scale other than 1 is the browser's own (--force-device-scale-factor, with each window sized to the viewport), not
    // Playwright's emulation of it: under that, ResizeObserver's devicePixelContentBoxSize is in CSS pixels, and gpui_web
    // sizes its canvas from it, drawing the board at twice its size in a quarter of the page.
    // A phone's touch screen (`touch`): both pages match `pointer: coarse` and `hover: none`, and scroll by overlay bars.
    const touch = screen.touch ? { hasTouch: true, isMobile: true } : {}
    const context = await browser.newContext(screen.scale === 1 ? { viewport: { width, height }, ...touch } : { viewport: null, ...touch })
    // A is the React page, which the server gives behind the `huntaway_ui` cookie (G6.3; its default is the GPUI build).
    if (env) await context.addCookies([{ name: "huntaway_ui", value: "react", url: env.url }])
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
    // A screen's own `storage` (localStorage) and `session` (sessionStorage) keys, on both pages, before they load: the
    // preferences both apps keep under the same keys (the view, the sort, the board's filters, folded sections).
    if (screen.storage || screen.session)
      await context.addInitScript(
        ([local, session]) => {
          if (window !== window.top) return
          try {
            for (const [k, v] of Object.entries(local ?? {})) localStorage.setItem(k, v)
            for (const [k, v] of Object.entries(session ?? {})) sessionStorage.setItem(k, v)
          } catch {
            /* no storage */
          }
        },
        [screen.storage, screen.session],
      )

    if (screen.answers) await overAnswers(context, screen.answers)

    // A screen with `steps` drives the React page with ui-check.mjs's steps (click, type, press…) after opening its path.
    const ui =
      screen.steps?.length && env ? await open({ url: env.url, token: env.token, size: screen.size, touch: !!screen.touch, browser, log: () => {} }) : null
    const a = ui ? ui.page : await context.newPage()
    watchErrors(a, "A")
    console.log(`A: ${aUrl}`)
    if (screen.scale !== 1) await fitWindow(a, width, height)
    if (screen.clip && screen.scale !== 1) throw new Error(`${screen.name}: a clip is compared at scale 1 only`)
    if (ui) await ui.run([`goto ${screen.path}`, ...screen.steps])
    else await a.goto(aUrl)
    // A's clip (CSS pixels), and the `replay` steps as B does them.
    let box = { x: 0, y: 0, width, height }
    const done = []
    await settledShot(
      a,
      path.join(screen.out, "a.png"),
      o.timeout,
      async () => {
        await a.waitForLoadState("networkidle").catch(() => {})
        await a.evaluate(() => document.fonts.ready)
        await runActions(a, screen.actions)
        if (screen.touch) await unhover(a)
        if (screen.clip) {
          const el = a.locator(screen.clip).first()
          await el.waitFor({ timeout: o.timeout })
          const r = await el.boundingBox()
          box = { x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height) }
        }
        for (const step of screen.replay ?? []) done.push(await stepOnA(a, step, box, o.timeout))
        if (screen.touch && screen.replay?.length) await unhover(a)
      },
      () => (screen.clip ? box : null),
    ).catch((e) => failed.push(`A: ${e.message}`))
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
      .then((rects) => rects.map(([x, y, w, h]) => [x - box.x, y - box.y, w, h]))
      .catch(() => [])

    // A screen's `mask`: the boxes of A's elements that aren't compared (CSS selectors; every match).
    const holes = await a
      .evaluate(
        (selectors) =>
          selectors.flatMap((sel) =>
            [...document.querySelectorAll(sel)].map((el) => {
              const r = el.getBoundingClientRect()
              return [r.x, r.y, r.width, r.height]
            }),
          ),
        screen.mask ?? [],
      )
      .then((rects) => rects.map(([x, y, w, h]) => [x - box.x, y - box.y, w, h]))
      .catch(() => [])

    const b = await context.newPage()
    watchErrors(b, "B")
    console.log(`B: ${bUrl.replace(/token=[^&]+/, "token=…")}`)
    if (screen.scale !== 1) await fitWindow(b, width, height)
    if (screen.clip) await b.setViewportSize({ width: box.width, height: box.height })
    await b.goto(bUrl)
    await settledShot(b, path.join(screen.out, "b.png"), o.timeout, async (deadline) => {
      // The GPUI board marks the body once it has drawn its data (rust/web); then two frames for it to be presented.
      await b.waitForFunction(() => document.body.dataset.drawn === "1", null, { timeout: Math.max(1, deadline - Date.now()) })
      await frames(b)
      await runActions(b, screen.actions)
      for (const step of done) await stepOnB(b, step)
      if (screen.touch) await unhover(b)
    }).catch((e) => failed.push(`B: ${e.message}`))
    if (failed.length) throw new Error(failed.join("\n"))

    const r = await diff(
      browser,
      path.join(screen.out, "a.png"),
      path.join(screen.out, "b.png"),
      path.join(screen.out, "diff.png"),
      o.tolerance,
      glyphs,
      screen.scale,
      holes,
    )
    if (r.size[0] !== r.size[2] || r.size[1] !== r.size[3]) console.warn(`  the shots differ in size: A ${r.size[0]}x${r.size[1]}, B ${r.size[2]}x${r.size[3]}`)
    console.log(`mismatch: ${percent(r.differ, r.total)} (${r.differ} of ${r.total} pixels, tolerance ${o.tolerance})`)
    console.log(`  outside text and icons: ${percent(r.differOutside, r.outside)} (${r.differOutside} of ${r.outside} pixels)`)
    console.log(`wrote ${path.join(screen.out, "a.png")}, b.png, diff.png`)
    return { mismatch: (100 * r.differ) / r.total, outside: (100 * r.differOutside) / r.outside }
  } finally {
    await browser.close()
  }
}

/** The screens of a cases file (see --help), each with its defaults filled in. */
function loadScreens(o) {
  const file = JSON.parse(fs.readFileSync(o.cases, "utf8"))
  const names = new Set()
  const screens = file.screens ?? []
  for (const s of screens) {
    if (!s.name || !/^[\w.-]+$/.test(s.name)) throw new Error(`${o.cases}: a screen's name is letters, digits, . _ and - (${s.name})`)
    if (names.has(s.name)) throw new Error(`${o.cases}: two screens named ${s.name}`)
    names.add(s.name)
    if (typeof s.threshold !== "number") throw new Error(`${o.cases}: ${s.name} has no threshold`)
    // Only the screens it runs need their seed's variables (another screen's server may have others).
    if (o.only && !o.only.test(s.name)) continue
    s.path = withEnv(s.path ?? "/", o.env)
    if (s.query) s.query = Object.fromEntries(Object.entries(s.query).map(([k, v]) => [k, withEnv(String(v), o.env)]))
    s.size ??= "1600x900"
    s.scale ??= 1
    s.backend ??= o.backend
    s.touch ??= o.touch
    s.out = path.join(o.out, s.name)
  }
  return screens.filter((s) => !o.only || o.only.test(s.name))
}

/**
 * A screen's path (or query value) with `${NAME}` put in from the env file's `export NAME=…` lines: what a seed script
 * made has ids of its own (G4.3's subject: `/p/${HUNTAWAY_TEST_PROJECT}/learn/${HUNTAWAY_TEST_SUBJECT}`).
 */
function withEnv(text, where) {
  if (!text.includes("${") || !where) return text
  const file = fs.statSync(where).isDirectory() ? path.join(where, "env") : where
  const vars = {}
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
    if (m) vars[m[1]] = m[2].trim().replace(/^(['"])(.*)\1$/, "$2")
  }
  return text.replace(/\$\{(\w+)\}/g, (_, k) => {
    if (vars[k] === undefined) throw new Error(`${file} has no ${k} (run the screen's seed script on that server)`)
    return vars[k]
  })
}

const fixed = (n) => `${n.toFixed(2)}%`

/** --cases: every screen, a table of them, and whether each is under its thresholds. */
async function runCases(o, env, served) {
  const rows = []
  for (const screen of loadScreens(o)) {
    console.log(`\n== ${screen.name}: ${screen.path} at ${screen.size}${screen.scale === 1 ? "" : ` x${screen.scale}`}`)
    let r
    try {
      r = await compareScreen(o, env, served, screen)
    } catch (e) {
      console.error(e.message)
      rows.push({ screen, error: e.message })
      continue
    }
    const over = r.mismatch > screen.threshold || (screen.outside !== undefined && r.outside > screen.outside)
    rows.push({ screen, ...r, over })
  }
  const table = [
    "| Screen | Mismatch | Threshold | Outside text | Threshold | |",
    "| --- | ---: | ---: | ---: | ---: | --- |",
    ...rows.map(({ screen: s, mismatch, outside, over, error }) =>
      error
        ? `| ${s.name} | | ${fixed(s.threshold)} | | ${s.outside === undefined ? "" : fixed(s.outside)} | failed: ${error.split("\n")[0]} |`
        : `| ${s.name} | ${fixed(mismatch)} | ${fixed(s.threshold)} | ${fixed(outside)} | ${s.outside === undefined ? "" : fixed(s.outside)} | ${over ? "OVER" : "ok"} |`,
    ),
  ].join("\n")
  fs.writeFileSync(path.join(o.out, "table.md"), `${table}\n`)
  console.log(`\n${table}\n\nwrote ${path.join(o.out, "table.md")} and each screen's a.png, b.png and diff.png under ${o.out}`)
  return rows.every((r) => !r.error && !r.over)
}

async function main() {
  const o = parseArgs(process.argv.slice(2))
  fs.mkdirSync(o.out, { recursive: true })
  const env = o.env ? readEnv(o.env) : null
  const served = o.b ? null : await serveStatic(o.dist)
  try {
    if (o.cases) {
      if (!(await runCases(o, env, served))) process.exitCode = 1
    } else await compareScreen(o, env, served, { out: o.out, size: o.size, scale: o.scale, path: o.path, backend: o.backend, touch: o.touch })
  } finally {
    await served?.stop()
  }
}

main().catch((e) => {
  console.error(e.message)
  process.exit(1)
})
