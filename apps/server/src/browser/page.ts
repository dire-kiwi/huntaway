import { Effect, Option, Schema } from "effect"
import { isRecord, jsonText, nextEvent, num, str } from "./cdp.ts"
import type { CdpError, CdpEvent, CdpPage, CdpResult } from "./cdp.ts"
import { formatSnapshot, parseRef } from "./snapshot.ts"

export class PageRefused extends Schema.TaggedError<PageRefused, { readonly brand: unique symbol }>()("PageRefused", { reason: Schema.String }) {}
export const LOAD_TIMEOUT = "15 seconds"
export type PageInfo = { readonly url: string; readonly title: string }

const SHIFT = 8
const MODIFIERS: Readonly<Record<string, number>> = { Alt: 1, Control: 2, Ctrl: 2, Meta: 4, Command: 4, Cmd: 4, Shift: SHIFT }
type KeyDef = { readonly key: string; readonly code: string; readonly keyCode: number; readonly text?: string }
const NAMED: Readonly<Record<string, KeyDef>> = {
  ...Object.fromEntries(
    "Tab:9 Escape:27 Backspace:8 Delete:46 ArrowUp:38 ArrowDown:40 ArrowLeft:37 ArrowRight:39 Home:36 End:35 PageUp:33 PageDown:34 Insert:45"
      .split(" ")
      .map((e) => {
        const [code, n] = e.split(":")
        return [code, { key: code, code, keyCode: Number(n) }]
      }),
  ),
  Enter: { key: "Enter", code: "Enter", keyCode: 13, text: "\r" },
  Space: { key: " ", code: "Space", keyCode: 32, text: " " },
  ...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, { key: `F${i + 1}`, code: `F${i + 1}`, keyCode: 112 + i }])),
}
const ALIASES: Readonly<Record<string, string>> = {
  Esc: "Escape",
  Return: "Enter",
  Up: "ArrowUp",
  Down: "ArrowDown",
  Left: "ArrowLeft",
  Right: "ArrowRight",
  " ": "Space",
}
const parseKeys = (spec: string) => {
  const parts = spec === "+" ? ["+"] : spec.split("+").filter(Boolean)
  const last = parts.pop()
  if (last === undefined) return null
  let modifiers = 0
  for (const m of parts) {
    const bit = MODIFIERS[m]
    if (bit === undefined) return null
    modifiers |= bit
  }
  const upper = last.toUpperCase()
  const def =
    NAMED[ALIASES[last] ?? last] ??
    (Array.from(last).length !== 1
      ? null
      : /^[a-z]$/iu.test(last)
        ? { key: last, code: `Key${upper}`, keyCode: upper.charCodeAt(0), text: last }
        : /^\d$/u.test(last)
          ? { key: last, code: `Digit${last}`, keyCode: last.charCodeAt(0), text: last }
          : { key: last, code: "", keyCode: 0, text: last })
  return def === null
    ? null
    : { key: def.key, code: def.code, windowsVirtualKeyCode: def.keyCode, modifiers, text: (modifiers & ~SHIFT) === 0 ? def.text : undefined }
}

const refused = (reason: string) => new PageRefused({ reason })
const isLoad = (e: CdpEvent) => e.method === "Page.loadEventFired"
const isSettled = (e: CdpEvent) => isLoad(e) || e.method === "Page.frameStoppedLoading" || e.method === "Page.navigatedWithinDocument"
const isMainStart = (e: CdpEvent) =>
  e.method === "Page.frameStartedLoading" || (e.method === "Page.frameRequestedNavigation" && str(e.params, "disposition") === "currentTab")
const isMainCommit = (e: CdpEvent) => e.method === "Page.frameNavigated" && isRecord(e.params["frame"]) && e.params["frame"]["parentId"] === undefined
const stop = (page: CdpPage) => page.send("Page.stopLoading", {}, "5 seconds").pipe(Effect.ignore)

export const preparePage = (page: CdpPage) =>
  Effect.forEach(["Page", "Runtime", "DOM", "Accessibility"], (d) => page.send(`${d}.enable`), { concurrency: 1, discard: true })

export const pageInfo = (page: CdpPage): Effect.Effect<PageInfo, CdpError> =>
  Effect.map(page.send("Runtime.evaluate", { expression: "[location.href, document.title]", returnByValue: true }), (r) => {
    const v = isRecord(r["result"]) ? r["result"]["value"] : undefined
    return Array.isArray(v) ? { url: String(v[0] ?? ""), title: String(v[1] ?? "") } : { url: "", title: "" }
  })

const settling = <A, E>(page: CdpPage, action: Effect.Effect<A, E>) =>
  Effect.scoped(
    Effect.gen(function* () {
      const sub = yield* page.subscribe
      const out = yield* action
      const started = yield* nextEvent(page, sub, (e) => isMainStart(e) || isLoad(e), "400 millis")
      if (Option.isNone(started) || isLoad(started.value)) return out
      const next = yield* nextEvent(page, sub, (e) => isSettled(e) || isMainCommit(e), LOAD_TIMEOUT)
      if (Option.isNone(next)) yield* stop(page)
      else if (!isSettled(next.value)) yield* nextEvent(page, sub, isSettled, LOAD_TIMEOUT)
      return out
    }),
  )

export const navigate = (page: CdpPage, url: string) =>
  Effect.scoped(
    Effect.gen(function* () {
      const sub = yield* page.subscribe
      const r = yield* page
        .send("Page.navigate", { url }, LOAD_TIMEOUT)
        .pipe(Effect.catchTag("CdpError", (e) => Effect.andThen(stop(page), Effect.fail(refused(`${url} didn't load: ${e.reason}, so it was stopped.`)))))
      const failed = str(r, "errorText")
      if (failed !== "") {
        yield* nextEvent(page, sub, isMainCommit, "2 seconds")
        return yield* refused(`${url} didn't load: ${failed}`)
      }
      if (str(r, "loaderId") !== "") yield* nextEvent(page, sub, isLoad, LOAD_TIMEOUT)
      return yield* Effect.void
    }),
  )

export const history = (page: CdpPage, go: "back" | "forward" | "reload") =>
  Effect.gen(function* () {
    if (go === "reload") return yield* Effect.asVoid(settling(page, page.send("Page.reload")))
    const h = yield* page.send("Page.getNavigationHistory")
    const entry: unknown = (Array.isArray(h["entries"]) ? h["entries"] : [])[num(h, "currentIndex") + (go === "back" ? -1 : 1)]
    if (!isRecord(entry)) return yield* refused(`There's no page to go ${go} to.`)
    return yield* Effect.asVoid(settling(page, page.send("Page.navigateToHistoryEntry", { entryId: num(entry, "id") })))
  })

export const snapshot = (page: CdpPage) =>
  Effect.map(page.send("Accessibility.getFullAXTree", {}), (r) => formatSnapshot(Array.isArray(r["nodes"]) ? r["nodes"] : []))

const nodeOf = (ref: string) => {
  const id = parseRef(ref)
  return id === null ? Effect.fail(refused(`${ref} isn't a ref: give one from the latest snapshot, like e12.`)) : Effect.succeed(id)
}
const domCall = (page: CdpPage, ref: string, backendNodeId: number, method: string) =>
  page.send(method, { backendNodeId }).pipe(Effect.mapError((e) => refused(`${ref} isn't on the page any more (${e.reason}): take a new snapshot.`)))

const centreOf = (page: CdpPage, ref: string) =>
  Effect.gen(function* () {
    const id = yield* nodeOf(ref)
    yield* domCall(page, ref, id, "DOM.scrollIntoViewIfNeeded")
    const q = yield* domCall(page, ref, id, "DOM.getContentQuads")
    const quad: unknown = Array.isArray(q["quads"]) ? q["quads"][0] : undefined
    if (!Array.isArray(quad) || quad.length < 8) return yield* refused(`${ref} has no size on the page (hidden?), so it can't be clicked.`)
    return { x: [0, 2, 4, 6].reduce((a, i) => a + Number(quad[i]), 0) / 4, y: [1, 3, 5, 7].reduce((a, i) => a + Number(quad[i]), 0) / 4 }
  })

export const clickAt = (page: CdpPage, at: { readonly x: number; readonly y: number }, count = 1, modifiers = 0) =>
  settling(
    page,
    Effect.gen(function* () {
      yield* page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y, modifiers })
      for (let n = 1; n <= count; n++) {
        yield* page.send("Input.dispatchMouseEvent", { type: "mousePressed", x: at.x, y: at.y, button: "left", buttons: 1, clickCount: n, modifiers })
        yield* page.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: at.x, y: at.y, button: "left", buttons: 0, clickCount: n, modifiers })
      }
    }),
  )

export const click = (page: CdpPage, ref: string, count = 1) => Effect.flatMap(centreOf(page, ref), (at) => clickAt(page, at, count))
export const hover = (page: CdpPage, ref: string) =>
  Effect.flatMap(centreOf(page, ref), (at) => page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: at.x, y: at.y }))

const CLEAR =
  'function(){if(this.isContentEditable)this.textContent="";else if("value"in this)this.value="";this.dispatchEvent(new Event("input",{bubbles:true}))}'

export const press = (page: CdpPage, spec: string) =>
  Effect.gen(function* () {
    const k = parseKeys(spec)
    if (k === null) return yield* refused(`${spec} isn't a key: use names like Enter, Tab, Escape, ArrowDown, a, Control+a, Shift+Tab.`)
    const base = { key: k.key, code: k.code, windowsVirtualKeyCode: k.windowsVirtualKeyCode, modifiers: k.modifiers }
    return yield* settling(
      page,
      Effect.andThen(
        page.send(
          "Input.dispatchKeyEvent",
          k.text === undefined ? { type: "rawKeyDown", ...base } : { type: "keyDown", ...base, text: k.text, unmodifiedText: k.text },
        ),
        page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base }),
      ),
    )
  })

export const type = (page: CdpPage, ref: string | undefined, text: string, clear: boolean, submit: boolean) =>
  Effect.gen(function* () {
    if (ref !== undefined) {
      const id = yield* nodeOf(ref)
      yield* domCall(page, ref, id, "DOM.scrollIntoViewIfNeeded")
      yield* domCall(page, ref, id, "DOM.focus")
      if (clear) {
        const r = yield* domCall(page, ref, id, "DOM.resolveNode")
        const objectId = isRecord(r["object"]) ? str(r["object"], "objectId") : ""
        if (objectId !== "") yield* page.send("Runtime.callFunctionOn", { objectId, functionDeclaration: CLEAR })
      }
    }
    if (text !== "") yield* page.send("Input.insertText", { text })
    if (submit) yield* press(page, "Enter")
  })

export const scroll = (page: CdpPage, ref: string | undefined, dx: number, dy: number): Effect.Effect<void, CdpError | PageRefused> =>
  ref !== undefined
    ? Effect.flatMap(nodeOf(ref), (id) => Effect.asVoid(domCall(page, ref, id, "DOM.scrollIntoViewIfNeeded")))
    : Effect.gen(function* () {
        const m = yield* page.send("Page.getLayoutMetrics")
        const v = isRecord(m["cssVisualViewport"]) ? m["cssVisualViewport"] : undefined
        yield* page.send("Input.dispatchMouseEvent", {
          type: "mouseWheel",
          x: num(v, "clientWidth", 800) / 2,
          y: num(v, "clientHeight", 600) / 2,
          deltaX: dx,
          deltaY: dy,
        })
        yield* page
          .send(
            "Runtime.evaluate",
            { expression: "new Promise((d)=>requestAnimationFrame(()=>requestAnimationFrame(()=>d(true))))", awaitPromise: true },
            "1 second",
          )
          .pipe(Effect.ignore)
      })

export const evaluate = (page: CdpPage, expression: string) =>
  Effect.gen(function* () {
    const r: CdpResult = yield* page.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true }, LOAD_TIMEOUT)
    const thrown = r["exceptionDetails"]
    if (isRecord(thrown)) {
      const ex = isRecord(thrown["exception"]) ? thrown["exception"] : undefined
      return { ok: false, text: str(ex, "description") || str(thrown, "text") || "it threw" }
    }
    const result = isRecord(r["result"]) ? r["result"] : {}
    const value = "value" in result ? result["value"] : result["description"]
    const shown = value === undefined ? "undefined" : typeof value === "string" ? value : jsonText(value, true)
    return { ok: true, text: shown.length > 30_000 ? `${shown.slice(0, 30_000)}\n[… ${shown.length - 30_000} more characters]` : shown }
  })

export const screenshot = (page: CdpPage) => Effect.map(page.send("Page.captureScreenshot", { format: "png" }, "20 seconds"), (r) => str(r, "data"))
