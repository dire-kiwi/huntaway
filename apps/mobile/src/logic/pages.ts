import { FRAME_CSP } from "@huntaway/shared"
import { Option, Schema } from "effect"

const Json = Schema.fromJsonString(Schema.Unknown)
const decodeJson = Schema.decodeUnknownOption(Json)
const encodeJson = Schema.encodeUnknownOption(Json)

export const parseJson = (text: string | null | undefined): unknown => (text == null ? undefined : Option.getOrUndefined(decodeJson(text)))
export const toJson = (value: unknown): string => Option.getOrElse(encodeJson(value), () => "null")

export type PageRef = { readonly plugin: string; readonly path: string; readonly search: string }
export type DocRef = { readonly page: PageRef; readonly slug: string; readonly version: number | null }
export type FrameContext = {
  readonly host: string
  readonly plugin: string
  readonly slot: "page" | "settings" | "task"
  readonly path: string
  readonly task_id: string | null
}
export type Target =
  | ({ readonly kind: "page" } & PageRef)
  | { readonly kind: "task"; readonly id: string }
  | { readonly kind: "web"; readonly path: string }
  | { readonly kind: "external"; readonly url: string }
export type FrameMessage =
  | { readonly kind: "call"; readonly id: number; readonly method: string; readonly payload: unknown; readonly host?: string }
  | { readonly kind: "hosts"; readonly id: number }
  | { readonly kind: "navigate"; readonly path: string }
  | { readonly kind: "openTask"; readonly id: string }
  | { readonly kind: "height"; readonly height: number }
  | { readonly kind: "scroll"; readonly y: number }
  | { readonly kind: "open"; readonly url: string }
export type FrameReply =
  | {
      readonly iaPluginReply:
        | { readonly id: number; readonly ok: true; readonly value: unknown }
        | { readonly id: number; readonly ok: false; readonly error: string }
    }
  | { readonly iaPluginEvent: unknown; readonly host: string }
  | { readonly iaPluginHosts: unknown }

export const FRAME_ORIGIN = "http://board.invalid"
const PLUGIN_ID = /^[a-z][a-z0-9_]{0,31}$/
const BOARD_PAGES = new Set(["profile", "assistant", "settings", "analytics", "guide", "hosts", "t", "g", "p", "api", "plugins", "assets"])
const OWN_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]"])
const WEB = /^(https?):\/\/([^/?#\s@]+)((?:\/[^?#\s]*)?)(?:\?([^#\s]*))?(?:#\S*)?$/i
const LOCAL = /^(\/[^?#\s]*)(?:\?([^#\s]*))?(?:#\S*)?$/

const decode = (s: string): string => {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}

export const pagePath = (path: string): string => path.split("/").filter(Boolean).map(decode).join("/")
export const pageHref = (p: PageRef): string => `/${p.plugin}/${p.path}${p.search ? `?${p.search}` : ""}`
export const frameBase = (p: PageRef): string => `${FRAME_ORIGIN}${pageHref(p)}`
export const openable = (url: string): boolean => /^(https?|mailto):/i.test(url)

export function targetOfPath(pathname: string, search = ""): Target {
  const [first = "", second] = pathname.split("/").filter(Boolean)
  if (first === "t" && second !== undefined) return { kind: "task", id: second }
  if (!BOARD_PAGES.has(first) && PLUGIN_ID.test(first))
    return { kind: "page", plugin: first, path: pathname.replace(/^\/+/, "").slice(first.length).replace(/^\/+/, ""), search }
  return { kind: "web", path: `${pathname}${search ? `?${search}` : ""}` }
}

const webParts = (url: string) => {
  const m = WEB.exec(url.trim())
  if (!m) return null
  const host = (m[2] ?? "").toLowerCase()
  return { origin: `${(m[1] ?? "").toLowerCase()}://${host}`, host: host.replace(/:\d+$/, ""), path: m[3] ?? "", search: m[4] ?? "" }
}

const pathParts = (path: string) => {
  const m = path.startsWith("//") ? null : LOCAL.exec(path.trim())
  return m ? { path: m[1] ?? "", search: m[2] ?? "" } : null
}

export const queryOf = (search: string): Readonly<Record<string, string>> =>
  Object.fromEntries(
    search
      .split("&")
      .filter(Boolean)
      .map((pair) => {
        const at = pair.indexOf("=")
        const [k, v] = at < 0 ? [pair, ""] : [pair.slice(0, at), pair.slice(at + 1)]
        return [decode(k.replaceAll("+", " ")), decode(v.replaceAll("+", " "))]
      }),
  )

export const targetOfBoardPath = (path: string): Target | null => {
  const parts = pathParts(path)
  return parts && targetOfPath(parts.path, parts.search)
}

export function frameLink(url: string): Target | null {
  const given = url.trim()
  const u = webParts(given)
  if (u?.origin === FRAME_ORIGIN) return targetOfPath(u.path || "/", u.search)
  return openable(given) && (u !== null || /^mailto:\S+$/i.test(given)) ? { kind: "external", url: given } : null
}

function docIn(pathname: string, search = ""): DocRef | null {
  for (let i = pathname.indexOf("/docs/"); i >= 0; i = pathname.indexOf("/docs/", i + 1)) {
    const path = pathname.slice(i + 6)
    const [profile, d, slug, ...rest] = path.split("/").filter(Boolean)
    if (profile === undefined || d !== "d" || slug === undefined) continue
    const version = rest[0] === "-" && rest[1] === "v" && /^[0-9]{1,15}$/.test(rest[2] ?? "") ? Number(rest[2]) : null
    return { page: { plugin: "docs", path, search }, slug: decode(slug), version }
  }
  return null
}

export function publishedDoc(content: string): DocRef | null {
  const parsed = parseJson(content)
  if (typeof parsed !== "object" || parsed === null) return null
  const out: Readonly<Record<string, unknown>> = Object.fromEntries(Object.entries(parsed))
  const url = typeof out["version_url"] === "string" ? out["version_url"] : out["url"]
  if (typeof url !== "string") return null
  const doc = docIn(webParts(url)?.path ?? pathParts(url)?.path ?? "")
  return doc && { ...doc, version: doc.version ?? (typeof out["version"] === "number" ? out["version"] : null) }
}

export function messageLink(link: string, boardUrl: string): Target | null {
  const given = link.trim()
  const local = pathParts(given)
  if (local !== null) return targetOfPath(local.path, local.search)
  const u = webParts(given)
  if (u === null) return /^mailto:\S+$/i.test(given) ? { kind: "external", url: given } : null
  const ours = u.origin === boardUrl.toLowerCase()
  if (ours || OWN_HOSTS.has(u.host)) {
    const doc = docIn(u.path, u.search)
    if (doc !== null) return { kind: "page", ...doc.page }
    if (ours) return targetOfPath(u.path || "/", u.search)
  }
  return { kind: "external", url: given }
}

const GUARD = String.raw`function(){["RTCPeerConnection","webkitRTCPeerConnection"].forEach(function(n){try{delete window[n]}catch(e){}});var id=function(s){return s},pol={createHTML:id,createScript:id,createScriptURL:id};if(window.trustedTypes)window.trustedTypes.createPolicy("default",pol);var blobs=new Map(),mk=URL.createObjectURL.bind(URL),rm=URL.revokeObjectURL.bind(URL);URL.createObjectURL=function(o){var u=mk(o);if(o instanceof Blob)blobs.set(u,o);return u};URL.revokeObjectURL=function(u){blobs.delete(u);rm(u)};var p='self.trustedTypes&&self.trustedTypes.createPolicy("default",{createHTML:function(s){return s},createScript:function(s){return s},createScriptURL:function(s){return s}});',W=window.Worker;if(W)window.Worker=class extends W{constructor(u,o){var h=String(u),cl=!o||o.type!=="module",b=cl?blobs.get(h):undefined,own=b?mk(b):cl&&/^data:/i.test(h)?h:null;super(own?mk(new Blob([p+'\nimportScripts(decodeURIComponent("'+encodeURIComponent(own)+'"));'],{type:"text/javascript"})):u,o)}}}`

const BRIDGE = String.raw`function(context,base,report,y){var nat=function(){return window.ReactNativeWebView},send=function(m){var n=nat();if(n)n.postMessage(JSON.stringify(m));else if(parent!==window)parent.postMessage(m,"*")},post=function(m){send({iaPlugin:m})},wait=new Map(),ls=[],hls=[],next=0,req=function(m){return new Promise(function(resolve,reject){wait.set(++next,{resolve:resolve,reject:reject});m.id=next;post(m)})};window.huntaway={context:context,call:function(method,payload,opts){var m={kind:"call",method:method,payload:payload===undefined?null:payload},h=opts&&opts.host;if(typeof h==="string"&&h!==context.host)m.host=h;return req(m)},hosts:function(){return req({kind:"hosts"})},onHosts:function(fn){hls.push(fn)},navigate:function(path){post({kind:"navigate",path:path})},openTask:function(id){post({kind:"openTask",id:id})},onEvent:function(fn,opts){ls.push({fn:fn,every:!!(opts&&opts.everyHost)})}};var deliver=function(d){if(!d||typeof d!=="object")return;var r=d.iaPluginReply;if(r&&typeof r.id==="number"){var w=wait.get(r.id);wait.delete(r.id);if(w){if(r.ok)w.resolve(r.value);else w.reject(new Error(String(r.error)))}}if(d.iaPluginEvent){var h=typeof d.host==="string"?d.host:context.host;ls.forEach(function(l){if(l.every||h===context.host)l.fn(d.iaPluginEvent,h)})}if(Array.isArray(d.iaPluginHosts))hls.forEach(function(fn){fn(d.iaPluginHosts)})};window.__huntawayDeliver=deliver;addEventListener("message",function(e){if(!nat()&&e.source===parent)deliver(e.data)});var ask=function(u){try{send({iaOpen:new URL(u,base).href})}catch(e){}};window.__huntawayLinks=function(){delete window.__huntawayLinks;addEventListener("click",function(e){if(e.defaultPrevented)return;var a=e.target instanceof Element?e.target.closest("a[href],area[href]"):null,href=a?(a.getAttribute("href")||"").trim():"";if(!a||!href||href.charAt(0)==="#"||/^javascript:/i.test(href))return;e.preventDefault();ask(href)});window.open=function(u){if(u)ask(String(u));return null}};if(report){var tell=function(){post({kind:"height",height:Math.ceil(document.documentElement.getBoundingClientRect().height)})};addEventListener("load",tell);new ResizeObserver(tell).observe(document.documentElement)}else{var hold=false,pend=0,rel=function(){hold=false};["wheel","touchstart","keydown","pointerdown"].forEach(function(t){addEventListener(t,rel,{capture:true,passive:true})});addEventListener("load",function(){if(!y)return;scrollTo(0,y);hold=true;var end=Date.now()+3000;new ResizeObserver(function(){if(hold&&Date.now()<end)scrollTo(0,y)}).observe(document.documentElement)});addEventListener("scroll",function(){if(!pend)pend=setTimeout(function(){pend=0;post({kind:"scroll",y:Math.round(scrollY)})},200)},{passive:true})}}`

const arg = (v: unknown): string => toJson(v).replace(/</g, "\\u003c")

export const frameDocument = (
  html: string,
  o: { readonly vars: string; readonly context: FrameContext; readonly base: string; readonly report: boolean; readonly y?: number },
): string =>
  `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${FRAME_CSP}">` +
  `<meta name="viewport" content="width=device-width,initial-scale=1">` +
  `<script>(${GUARD})();(${BRIDGE})(${arg(o.context)},${arg(o.base)},${o.report},${Math.max(0, Math.round(o.y ?? 0))})</script>` +
  `<style>:root{${o.vars}}html,body{margin:0}html{-webkit-text-size-adjust:100%;${o.report ? "overflow:hidden" : "background:var(--color-bg)"}}</style>\n` +
  `${html}\n<script>window.__huntawayLinks&&window.__huntawayLinks()</script>`

const field = (o: object, key: string): unknown => Reflect.get(o, key)
const finite = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null)

export function frameMessage(data: unknown): FrameMessage | null {
  if (typeof data !== "object" || data === null) return null
  const open = field(data, "iaOpen")
  if (typeof open === "string") return { kind: "open", url: open }
  const m = field(data, "iaPlugin")
  if (typeof m !== "object" || m === null) return null
  const kind = field(m, "kind")
  const id = field(m, "id")
  if (kind === "call") {
    const method = field(m, "method")
    const host = field(m, "host")
    return typeof id === "number" && typeof method === "string"
      ? { kind, id, method, payload: field(m, "payload"), ...(typeof host === "string" ? { host } : {}) }
      : null
  }
  if (kind === "hosts") return typeof id === "number" ? { kind, id } : null
  if (kind === "navigate") {
    const path = field(m, "path")
    return typeof path === "string" && path.startsWith("/") && !path.startsWith("//") ? { kind, path } : null
  }
  if (kind === "openTask") return typeof id === "string" ? { kind, id } : null
  if (kind === "height") {
    const h = finite(field(m, "height"))
    return h === null ? null : { kind, height: Math.min(Math.max(h, 0), 4000) }
  }
  if (kind === "scroll") {
    const y = finite(field(m, "y"))
    return y === null ? null : { kind, y: Math.max(y, 0) }
  }
  return null
}

export const deliverScript = (reply: FrameReply): string => `window.__huntawayDeliver&&window.__huntawayDeliver(${arg(reply)});true;`
