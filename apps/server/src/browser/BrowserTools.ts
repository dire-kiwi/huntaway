import { Effect, Schema } from "effect"
import { browserUrl } from "@huntaway/shared"
import type { TaskId } from "@huntaway/contracts"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import { contentTool, lookTool, opt, optBool, optStr, str, textContent as text } from "../mcp/toolHelpers.ts"
import type { LocalCaller } from "../mcp/tool.ts"
import type { McpContent } from "../mcp/toolHelpers.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Browsers } from "./Browsers.ts"
import { pinnedRelease } from "./ChromeInstall.ts"
import type { BrowserState } from "./Browsers.ts"
import type { CdpError, CdpPage } from "./cdp.ts"
import type { ChromeUnavailable } from "./ChromeInstall.ts"
import { click, clickAt, evaluate, history, hover, navigate, pageInfo, press, screenshot, scroll, snapshot, type } from "./page.ts"
import type { PageRefused } from "./page.ts"

const ref = str("A ref from the latest snapshot, like e12.")
export const Navigate = contentTool(
  "navigate",
  "Load an address in the task's browser, opening it if it isn't open: a full URL, a host (example.com), or a port on this machine (5173 opens http://localhost:5173). Or go back, forward, or reload. Waits for the page to load, then says its address and title.",
  { url: optStr("Where to go."), go: opt(Schema.Literals(["back", "forward", "reload"]).annotate({ description: "Instead of an address." })) },
)
export const Snapshot = lookTool(
  "snapshot",
  "The page as an outline of what's on it (headings, links, buttons, fields with their values, text), each thing with a ref for click, type, hover and scroll. Take a new one after the page changes: refs from an old one may be gone.",
  {},
)
export const Click = contentTool(
  "click",
  "Click a thing on the page by its ref (or at x, y in the page's CSS pixels, from a screenshot). If that starts loading a page, waits for it.",
  { ref: opt(ref), x: opt(Schema.Finite), y: opt(Schema.Finite), double: optBool("A double click.") },
)
export const Type = contentTool(
  "type",
  "Type text into a field by its ref (focused first), or wherever the focus is. `clear` empties the field first; `submit` presses Enter after.",
  { text: Schema.String, ref: opt(ref), clear: optBool(), submit: optBool() },
)
export const Press = contentTool(
  "press",
  "Press a key or a shortcut where the focus is: Enter, Tab, Escape, Backspace, ArrowDown, PageDown, a, Control+a, Shift+Tab, Meta+k.",
  { key: Schema.String },
)
export const Hover = contentTool("hover", "Move the mouse over a thing on the page by its ref (menus and tooltips that open on hover).", { ref })
export const Scroll = contentTool("scroll", "Scroll a thing into view by its ref, or the page by dy (down, in CSS pixels; negative goes up) and dx.", {
  ref: opt(ref),
  dy: opt(Schema.Finite),
  dx: opt(Schema.Finite),
})
export const Evaluate = contentTool(
  "evaluate",
  "Run a JavaScript expression in the page and get what it comes to (as JSON; a promise is waited for), or what it threw. For what the outline doesn't show: computed styles, console state, the page's own data.",
  { expression: Schema.String },
)
export const Screenshot = lookTool("screenshot", "A picture of what the page shows now (PNG), with its address and title.", {})
export const Close = contentTool("close", "Close the task's headless browser page (the desktop app's pane is the user's to close).", {})
export const BROWSER_TOOLS = [Navigate, Snapshot, Click, Type, Press, Hover, Scroll, Evaluate, Screenshot, Close] as const

type Failure = ChromeUnavailable | CdpError | PageRefused | { readonly _tag: "TaskNotFound"; readonly id: string }
const labelOf = (url: string, title: string) => (title === "" ? url : `${title} (${url})`)
const where = (s: BrowserState | null, url: string, title: string, dialog: string | null) =>
  `The page is now ${labelOf(url, title)}${s?.backend === "desktop" ? " (in the user's desktop app, beside the thread)" : ""}.${
    dialog === null ? "" : `\nThe page showed a dialog, which was accepted: ${dialog}`
  }`

export const browserTools = Effect.gen(function* () {
  const browsers = yield* Browsers
  const config = yield* ServerConfig
  yield* (yield* McpServers).serveWhen("browser", Effect.succeed(config.chromeBin !== null || pinnedRelease(config.platform) !== null))

  const on = (caller: LocalCaller, body: (page: CdpPage) => Effect.Effect<McpContent | string | void, Failure>, url?: string) =>
    Effect.gen(function* () {
      const task: TaskId = caller.task.id
      const { page } = yield* browsers.page(task, url)
      const said = yield* body(page)
      if (typeof said === "object") return said
      const info = yield* pageInfo(page).pipe(Effect.orElseSucceed(() => ({ url: "", title: "" })))
      const now = where(yield* browsers.state(task), info.url, info.title, yield* browsers.takeDialog(task))
      return text(typeof said === "string" ? `${said}\n${now}` : now)
    }).pipe(Effect.catch((e) => Effect.succeed(text(e._tag === "TaskNotFound" ? `The task ${e.id} is gone.` : e.reason, true))))

  return [
    localToolHandler(Navigate, (a, caller) => {
      const { go } = a
      if (go !== undefined) return on(caller, (page) => history(page, go))
      const url = browserUrl(a.url ?? "")
      return url === null
        ? Effect.succeed(text(`${a.url ?? "(nothing)"} isn't a web address: give a URL, a host, or a port on this machine.`, true))
        : on(caller, (page) => navigate(page, url))
    }),
    localToolHandler(Snapshot, (_a, caller) =>
      on(caller, (page) =>
        Effect.gen(function* () {
          const info = yield* pageInfo(page)
          const outline = yield* snapshot(page)
          return text(`${labelOf(info.url, info.title)}\n\n${outline || "(The page shows nothing an outline can say: take a screenshot.)"}`)
        }),
      ),
    ),
    localToolHandler(Click, (a, caller) => {
      const count = a.double === true ? 2 : 1
      const r = a.ref
      if (r !== undefined) return on(caller, (page) => Effect.as(click(page, r, count), `Clicked ${r}.`))
      if (a.x === undefined || a.y === undefined) return Effect.succeed(text("Give a ref from the snapshot, or both x and y.", true))
      const at = { x: a.x, y: a.y }
      return on(caller, (page) => Effect.as(clickAt(page, at, count), `Clicked at ${at.x}, ${at.y}.`))
    }),
    localToolHandler(Type, (a, caller) =>
      on(caller, (page) =>
        Effect.as(
          type(page, a.ref, a.text, a.clear === true, a.submit === true),
          `Typed ${a.text.length} characters${a.ref === undefined ? "" : ` into ${a.ref}`}.`,
        ),
      ),
    ),
    localToolHandler(Press, (a, caller) => on(caller, (page) => Effect.as(press(page, a.key), `Pressed ${a.key}.`))),
    localToolHandler(Hover, (a, caller) => on(caller, (page) => Effect.as(hover(page, a.ref), `The mouse is over ${a.ref}.`))),
    localToolHandler(Scroll, (a, caller) =>
      on(caller, (page) => Effect.as(scroll(page, a.ref, a.dx ?? 0, a.dy ?? (a.ref === undefined ? 600 : 0)), "Scrolled.")),
    ),
    localToolHandler(Evaluate, (a, caller) =>
      on(caller, (page) => Effect.map(evaluate(page, a.expression), (r) => text(r.ok ? r.text : `It threw: ${r.text}`, !r.ok))),
    ),
    localToolHandler(Screenshot, (_a, caller) =>
      on(caller, (page) =>
        Effect.gen(function* () {
          const info = yield* pageInfo(page)
          return {
            content: [
              { type: "image", data: yield* screenshot(page), mimeType: "image/png" },
              { type: "text", text: labelOf(info.url, info.title) },
            ],
          }
        }),
      ),
    ),
    localToolHandler(Close, (_a, caller) =>
      Effect.gen(function* () {
        const s = yield* browsers.state(caller.task.id)
        if (s?.backend === "desktop") return text("The task's browser is the user's desktop app pane: it's theirs to close.", true)
        yield* browsers.close(caller.task.id)
        return text(s === null ? "The task's browser wasn't open." : "Closed the task's browser.")
      }),
    ),
  ]
})

export const BrowserTools = McpServers.register("browser", browserTools)
