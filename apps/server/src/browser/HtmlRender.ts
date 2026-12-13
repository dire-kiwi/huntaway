import { Effect, FileSystem, Option, PubSub, Schema, Stream } from "effect"
import { Tool } from "effect/ai"
import { Base64 } from "effect/encoding"
import {
  FRAME_CSP,
  HTML_PREVIEW_TOOL,
  HTML_RENDER_COLUMN_WIDTH,
  HTML_RENDER_MAX_TITLE,
  HTML_RENDER_PAGE_RULES,
  HTML_RENDER_TOOL,
  htmlRenderFileName,
  htmlRenderPage,
  imageType,
  inlineImages,
  isImageBytes,
  localImages,
  viewportHeightUnit,
} from "@huntaway/shared"
import { text } from "../desktop/cua.ts"
import { localToolHandler, McpServers } from "../mcp/McpServers.ts"
import { BOARD_SERVER, BoardContent, boardContent, ForPlanning, Rerunnable } from "../mcp/tool.ts"
import { Attachments, MAX_BYTES } from "../tasks/Attachments.ts"
import { Browsers } from "./Browsers.ts"
import { navigate } from "./page.ts"
import { isRecord, num, str } from "./cdp.ts"
import type { CdpPage } from "./cdp.ts"

export const MAX_IMAGE_BYTES = 5 << 20
export const MAX_PAGE_CHARS = 2_000_000
export const SHOWN =
  "The user sees the page in your thread, in place of this call. Don't mention, point to or describe it in your reply: add only what it doesn't already say."

const Html = Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(MAX_PAGE_CHARS)).annotate({ description: "A complete, self-contained HTML page." })

export const HtmlPreview = Tool.make(HTML_PREVIEW_TOOL, {
  description:
    "Load an HTML page in the board's headless browser as the thread would show it, and get back a screenshot (PNG), the " +
    "page's height at that width (the frame's), and its console: logs, warnings, errors, uncaught exceptions and what the " +
    "page's policy refused to load. console.log is a fine way to report your own checks. Use it to check a page and iterate " +
    "on it before html_render. The first preview on a host may download the browser, which takes a minute. " +
    HTML_RENDER_PAGE_RULES,
  parameters: Schema.Struct({
    html: Html,
    width: Schema.optionalKey(
      Schema.Int.annotate({
        description: `The width in CSS pixels, 240 to 1600; ${HTML_RENDER_COLUMN_WIDTH} (the reply column) unless given. About 360 shows a phone.`,
      }),
    ),
  }),
  success: BoardContent,
})
  .annotate(Rerunnable, true)
  .annotate(ForPlanning, true)

export const HtmlRender = Tool.make(HTML_RENDER_TOOL, {
  description:
    "Show a finished HTML page (a chart, table, diagram, collage of screenshots, mockup) in your thread, where the user reads " +
    "your reply: the board keeps the page and shows it in place of this call, as wide as the reply column and as tall as the " +
    "page. Use it when a page says something better than text; check it with html_preview first. The user already sees the " +
    "page, so your reply shouldn't announce it, say where it is or repeat it: add only what the page doesn't say. Its scripts " +
    "run in a sandbox, away from the board; links open in a new tab. " +
    HTML_RENDER_PAGE_RULES,
  parameters: Schema.Struct({
    title: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(HTML_RENDER_MAX_TITLE)).annotate({
      description: "A short name for the page (its file name, and what the full-screen view says).",
    }),
    html: Html,
    height: Schema.optionalKey(
      Schema.Int.annotate({ description: "The page's height in CSS pixels, from html_preview: the frame's until the page has loaded and said its own." }),
    ),
  }),
  success: BoardContent,
}).annotate(ForPlanning, true)

const MIB = (n: number) => `${(n / (1 << 20)).toFixed(1)} MiB`
const MAX_MESSAGES = 60
const WRAPPER_CSP = "frame-src 'none'"
const PREVIEW_URL = "https://preview.huntaway.invalid/"

const readImage = (fs: FileSystem.FileSystem, path: string): Effect.Effect<Option.Option<string>, string> =>
  Effect.gen(function* () {
    const info = yield* fs.stat(path).pipe(Effect.option)
    if (Option.isNone(info) || info.value.type !== "File") return Option.none()
    if (Number(info.value.size) > MAX_IMAGE_BYTES)
      return yield* Effect.fail(`${path} is ${MIB(Number(info.value.size))}; each image may be at most ${MIB(MAX_IMAGE_BYTES)}.`)
    const bytes = yield* fs.stream(path, { bytesToRead: MAX_IMAGE_BYTES + 1 }).pipe(Stream.mkUint8Array, Effect.option)
    if (Option.isNone(bytes) || !isImageBytes(bytes.value)) return Option.none()
    if (bytes.value.length > MAX_IMAGE_BYTES) return yield* Effect.fail(`${path} is larger than ${MIB(MAX_IMAGE_BYTES)}.`)
    return Option.some(`data:${imageType(path)};base64,${Base64.encode(bytes.value)}`)
  })

export const preparePage = (
  fs: FileSystem.FileSystem,
  html: string,
): Effect.Effect<{ readonly html: string; readonly missing: ReadonlyArray<string> }, string> =>
  Effect.gen(function* () {
    const unit = viewportHeightUnit(html)
    if (unit !== null)
      return yield* Effect.fail(
        `The page uses a viewport height unit (${unit}). Its frame grows to fit the page, so a size that follows the viewport grows it again and again: let the content set the height, or use fixed pixel heights.`,
      )
    const images = localImages(html)
    const paths = [...new Set(images.map((i) => i.path))]
    const read = yield* Effect.forEach(paths, (path) => Effect.map(readImage(fs, path), (uri) => [path, uri] as const), { concurrency: 4 })
    const uris = new Map(read.flatMap(([path, uri]) => (Option.isSome(uri) ? [[path, uri.value] as const] : [])))
    const page = inlineImages(html, images, uris)
    const size = new TextEncoder().encode(page).length
    if (size > MAX_BYTES) return yield* Effect.fail(`With its images put in, the page is ${MIB(size)}; the most is ${MIB(MAX_BYTES)}. Use smaller images.`)
    return { html: page, missing: paths.filter((p) => !uris.has(p)) }
  })

const FIT =
  "(()=>{let l=-1;const p=()=>{const b=document.body;if(!b)return;const h=Math.max(b.scrollHeight,Math.ceil(b.getBoundingClientRect().height));" +
  "if(h===l)return;l=h;parent.postMessage({iaHtmlHeight:h},'*')};const s=new ResizeObserver(p);addEventListener('DOMContentLoaded',()=>{" +
  "s.observe(document.body);for(const e of document.body.querySelectorAll('*'))s.observe(e);" +
  "new MutationObserver(p).observe(document.body,{subtree:true,childList:true,attributes:true,characterData:true});p()});" +
  "for(const t of ['load','transitionend','animationend'])addEventListener(t,p)})()"

const CONSOLE =
  "(()=>{const s=(l,t)=>parent.postMessage({iaConsole:[l,String(t)]},'*');const f=(v)=>{if(typeof v==='string')return v;if(v instanceof Error)return String(v);" +
  "try{const j=JSON.stringify(v);return j===undefined?String(v):j}catch{return String(v)}};" +
  "for(const [n,l] of [['log','log'],['debug','log'],['info','info'],['warn','warning'],['error','error']]){const o=console[n];console[n]=(...a)=>(s(l,a.map(f).join(' ')),o.apply(console,a))}" +
  "addEventListener('error',(e)=>s('exception',(e.error?String(e.error):e.message)+' (line '+e.lineno+')'));" +
  "addEventListener('unhandledrejection',(e)=>s('exception','Uncaught (in promise) '+f(e.reason)));" +
  "addEventListener('securitypolicyviolation',(e)=>s('error','The page\\'s policy refused '+(e.blockedURI||'an inline '+e.effectiveDirective)+' ('+e.effectiveDirective+')'));" +
  "for(const d of ['alert','confirm','prompt'])window[d]=(m)=>(s('warning','The page opened a dialog ('+d+': '+(m??'')+'), which the thread\\'s frame ignores.'),d==='confirm'?false:null)})()"

const SETTLE_AND_READ =
  "new Promise((done)=>{const res=(settled)=>done({settled,height:window.iaHeight??0,console:window.iaConsole??[]});" +
  "const late=setTimeout(()=>res(false),10000);const settle=()=>{const tries=Date.now()+2000;" +
  "const wait=()=>(window.iaHeight!==undefined||Date.now()>tries?requestAnimationFrame(()=>requestAnimationFrame(()=>setTimeout(()=>(clearTimeout(late),res(true)),200))):setTimeout(wait,50));" +
  "wait()};if(document.readyState==='complete')settle();else addEventListener('load',settle,{once:true})})"

const attribute = (value: string) => value.replaceAll("&", "&amp;").replaceAll('"', "&quot;")

export const previewDocument = (html: string): string => {
  const csp = FRAME_CSP.split("; ")
    .filter((d) => !d.startsWith("require-trusted-types-for"))
    .join("; ")
  const page = `<!doctype html><meta http-equiv="Content-Security-Policy" content="${csp}"><script>${CONSOLE}</script>${htmlRenderPage(html)}\n<script>${FIT}</script>`
  const take =
    `window.iaConsole=[];addEventListener('message',(e)=>{const f=document.querySelector('iframe');if(!f||e.source!==f.contentWindow)return;` +
    `if(typeof e.data?.iaHtmlHeight==='number'){window.iaHeight=e.data.iaHtmlHeight;f.style.height=e.data.iaHtmlHeight+'px'}` +
    `else if(Array.isArray(e.data?.iaConsole)&&window.iaConsole.length<${MAX_MESSAGES})window.iaConsole.push(e.data.iaConsole)})`
  return (
    `<!doctype html><meta http-equiv="Content-Security-Policy" content="${WRAPPER_CSP}">` +
    `<style>html,body{margin:0;background:transparent}iframe{display:block;border:0;width:100%;height:40px}</style><script>${take}</script>` +
    `<iframe sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer" srcdoc="${attribute(page)}"></iframe>`
  )
}

export const consoleLine = (entry: unknown): string | null => {
  if (!Array.isArray(entry) || typeof entry[0] !== "string" || typeof entry[1] !== "string") return null
  const line = `[${entry[0]}] ${entry[1]}`
  return line.length > 600 ? `${line.slice(0, 599)}…` : line
}

const previewOn = (page: CdpPage, html: string, width: number) =>
  Effect.scoped(
    Effect.gen(function* () {
      const sub = yield* page.subscribe
      const dialogs: Array<string> = []
      const body = Base64.encode(new TextEncoder().encode(previewDocument(html)))
      yield* PubSub.take(sub).pipe(
        Effect.flatMap((e) => {
          if (e.sessionId !== page.sessionId) return Effect.void
          if (e.method === "Fetch.requestPaused") {
            const requestId = str(e.params, "requestId")
            const url = isRecord(e.params["request"]) ? str(e.params["request"], "url") : ""
            return (
              url === PREVIEW_URL
                ? page.send("Fetch.fulfillRequest", {
                    requestId,
                    responseCode: 200,
                    responseHeaders: [
                      { name: "Content-Type", value: "text/html; charset=utf-8" },
                      { name: "Content-Security-Policy", value: WRAPPER_CSP },
                    ],
                    body,
                  })
                : page.send("Fetch.failRequest", { requestId, errorReason: "BlockedByClient" })
            ).pipe(Effect.ignore)
          }
          if (e.method !== "Page.javascriptDialogOpening") return Effect.void
          dialogs.push(`[warning] A dialog was dismissed (${str(e.params, "type")}: ${str(e.params, "message")}).`)
          return page.send("Page.handleJavaScriptDialog", { accept: false }).pipe(Effect.ignore)
        }),
        Effect.forever,
        Effect.forkScoped,
      )
      yield* page.send("Emulation.setDeviceMetricsOverride", { width, height: 720, deviceScaleFactor: 1, mobile: false })
      yield* page.send("Emulation.setDefaultBackgroundColorOverride", { color: { r: 11, g: 11, b: 14, a: 1 } })
      yield* page.send("Fetch.enable", { patterns: [{ urlPattern: `${PREVIEW_URL}*`, requestStage: "Request" }] })
      yield* navigate(page, PREVIEW_URL)
      const evalRes = yield* page.send("Runtime.evaluate", { expression: SETTLE_AND_READ, awaitPromise: true, returnByValue: true }, "15 seconds")
      const val = isRecord(evalRes["result"]) && isRecord(evalRes["result"]["value"]) ? evalRes["result"]["value"] : {}
      const height = Math.max(0, Math.ceil(num(val, "height")))
      const entries = Array.isArray(val["console"]) ? val["console"] : []
      const shot = Math.max(1, Math.min(height, 4000))
      const png = str(
        yield* page.send(
          "Page.captureScreenshot",
          { format: "png", captureBeyondViewport: true, clip: { x: 0, y: 0, width, height: shot, scale: 1 } },
          "20 seconds",
        ),
        "data",
      )
      return {
        height,
        shot,
        png,
        console: [...entries.flatMap((entry: unknown) => consoleLine(entry) ?? []), ...dialogs].slice(0, MAX_MESSAGES),
        late: val["settled"] === false,
      }
    }),
  )

export const previewSays = (p: {
  readonly width: number
  readonly height: number
  readonly shot: number
  readonly console: ReadonlyArray<string>
  readonly missing: ReadonlyArray<string>
  readonly late: boolean
}): string =>
  [
    `Width ${p.width}px; the page is ${p.height}px tall at this width (the frame's height).${p.height > p.shot ? ` The screenshot shows its first ${p.shot}px.` : ""}`,
    p.late ? "The page hadn't finished loading after 10 seconds: the screenshot is of it then." : null,
    p.missing.length > 0 ? `These images couldn't be read as images, so they aren't in the page: ${p.missing.join(", ")}` : null,
    p.console.length > 0 ? `Console:\n${p.console.join("\n")}` : "Nothing in the console.",
  ]
    .filter((l) => l !== null)
    .join("\n")

const runBoard = <R>(eff: Effect.Effect<ReturnType<typeof boardContent>, string, R>) =>
  eff.pipe(Effect.catch((reason: string) => Effect.succeed(boardContent(text(reason, true)))))

export const htmlTools = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const attachments = yield* Attachments
  const browsers = yield* Browsers
  return [
    localToolHandler(HtmlPreview, (a) =>
      runBoard(
        Effect.gen(function* () {
          const width = Math.min(1600, Math.max(240, a.width ?? HTML_RENDER_COLUMN_WIDTH))
          const page = yield* preparePage(fs, a.html)
          const shown = yield* browsers.scratch((p) => previewOn(p, page.html, width)).pipe(Effect.mapError((e) => `The preview failed: ${e.reason}`))
          return boardContent({
            content: [
              { type: "image", data: shown.png, mimeType: "image/png" },
              { type: "text", text: previewSays({ width, ...shown, missing: page.missing }) },
            ],
          })
        }),
      ),
    ),
    localToolHandler(HtmlRender, (a) =>
      runBoard(
        Effect.gen(function* () {
          const page = yield* preparePage(fs, a.html)
          if (page.missing.length > 0)
            return yield* Effect.fail(
              `These local images couldn't be read as images: ${page.missing.join(", ")}. Give absolute paths to image files, or leave them out.`,
            )
          const kept = yield* attachments.save(htmlRenderFileName(a.title), new TextEncoder().encode(page.html)).pipe(Effect.mapError((e) => e.reason))
          return boardContent(text(`${SHOWN}\n(Kept as ${kept.path}.)`))
        }),
      ),
    ),
  ]
})

export const HtmlTools = McpServers.register(BOARD_SERVER, htmlTools)
