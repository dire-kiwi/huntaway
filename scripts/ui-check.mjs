#!/usr/bin/env node
// Drive the web UI in headless Chromium: open pages, click, type, check and take screenshots.
//
//   node scripts/ui-check.mjs [options] <step>...      # one step per argument
//   node scripts/ui-check.mjs [options] -f steps.txt   # one step per line ("-f -" reads stdin; # starts a comment)
//
// Options:
//   --env <file|data dir>   test-server.sh's output saved to a file, or its data dir (default: $HUNTAWAY_TEST_DATA_DIR)
//   --url <url> --token <t> instead of --env ($HUNTAWAY_TEST_URL and $HUNTAWAY_TEST_TOKEN also work)
//   --size <w>x<h>          viewport, default 1900x1000 (the Done column is off-screen below about 1900 wide)
//   --touch                 a touch screen, as a phone or tablet has (pointer: coarse; below 700 wide is the phone layout)
//   --timeout <ms>          for each step, default 5000
//   --allow-error <regex>   don't fail on page and console errors that match (repeatable)
//   --chromium <path>       default $CHROMIUM, else /usr/bin/chromium, else Playwright's own browser
//                           (`pnpm exec playwright-core install chromium` at the top of the checkout)
//   --ui react|gpui         which UI: the page is opened with that `huntaway_ui` cookie, which picks the build a
//                           server gives at / (G6.3: the GPUI one unless it says react). Default react. With gpui the
//                           browser gets WebGPU and WebGL on SwiftShader, and `goto` waits for the accessibility
//                           mirror's first frame, which the steps find things in (HE-141)
//
// Steps (a <target> is a CSS or Playwright selector if it starts with # . [ // or css= text= role= and so on,
// or tag[...]; anything else is text, matched case-insensitively against what's shown, then against
// title, aria-label and placeholder: an exact match wins over a substring one):
//   goto <path|url>            a path is taken from the server's URL; the token is already set
//   click|rclick|dblclick|hover <target>
//   type <text>                types into the focused element (click it first)
//   press <key>                Enter, Escape, Control+a, ...
//   wait <target>              until it's shown
//   gone <target>              until it isn't
//   text <target>              prints its text
//   eval <js>                  prints the result (promises are awaited)
//   assert <js>                fails unless the result is truthy
//   sleep <ms>
//   size <w>x<h>
//   shot <file> [--crop <target>] [--full]   (once animations have run to their end)
//
// It prints page errors and console errors as they happen, and exits non-zero on a failed step (after
// saving a screenshot of the page to <tmp>/ui-check-<pid>-failed.png) or on any error that wasn't allowed.
//
// The same thing is a module for scripted checks (see apps/web/tests/ui):
//   const ui = await open({ url, token }); await ui.run(["goto /settings", "wait Profiles"]); ui.page...; await ui.close();

import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"

// playwright-core from the web app's dependencies, else the workspace's own (the root package.json has it too).
const playwrightFrom = [new URL("../apps/web/", import.meta.url), new URL("../", import.meta.url)].map((u) => fileURLToPath(u))

function playwright() {
  for (const dir of playwrightFrom) {
    try {
      return createRequire(dir)("playwright-core")
    } catch {
      /* not installed there; try the next */
    }
  }
  throw new Error(`playwright-core isn't installed; run \`pnpm install\` in ${fileURLToPath(new URL("..", import.meta.url))}`)
}

/** URL and token from test-server.sh's output (a saved file) or its data dir. */
export function readEnv(where) {
  const vars = {}
  let file = where
  if (fs.statSync(where).isDirectory()) {
    file = path.join(where, "env")
    if (!fs.existsSync(file)) {
      // Not written by older test-server.sh: find the port in the log (the last start, after a restart).
      const log = fs.readFileSync(path.join(where, "server.log"), "utf8")
      const port = [...log.matchAll(/^HUNTAWAY_READY .*"port":(\d+)/gm)].pop()?.[1]
      if (!port) throw new Error(`no HUNTAWAY_READY line in ${where}/server.log`)
      return { url: `http://127.0.0.1:${port}`, token: fs.readFileSync(path.join(where, "auth_token"), "utf8").trim() }
    }
  }
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    const m = line.match(/^\s*(?:export\s+)?(\w+)=(.*)$/)
    if (m) vars[m[1]] = m[2].trim().replace(/^(['"])(.*)\1$/, "$2")
  }
  if (!vars.HUNTAWAY_TEST_URL) throw new Error(`no HUNTAWAY_TEST_URL in ${file}`)
  return { url: vars.HUNTAWAY_TEST_URL, token: vars.HUNTAWAY_TEST_TOKEN ?? "" }
}

// CSS (#id, .class, [attr], tag[...], tag.class, tag:has(...), tag > ...), XPath, or a Playwright engine (css=, role=, ...).
const TAGS =
  "a|button|input|textarea|select|option|label|form|div|span|p|li|ul|ol|nav|main|aside|header|footer|section|article|dialog|h[1-6]|img|iframe|svg|table|tr|td|th"
const SELECTOR = new RegExp(`^(#|\\.|\\[|//|[a-z][\\w-]*=|(${TAGS})([#.[]|:[a-z]| *>))`, "i")
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
const escapeCss = (s) => s.replace(/["\\]/g, "\\$&")

/** The browser to launch: $CHROMIUM, else /usr/bin/chromium, else undefined (Playwright's own, where it installs it). */
export const defaultChromium = () => process.env.CHROMIUM || (fs.existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined)

let browserTmp

/**
 * A TMPDIR for the browsers this process launches, removed when it exits: Chromium leaves folders behind in its TMPDIR
 * (org.chromium.Chromium.*) on every launch, which used to pile up in /tmp.
 */
function browserTmpDir() {
  if (!browserTmp) {
    browserTmp = fs.mkdtempSync(path.join(os.tmpdir(), "huntaway-ui-check-"))
    const remove = () => fs.rmSync(browserTmp, { recursive: true, force: true })
    process.on("exit", remove)
    // A signal ends the process without "exit". With a browser open, Playwright handles it and the process exits;
    // otherwise remove the folder, then die of the signal as without this handler.
    for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
      process.on(signal, function onSignal() {
        if (process.listeners(signal).some((l) => l !== onSignal)) return
        remove()
        process.off(signal, onSignal)
        process.kill(process.pid, signal)
      })
  }
  return browserTmp
}

/**
 * Launch options for `chromium` (a path, or undefined for Playwright's own). Playwright's own is its full Chromium, in the
 * new headless mode as /usr/bin/chromium runs: its headless shell has no notifications or push.
 */
export const launchOptions = (chromium = defaultChromium()) => ({
  ...(chromium ? { executablePath: chromium } : { channel: "chromium" }),
  env: { ...process.env, TMPDIR: browserTmpDir() },
})

let noShell = false

/**
 * Launch a browser (`chromium` as for launchOptions), for `open` to share between several pages with its `browser` option.
 * With `shell`, Playwright's headless shell where it's installed (`pnpm exec playwright-core install chromium-headless-shell`
 * in apps/web), else as without: it has no notifications or push, but it's lighter than the full Chromium, which took
 * the browser checks half as long again on a runner with 2 CPUs. `args`: more of the browser's switches.
 */
export async function launch(chromium = defaultChromium(), { shell = false, ui = "react", args: more = [] } = {}) {
  const args = [...(ui === "gpui" ? GPUI_ARGS : []), ...more]
  if (shell && !noShell) {
    try {
      return await playwright().chromium.launch({ env: launchOptions(chromium).env, args })
    } catch (e) {
      if (!/Executable doesn't exist/.test(e.message)) throw e
      noShell = true
    }
  }
  return playwright().chromium.launch({ ...launchOptions(chromium), args })
}

/** The GPUI page's renderer without a GPU: WebGPU on SwiftShader's Vulkan, WebGL2 on SwiftShader (as ui-compare.mjs). */
export const GPUI_ARGS = [
  "--enable-unsafe-webgpu",
  "--enable-features=Vulkan",
  "--use-angle=swiftshader",
  "--use-vulkan=swiftshader",
  "--enable-unsafe-swiftshader",
]

/**
 * On the GPUI page, until its accessibility mirror has a frame (rust/web's a11y.js sets `<body data-a11y="n">`). A page
 * that isn't the GPUI build (one a check routes in itself, as driver.test.mjs does) has no mirror to wait for: the GPUI
 * page is the one whose script loads huntaway_web.js (rust/web/index.html).
 */
export const mirrored = (page) =>
  page.waitForFunction(() => Number(document.body?.dataset.a11y) > 0 || ![...document.scripts].some((s) => s.textContent.includes("huntaway_web.js")), null, {
    timeout: 30000,
  })

/**
 * Open a browser on the server. `errors` collects page and console errors that weren't allowed.
 * Options: url, token, size ("1900x1000"), touch (a touch screen), ui ("react" or "gpui": the `huntaway_ui` cookie, default react), timeout (ms), allowErrors (regexes), chromium (path),
 * log (function), browser (one from `launch` to open a context of its own in, which `close` closes instead of the browser),
 * onMiss (an async function run each time a way of matching a target finds nothing, for ui-check's own tests),
 * reducedMotion ("reduce": the page is told its system reduces motion, as the UI checks tell it).
 */
export async function open({
  url,
  token = "",
  size = "1900x1000",
  touch = false,
  // $HUNTAWAY_UI_STEP_TIMEOUT: CI's GPUI pairings, where the page renders WebGPU in software (SwiftShader) on 4 CPUs.
  timeout = Number(process.env.HUNTAWAY_UI_STEP_TIMEOUT) || 5000,
  allowErrors = [],
  chromium = defaultChromium(),
  log = console.log,
  browser: shared,
  onMiss,
  ui = "react",
  reducedMotion,
} = {}) {
  if (!url) throw new Error("no server URL: pass --env <file|data dir>, or --url and --token (variables set with `. <env file>` aren't exported)")
  const base = url.replace(/\/+$/, "")
  const [width, height] = parseSize(size)
  const browser = shared ?? (await launch(chromium, { ui }))
  const context = await browser.newContext({
    viewport: { width, height },
    ...(touch && { hasTouch: true, isMobile: true }),
    ...(reducedMotion && { reducedMotion }),
  })
  // G6.3: the servers give the GPUI build at / unless the `huntaway_ui` cookie asks for the React app, which steps drive.
  await context.addCookies([{ name: "huntaway_ui", value: ui, url: base }])
  // Signed in before the app's first script runs, so any page can be opened directly. Init scripts run in
  // every frame, and plans render in a sandboxed frame where touching localStorage throws: only the app's own page.
  if (token)
    await context.addInitScript(
      ([t, origin]) => {
        if (window !== window.top || location.origin !== origin) return
        try {
          // The key the web app reads its token from, as the old app's (apps/web/src/api/index.ts, TOKEN_KEY).
          localStorage.setItem("ia.token", t)
        } catch {
          /* no storage; the app will ask to sign in */
        }
      },
      [token, new URL(base).origin],
    )
  context.setDefaultTimeout(timeout)
  context.setDefaultNavigationTimeout(Math.max(timeout, 15000))
  if (ui === "gpui") {
    // On the GPUI page a navigation is done once the mirror has its first frame, as `goto` waits for: the board's wasm
    // (50 MB) is compiled again in each context, which took over 5 s on a GitHub runner, so a check's own `goto` of
    // another page (a second tab) gave up on its first element before the page had any. Pages of other origins (a test's
    // own server) are left as they are.
    const settled = async (p, nav) => {
      const r = await nav()
      if (p.url().startsWith(`${base}/`) || p.url() === base) await mirrored(p)
      return r
    }
    const waits = (p) => {
      const [goto, reload] = [p.goto.bind(p), p.reload.bind(p)]
      p.goto = (...a) => settled(p, () => goto(...a))
      p.reload = (...a) => settled(p, () => reload(...a))
      return p
    }
    const newPage = context.newPage.bind(context)
    context.newPage = async (...a) => waits(await newPage(...a))
  }
  const page = await context.newPage()
  const errors = []
  // The app asks every server for its open token (see fetchOpenToken), and only PR previews have one.
  const allowed = [/status of 404 .*\/api\/open-token\)$/, ...allowErrors].map((r) => (r instanceof RegExp ? r : new RegExp(r)))
  const report = (what) => {
    const ok = allowed.some((r) => r.test(what))
    log(`${what}${ok ? " (allowed)" : ""}`)
    if (!ok) errors.push(what)
  }
  page.on("pageerror", (e) => report(`pageerror: ${e.stack || e.message}`))
  page.on("console", (m) => {
    if (m.type() !== "error") return
    const at = m.location()?.url
    report(`console.error: ${m.text()}${at && !m.text().includes(at) ? ` (${at})` : ""}`)
  })
  page.on("crash", () => report("page crashed"))

  /** The shown elements `loc` matches, and how many. */
  const shownBy = async (loc) => {
    const shown = loc.filter({ visible: true })
    const n = await shown.count()
    if (!n) await onMiss?.()
    return { shown, n }
  }

  /** The first shown element that `target` matches, waiting up to the timeout. */
  async function find(target, { gone = false, quiet = gone } = {}) {
    const candidates = SELECTOR.test(target) ? [page.locator(target)] : textCandidates(page, target)
    const deadline = Date.now() + timeout
    for (;;) {
      let match = null
      for (let i = 0; i < candidates.length; i++) {
        let { shown, n } = await shownBy(candidates[i])
        if (!n) continue
        // The candidates are counted one at a time, so the page may have rendered since the better ones were: an
        // exact "terminal" (a tab) that came with a task titled "Terminal rendering" should win over the title (HA-195).
        for (let j = 0; j < i; j++) {
          const better = await shownBy(candidates[j])
          if (better.n) {
            ;({ shown, n } = better)
            break
          }
        }
        if (n > 1 && !quiet)
          log(`  note: ${n} shown elements match ${JSON.stringify(target)}; using the first (a selector, or "text=… >> nth=1", picks another)`)
        match = shown.first()
        break
      }
      if (gone ? !match : match) return match
      if (Date.now() > deadline) throw new Error(gone ? `${JSON.stringify(target)} is still shown` : `nothing shown matches ${JSON.stringify(target)}`)
      // Until any way of matching changes its answer, which Playwright watches for in the page: a fixed sleep here made
      // most steps that waited at all take 100ms more than they needed.
      await candidates
        .reduce((a, b) => a.or(b))
        .filter({ visible: true })
        .first()
        .waitFor({ state: gone ? "hidden" : "visible", timeout: Math.max(1, deadline - Date.now()) })
        .catch(() => {})
    }
  }

  async function step(line) {
    const [verb, rest] = splitVerb(line)
    switch (verb) {
      case "goto":
        await page.goto(/^https?:/.test(rest) ? rest : base + (rest.startsWith("/") ? rest : `/${rest}`))
        if (ui === "gpui") await mirrored(page)
        break
      case "click":
      case "rclick":
      case "dblclick": {
        const el = await find(rest)
        if (verb === "dblclick") await el.dblclick()
        else await el.click({ button: verb === "rclick" ? "right" : "left" })
        break
      }
      case "hover":
        await (await find(rest)).hover()
        break
      case "type": {
        const focused = await page.evaluate(() => {
          const el = document.activeElement
          return !!el && el !== document.body && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) || el.getAttribute("role") === "textbox")
        })
        if (!focused) throw new Error("nothing to type into is focused; click the field first")
        await page.keyboard.type(rest)
        break
      }
      case "press":
        await page.keyboard.press(rest)
        break
      case "wait":
        await find(rest, { quiet: true })
        break
      case "gone":
        await find(rest, { gone: true })
        break
      case "text":
        log(`  ${JSON.stringify(await (await find(rest)).innerText())}`)
        break
      case "eval":
        log(`  ${JSON.stringify(await page.evaluate(rest))}`)
        break
      case "assert": {
        const v = await page.evaluate(rest)
        if (!v) throw new Error(`assertion failed (got ${JSON.stringify(v)})`)
        break
      }
      case "sleep":
        await page.waitForTimeout(Number(rest))
        break
      case "size": {
        const [w, h] = parseSize(rest)
        await page.setViewportSize({ width: w, height: h })
        break
      }
      case "shot": {
        const fullPage = /(^|\s)--full(\s|$)/.test(rest)
        const m = rest
          .replace(/(^|\s)--full(?=\s|$)/, "")
          .trim()
          .match(/^(\S+)(?:\s+--crop\s+(.+))?$/)
        if (!m) throw new Error("usage: shot <file> [--crop <target>] [--full]")
        const [, file, crop] = m
        fs.mkdirSync(path.dirname(path.resolve(file)), { recursive: true })
        // Animations run to their end first: a shot right after `goto` caught the task panel part way through its
        // slide-in (180ms), cut off at the window's right edge as if it were too wide.
        if (crop) await (await find(crop)).screenshot({ path: file, animations: "disabled" })
        else await page.screenshot({ path: file, fullPage, animations: "disabled" })
        log(`  saved ${path.resolve(file)}`)
        break
      }
      default:
        throw new Error(`unknown step "${verb}"`)
    }
  }

  /** Run steps in order, stopping at the first that fails (rethrown with the step in the message). */
  async function run(steps) {
    for (const line of steps) {
      log(`> ${line}`)
      try {
        await step(line)
      } catch (e) {
        // Playwright's call log can run long; its first lines say what it was waiting on.
        e.message = `step "${line}" failed: ${e.message.split("\n").slice(0, 8).join("\n")}`
        throw e
      }
    }
  }

  const close = () => (shared ? context.close() : browser.close())
  return { browser, context, page, errors, base, find, step, run, close }
}

function textCandidates(page, text) {
  const exact = new RegExp(`^\\s*${escapeRe(text)}\\s*$`, "i")
  const attr = (op) => page.locator(["title", "aria-label", "placeholder"].map((a) => `[${a}${op}"${escapeCss(text)}" i]`).join(", "))
  return [page.getByText(exact), attr("="), page.getByText(text), attr("*=")]
}

function splitVerb(line) {
  const m = line.trim().match(/^(\S+)\s*(.*)$/s)
  if (!m) throw new Error("empty step")
  return [m[1], m[2]]
}

function parseSize(s) {
  const m = String(s).match(/^(\d+)x(\d+)$/)
  if (!m) throw new Error(`bad size "${s}"; use <width>x<height>`)
  return [Number(m[1]), Number(m[2])]
}

function parseArgs(argv) {
  const o = { allowErrors: [], steps: [] }
  const env = process.env
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]
    const val = () => {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`)
      return argv[++i]
    }
    if (a === "--env") o.env = val()
    else if (a === "--url") o.url = val()
    else if (a === "--token") o.token = val()
    else if (a === "--size") o.size = val()
    else if (a === "--touch") o.touch = true
    else if (a === "--timeout") o.timeout = Number(val())
    else if (a === "--allow-error") o.allowErrors.push(val())
    else if (a === "--chromium") o.chromium = val()
    else if (a === "--ui") o.ui = val()
    else if (a === "-f") {
      const f = val()
      const text = fs.readFileSync(f === "-" ? 0 : f, "utf8")
      o.steps.push(...text.split("\n").filter((l) => l.trim() && !l.trim().startsWith("#")))
    } else if (a === "-h" || a === "--help") o.help = true
    else if (a.startsWith("--")) throw new Error(`unknown option ${a}`)
    else o.steps.push(a)
  }
  if (!o.url) {
    const where = o.env ?? (env.HUNTAWAY_TEST_URL ? null : env.HUNTAWAY_TEST_DATA_DIR)
    const found = where ? readEnv(where) : { url: env.HUNTAWAY_TEST_URL, token: env.HUNTAWAY_TEST_TOKEN }
    o.url = found.url
    o.token ??= found.token
  }
  return o
}

async function main() {
  let o
  try {
    o = parseArgs(process.argv.slice(2))
  } catch (e) {
    console.error(e.message)
    process.exit(2)
  }
  if (o.help || !o.steps.length) {
    const src = fs.readFileSync(fileURLToPath(import.meta.url), "utf8")
    const lines = src.split("\n").slice(1)
    console.log(
      lines
        .slice(
          0,
          lines.findIndex((l) => !l.startsWith("//")),
        )
        .map((l) => l.slice(3))
        .join("\n"),
    )
    process.exit(o.help ? 0 : 2)
  }
  let ui
  try {
    ui = await open(o)
  } catch (e) {
    console.error(e.message)
    process.exit(2)
  }
  let failed = false
  try {
    await ui.run(o.steps)
  } catch (e) {
    failed = true
    console.log(`FAIL ${e.message}`)
    const shot = path.join(os.tmpdir(), `ui-check-${process.pid}-failed.png`)
    try {
      await ui.page.screenshot({ path: shot })
      console.log(`  the page at the time: ${shot} (${ui.page.url()})`)
    } catch {
      /* the page is gone */
    }
  }
  await ui.close()
  if (ui.errors.length) console.log(`FAIL ${ui.errors.length} page/console error(s), listed above`)
  else if (!failed) console.log("ok")
  process.exit(failed || ui.errors.length ? 1 : 0)
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) await main()
