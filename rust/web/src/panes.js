// The desktop app's own browser panes (HE-62; BrowserWebview.tsx), the page's side of huntaway-ui's `webview`: each
// pane is the app's <webview> in a layer over the canvas, placed where GPUI laid the pane out, or kept off-screen at a
// page's size (and hidden from readers) while it's closed, so its page stays and still draws for the agent. Its events
// go back to Rust (`emit(id, kind, json)`); once the preload's `paneDebugger` has taken the webview, the server's socket
// (`relay`) brings DevTools protocol commands for it, and takes back its answers and events.

/** The most one part of a pane's message holds, and the most parts (packages/shared's paneParts, HE-71). */
const PANE_PART = 1024 * 1024
const PANE_MAX_PARTS = 100

/** A message as the websocket messages that carry it: itself, or `{"parts":n}` and its UTF-8 in `n` parts. */
function paneParts(text) {
  if (text.length <= PANE_PART) return [text]
  const bytes = new TextEncoder().encode(text)
  const n = Math.ceil(bytes.byteLength / PANE_PART)
  if (n > PANE_MAX_PARTS) return null
  const parts = [`{"parts":${n}}`]
  for (let i = 0; i < n; i++) parts.push(bytes.subarray(i * PANE_PART, (i + 1) * PANE_PART))
  return parts
}

const field = (v, key) => (typeof v === "object" && v !== null ? v[key] : undefined)
const text = (v, key) => {
  const x = field(v, key)
  return typeof x === "string" ? x : typeof x === "number" ? String(x) : ""
}
const isFn = (v) => typeof v === "function"

/** The preload's bridge to the pane's debugger, or null outside the app (paneDebugger in BrowserWebview.tsx). */
function bridge() {
  const d = field(window.huntawayDesktop, "paneDebugger")
  if (typeof d !== "object" || d === null) return null
  if (!["attach", "send", "detach", "onEvent", "onDetached"].every((k) => isFn(d[k]))) return null
  const unsubscriber = (v) => () => {
    if (isFn(v)) v()
  }
  return {
    attach: (id) => Promise.resolve(d.attach(id)),
    send: (id, method, params) => Promise.resolve(d.send(id, method, params)),
    detach: (id) => void d.detach(id),
    onEvent: (f) => unsubscriber(d.onEvent(f)),
    onDetached: (f) => unsubscriber(d.onDetached(f)),
  }
}

/** The pages' own session, as the React app's (the main process gives every pane it). */
const PARTITION = "persist:huntaway-browser"
const HIDDEN = "position:fixed;top:0;left:-300vw;width:1280px;height:800px;pointer-events:none;overflow:hidden"

let emit = () => {}
let layer = null
let next = 1
const panes = new Map()
// The proxy the app was last given (HE-67): a pane's first page waits for it.
let proxied = Promise.resolve()

export function panes_install(f) {
  emit = (id, kind, v = {}) => f(id, kind, JSON.stringify(v))
}

export function pane_bridge() {
  return bridge() !== null
}

function theLayer() {
  if (layer?.isConnected) return layer
  layer = document.createElement("div")
  layer.setAttribute("data-panes", "")
  layer.style.cssText = "position:fixed;left:0;top:0;width:0;height:0;overflow:visible;z-index:1;pointer-events:none"
  document.body.append(layer)
  return layer
}

export function pane_open() {
  const id = next++
  const box = document.createElement("div")
  box.style.cssText = HIDDEN
  box.setAttribute("aria-hidden", "true")
  theLayer().append(box)
  panes.set(id, { id, box, wv: null, src: "", relay: null, at: null })
  return id
}

export function pane_proxy(proxy) {
  const set = field(window.huntawayDesktop, "setBrowserProxy")
  if (!isFn(set)) return
  proxied = Promise.resolve(set.call(window.huntawayDesktop, proxy === "" ? null : proxy)).catch(() => undefined)
}

export function pane_load(id, url) {
  const p = panes.get(id)
  if (!p) return
  if (p.wv) {
    // A failure comes as did-fail-load.
    p.wv.loadURL?.(url)?.catch?.(() => undefined)
    return
  }
  if (p.src) return
  p.src = url
  void proxied.then(() => {
    if (panes.get(id) !== p || p.wv) return
    const wv = document.createElement("webview")
    wv.setAttribute("src", url)
    wv.setAttribute("partition", PARTITION)
    // Electron looks for the attribute, whatever its value: popups open in the pane.
    wv.setAttribute("allowpopups", "true")
    wv.style.cssText = "position:absolute;inset:0;width:100%;height:100%;background:#fff;display:flex"
    p.wv = wv
    listen(p)
    p.box.append(wv)
  })
}

function navState(p) {
  try {
    emit(p.id, "nav", { back: !!p.wv.canGoBack(), forward: !!p.wv.canGoForward() })
  } catch {
    // Not attached yet.
  }
}

function listen(p) {
  const wv = p.wv
  const navigated = (e) => {
    if (field(e, "isMainFrame") === false) return
    emit(p.id, "navigated", { url: text(e, "url") })
    navState(p)
  }
  const on = {
    "did-start-loading": () => emit(p.id, "loading", { on: true }),
    "did-stop-loading": () => {
      emit(p.id, "loading", { on: false })
      navState(p)
    },
    "did-navigate": navigated,
    "did-navigate-in-page": navigated,
    "did-fail-load": (e) => {
      const code = Number(field(e, "errorCode"))
      // -3 is ERR_ABORTED: a navigation that another replaced.
      if (field(e, "isMainFrame") === true && code !== -3)
        emit(p.id, "failed", { message: `Couldn't load ${text(e, "validatedURL")}: ${text(e, "errorDescription") || `error ${code}`}` })
    },
    "page-title-updated": (e) => emit(p.id, "title", { title: text(e, "title") }),
    "dom-ready": () => {
      navState(p)
      attach(p)
    },
  }
  for (const [type, f] of Object.entries(on)) wv.addEventListener(type, f)
}

/** The webview given to the debugger once it's ready, for as long as the pane is here. */
function attach(p) {
  const b = bridge()
  if (!b || p.debugId != null || p.closed) return
  const id = p.wv.getWebContentsId()
  void b.attach(id).then((answer) => {
    if (p.closed) return
    const refused = field(answer, "error")
    if (typeof refused === "string") {
      emit(p.id, "relay", { on: false, problem: refused })
      return
    }
    p.debugId = id
    p.unsubscribe = [
      b.onEvent((from, method, params) => {
        if (from === id) send(p, { method, params })
      }),
      b.onDetached((from) => {
        if (from !== id) return
        p.debugId = null
        p.relay?.close()
        emit(p.id, "relay", { on: false, problem: "The page's debugger was let go: the agent can't use this browser until the pane opens again." })
      }),
    ]
    emit(p.id, "attached")
  })
}

/** A big answer (a long page's accessibility tree, a screenshot) goes in parts, under the server's websocket limit. */
function send(p, v) {
  const ws = p.relay
  if (ws?.readyState !== WebSocket.OPEN) return
  const parts = paneParts(JSON.stringify(v))
  if (parts === null) {
    const cmd = field(v, "id")
    if (typeof cmd === "number") ws.send(JSON.stringify({ id: cmd, error: { message: "the answer is too big to pass on (over 100 MiB)" } }))
    return
  }
  for (const part of parts) ws.send(part)
}

export function pane_relay(id, url) {
  const p = panes.get(id)
  const b = bridge()
  if (!p || !b || p.debugId == null) return
  const ws = new WebSocket(url)
  p.relay = ws
  ws.addEventListener("open", () => emit(id, "relay", { on: true, problem: null }))
  // A command of the server's goes to the webview's debugger; its answer comes back with the command's id.
  ws.addEventListener("message", (e) => {
    let m
    try {
      m = typeof e.data === "string" ? JSON.parse(e.data) : undefined
    } catch {
      return
    }
    const cmd = field(m, "id")
    const method = field(m, "method")
    if (typeof cmd !== "number" || typeof method !== "string" || p.debugId == null) return
    void b.send(p.debugId, method, field(m, "params") ?? {}).then(
      (answer) => {
        const failed = field(answer, "error")
        send(p, typeof failed === "string" ? { id: cmd, error: { message: failed } } : { id: cmd, result: field(answer, "result") ?? {} })
      },
      (cause) => send(p, { id: cmd, error: { message: cause instanceof Error ? cause.message : "the pane didn't answer" } }),
    )
  })
  ws.addEventListener("close", () => {
    if (p.relay !== ws) return
    p.relay = null
    if (!p.closed) emit(id, "relay-closed")
  })
}

/** Where the pane shows, in window pixels of the canvas (`shown` false: kept off-screen). */
export function pane_place(id, shown, x, y, w, h, cx, cy, cw, ch, invisible) {
  const p = panes.get(id)
  if (!p) return
  let css
  if (!shown) css = HIDDEN
  else {
    const c = document.querySelector("body > canvas")?.getBoundingClientRect()
    const [ox, oy] = c ? [c.left, c.top] : [0, 0]
    css = `position:fixed;left:${ox + cx}px;top:${oy + cy}px;width:${cw}px;height:${ch}px;overflow:hidden;pointer-events:auto`
  }
  if (p.css !== css) {
    p.box.style.cssText = css
    p.css = css
  }
  p.box.setAttribute("aria-hidden", shown ? "false" : "true")
  if (p.wv) {
    const inner = shown
      ? `position:absolute;left:${x - cx}px;top:${y - cy}px;width:${w}px;height:${h}px;background:#fff;display:flex`
      : "position:absolute;inset:0;width:100%;height:100%;background:#fff;display:flex"
    const css2 = inner + (invisible ? ";visibility:hidden" : "")
    if (p.wvCss !== css2) {
      p.wv.style.cssText = css2
      p.wvCss = css2
    }
  }
}

export function pane_command(id, command) {
  const wv = panes.get(id)?.wv
  if (!wv) return
  const f = { back: "goBack", forward: "goForward", reload: "reload", stop: "stop", devtools: "openDevTools" }[command]
  try {
    if (f && isFn(wv[f])) wv[f]()
  } catch {
    // Not attached yet.
  }
}

export function pane_close(id) {
  const p = panes.get(id)
  if (!p) return
  p.closed = true
  panes.delete(id)
  for (const u of p.unsubscribe ?? []) u()
  p.relay?.close()
  if (p.debugId != null) bridge()?.detach(p.debugId)
  p.box.remove()
}

/** Whether the page is the desktop app's, which forwards ports itself (forwardPort.ts's `desktopForwards`, HE-81). */
export function app_forwards() {
  return isFn(field(window.huntawayDesktop, "forwardPort"))
}

/** The app's forward of the share at `address`: its local URL, or rejects with why there's none (`desktopForward`). */
export async function app_forward(address, port, host) {
  const answer = await window.huntawayDesktop.forwardPort(address, port, host)
  const [url, error] = [field(answer, "url"), field(answer, "error")]
  if (typeof url === "string") return url
  throw new Error(typeof error === "string" ? error : "The desktop app didn't say where it forwarded the port.")
}
