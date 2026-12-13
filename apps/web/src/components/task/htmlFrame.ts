import { FRAME_CSP } from "@huntaway/shared"

declare global {
  interface Window {
    readonly trustedTypes?: { createPolicy: (name: string, rules: Record<string, (s: string) => string>) => unknown } | undefined
  }
}

export { FRAME_CSP }

export const NO_SCRIPT_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; frame-src 'none'; form-action 'none'; base-uri 'none'"

export const cspDoc = (csp: string, body: string, head = "", tail = "") =>
  `<!doctype html><meta http-equiv="Content-Security-Policy" content="${csp}">${head}${body}${tail}`

function keepPlace(y: number, inset: number) {
  const root = document.documentElement
  const pad = (b: number) => (root.style.paddingBottom = b ? `${b}px` : "")
  pad(inset)
  addEventListener("message", (e) => {
    if (e.source === parent && typeof e.data?.iaInset === "number") pad(e.data.iaInset)
  })
  let hold = false
  const stop = () => (hold = false)
  for (const type of ["wheel", "touchstart", "keydown", "pointerdown"]) addEventListener(type, stop, { capture: true, passive: true })
  addEventListener("load", () => {
    if (!y) return
    scrollTo(0, y)
    hold = true
    const until = performance.now() + 3000
    new ResizeObserver(() => hold && performance.now() < until && scrollTo(0, y)).observe(document.documentElement)
  })
  addEventListener("scroll", () => parent.postMessage({ iaScroll: scrollY }, "*"), { passive: true })
}

export function linksInNewTabs() {
  const board = top
  const ask = (url: string) => {
    try {
      board?.postMessage({ iaOpen: new URL(url, document.baseURI).href }, "*")
    } catch {
      /* not a URL */
    }
  }
  addEventListener("click", (e) => {
    if (e.defaultPrevented) return
    const a = e.target instanceof Element ? e.target.closest("a[href], area[href]") : null
    const href = a?.getAttribute("href")?.trim() ?? ""
    if (!a || !href || href.startsWith("#") || /^javascript:/i.test(href)) return
    e.preventDefault()
    ask(href)
  })
  window.open = (url?: string | URL) => {
    if (url) ask(String(url))
    return null
  }
}

export function noWebRtc() {
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) Reflect.deleteProperty(window, name)
  window.trustedTypes?.createPolicy("default", { createHTML: (s: string) => s, createScript: (s: string) => s, createScriptURL: (s: string) => s })
  const blobs = new Map<string, Blob>()
  const createObjectURL = URL.createObjectURL.bind(URL)
  const revokeObjectURL = URL.revokeObjectURL.bind(URL)
  URL.createObjectURL = (obj: Blob | MediaSource) => {
    const url = createObjectURL(obj)
    if (obj instanceof Blob) blobs.set(url, obj)
    return url
  }
  URL.revokeObjectURL = (url: string) => {
    blobs.delete(url)
    revokeObjectURL(url)
  }
  const policy = 'self.trustedTypes?.createPolicy("default", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s });'
  const PageWorker = Worker
  window.Worker = class extends PageWorker {
    constructor(url: string | URL, options?: WorkerOptions) {
      const href = String(url)
      const blob = options?.type === "module" ? undefined : blobs.get(href)
      const own = blob ? createObjectURL(blob) : options?.type !== "module" && /^data:/i.test(href) ? href : null
      const script = `${policy}\nimportScripts(decodeURIComponent("${own === null ? "" : encodeURIComponent(own)}"));`
      super(own ? createObjectURL(new Blob([script], { type: "text/javascript" })) : url, options)
    }
  }
}

let boardInput = -Infinity
let tracking = false
const note = (e: Event) => e.isTrusted && (boardInput = performance.now())
export function trackBoardInput() {
  if (tracking) return
  tracking = true
  for (const type of ["pointerdown", "pointerup", "touchend", "keydown"]) addEventListener(type, note, true)
}

const ACTIVATION_MS = 5500
export const followsFrameInput = (frame: HTMLIFrameElement | null) =>
  !!frame && navigator.userActivation?.isActive && document.activeElement === frame && performance.now() - boardInput > ACTIVATION_MS

export const openable = (url: string) => /^(https?|mailto):/i.test(url)

const isWindow = (s: MessageEventSource): s is Window => !(s instanceof MessagePort) && !(typeof ServiceWorker !== "undefined" && s instanceof ServiceWorker)

export function fromFrame(frame: HTMLIFrameElement | null, source: MessageEventSource | null) {
  let w = source === null || !isWindow(source) ? null : source
  for (let i = 0; w && i < 4; i++, w = w.parent === w ? null : w.parent) if (w === frame?.contentWindow) return true
  return false
}

export const frameDoc = (html: string, y: number, inset: number) =>
  cspDoc(
    FRAME_CSP,
    `\n${html}\n`,
    `<script>(${String(noWebRtc)})()</script>`,
    `<script>(${String(keepPlace)})(${y},${inset});(${String(linksInNewTabs)})()</script>`,
  )
