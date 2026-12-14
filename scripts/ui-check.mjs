#!/usr/bin/env node
// Drive the web UI in headless Chromium:
//   node scripts/ui-check.mjs [options] <step>...      # one step per argument
//   node scripts/ui-check.mjs [options] -f steps.txt   # one step per line ("-f -" reads stdin)
//
// Options: --env <file|dir>, --url <url>, --token <t>, --size <w>x<h> (default 1900x1000),
//   --touch, --timeout <ms> (default 5000), --allow-error <regex> (repeatable), --chromium <path>
// Steps: goto <path|url>, click|rclick|dblclick|hover <target>, type <text>, press <key>,
//   wait|gone|text <target>, eval|assert <js>, sleep <ms>, size <w>x<h>,
//   shot <file> [--crop <target>] [--full]
//
// Also importable as a module: open({ url, token }), launch(), launchOptions(), readEnv(), defaultChromium().

import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"

const playwrightFrom = [new URL("../apps/web/", import.meta.url), new URL("../", import.meta.url)].map((u) => fileURLToPath(u))

function playwright() {
  for (const dir of playwrightFrom) {
    try {
      return createRequire(dir)("playwright-core")
    } catch {
      /* try next */
    }
  }
  throw new Error(`playwright-core isn't installed; run \`pnpm install\` in ${fileURLToPath(new URL("..", import.meta.url))}`)
}

export function readEnv(where) {
  const vars = {}
  let file = where
  if (fs.statSync(where).isDirectory()) {
    file = path.join(where, "env")
    if (!fs.existsSync(file)) {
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

const TAGS =
  "a|button|input|textarea|select|option|label|form|div|span|p|li|ul|ol|nav|main|aside|header|footer|section|article|dialog|h[1-6]|img|iframe|svg|table|tr|td|th"
const SELECTOR = new RegExp(`^(#|\\.|\\[|//|[a-z][\\w-]*=|(${TAGS})([#.[]|:[a-z]| *>))`, "i")
const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
const escapeCss = (s) => s.replace(/["\\]/g, "\\$&")

export const defaultChromium = () => process.env.CHROMIUM || (fs.existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined)

let browserTmp

function browserTmpDir() {
  if (!browserTmp) {
    browserTmp = fs.mkdtempSync(path.join(os.tmpdir(), "huntaway-ui-check-"))
    const remove = () => fs.rmSync(browserTmp, { recursive: true, force: true })
    process.on("exit", remove)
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

export const launchOptions = (chromium = defaultChromium()) => ({
  ...(chromium ? { executablePath: chromium } : { channel: "chromium" }),
  env: { ...process.env, TMPDIR: browserTmpDir() },
})

let noShell = false

export async function launch(chromium = defaultChromium(), { shell = false } = {}) {
  if (shell && !noShell) {
    try {
      return await playwright().chromium.launch({ env: launchOptions(chromium).env })
    } catch (e) {
      if (!/Executable doesn't exist/.test(e.message)) throw e
      noShell = true
    }
  }
  return playwright().chromium.launch(launchOptions(chromium))
}

export async function open({
  url,
  token = "",
  size = "1900x1000",
  touch = false,
  timeout = 5000,
  allowErrors = [],
  chromium = defaultChromium(),
  log = console.log,
  browser: shared,
  onMiss,
} = {}) {
  if (!url) throw new Error("no server URL: pass --env <file|data dir>, or --url and --token (variables set with `. <env file>` aren't exported)")
  const base = url.replace(/\/+$/, "")
  const [width, height] = parseSize(size)
  const browser = shared ?? (await launch(chromium))
  const context = await browser.newContext({ viewport: { width, height }, ...(touch && { hasTouch: true, isMobile: true }) })
  // Only set localStorage in the top app frame (sandboxed plan iframes throw SecurityError).
  if (token)
    await context.addInitScript(
      ([t, origin]) => {
        if (window !== window.top || location.origin !== origin) return
        try {
          localStorage.setItem("ia.token", t)
        } catch {
          /* no storage */
        }
      },
      [token, new URL(base).origin],
    )
  context.setDefaultTimeout(timeout)
  context.setDefaultNavigationTimeout(Math.max(timeout, 15000))
  const page = await context.newPage()
  const errors = []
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

  const shownBy = async (loc) => {
    const shown = loc.filter({ visible: true })
    const n = await shown.count()
    if (!n) await onMiss?.()
    return { shown, n }
  }

  async function find(target, { gone = false, quiet = gone } = {}) {
    const candidates = SELECTOR.test(target) ? [page.locator(target)] : textCandidates(page, target)
    const deadline = Date.now() + timeout
    for (;;) {
      let match = null
      for (let i = 0; i < candidates.length; i++) {
        let { shown, n } = await shownBy(candidates[i])
        if (!n) continue
        // Recheck higher-priority candidates in case the page rendered between counts.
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
        if (crop) await (await find(crop)).screenshot({ path: file, animations: "disabled" })
        else await page.screenshot({ path: file, fullPage, animations: "disabled" })
        log(`  saved ${path.resolve(file)}`)
        break
      }
      default:
        throw new Error(`unknown step "${verb}"`)
    }
  }

  async function run(steps) {
    for (const line of steps) {
      log(`> ${line}`)
      try {
        await step(line)
      } catch (e) {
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
    switch (a) {
      case "--env":
        o.env = val()
        break
      case "--url":
        o.url = val()
        break
      case "--token":
        o.token = val()
        break
      case "--size":
        o.size = val()
        break
      case "--touch":
        o.touch = true
        break
      case "--timeout":
        o.timeout = Number(val())
        break
      case "--allow-error":
        o.allowErrors.push(val())
        break
      case "--chromium":
        o.chromium = val()
        break
      case "-f": {
        const f = val()
        const text = fs.readFileSync(f === "-" ? 0 : f, "utf8")
        o.steps.push(...text.split("\n").filter((l) => l.trim() && !l.trim().startsWith("#")))
        break
      }
      case "-h":
      case "--help":
        o.help = true
        break
      default:
        if (a.startsWith("--")) throw new Error(`unknown option ${a}`)
        o.steps.push(a)
    }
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
      /* page gone */
    }
  }
  await ui.close()
  if (ui.errors.length) console.log(`FAIL ${ui.errors.length} page/console error(s), listed above`)
  else if (!failed) console.log("ok")
  process.exit(failed || ui.errors.length ? 1 : 0)
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) await main()
