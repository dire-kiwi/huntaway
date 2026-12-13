import { Effect, Schema } from "effect"
import { DRAG_STRIP } from "./titleBar.ts"
import { RETRY_URL, SKIP_BACKUP_URL } from "./urls.ts"

const BASE_CSS =
  ":root{color-scheme:dark}body{margin:0;background:#0b0b0e;color:#e6e6ec;font:14px/1.5 system-ui,sans-serif}" +
  "pre.log{white-space:pre-wrap;word-break:break-word;font:12px/1.45 ui-monospace,monospace;color:#c8c8d0;background:#16161d;border:1px solid #24242e;border-radius:8px;padding:12px;overflow:auto}"

const darkPage = (body: string, css = "", title = "Huntaway"): string =>
  `data:text/html;charset=utf-8,${encodeURIComponent(`<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title}</title><style>${BASE_CSS}${css}</style></head><body>${DRAG_STRIP}${body}</body></html>`)}`

const esc = (s: string) => s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;")
const btn = (href: string, label: string, primary = true) =>
  `<a href="${href}" style="display:inline-block;margin:8px 8px 0 0;padding:6px 14px;border-radius:6px;background:${primary ? "#6366f1" : "#24242e"};color:#fff;text-decoration:none">${esc(label)}</a>`

export interface ErrorPage {
  readonly message: string
  readonly title?: string | null
  readonly backup?: { readonly reason: string; readonly why: string; readonly dir: string } | null
  readonly log: ReadonlyArray<string>
  readonly configPath: string
}

export const errorPage = (page: ErrorPage): string => {
  const log =
    page.log.length > 0
      ? `<p style="color:#9a9aab;margin-top:24px">The server's last output:</p><pre class="log" style="max-height:50vh">${esc(page.log.join("\n"))}</pre>`
      : ""
  const backup = page.backup ?? null
  let body = `<h2>${esc(page.title ?? "Huntaway couldn't start")}</h2><pre style="white-space:pre-wrap;color:#f87171">${esc(page.message)}</pre>`
  let buttons = btn(RETRY_URL, "Retry")
  if (backup !== null) {
    const fixes: Readonly<Record<string, string>> = {
      space: `Free some space on that disk (older backups in ${backup.dir} can go), then Retry.`,
      permissions: `Let Huntaway write to ${backup.dir}, then Retry.`,
    }
    body = `<h2>Huntaway couldn't back up its database</h2><p style="max-width:720px">When its version changes, Huntaway copies the database before the new version opens it, so that it can go back with its data if the new version is no good. This time it couldn't:</p><pre style="white-space:pre-wrap;color:#f87171">${esc(backup.why)}</pre><p style="max-width:720px">${esc(fixes[backup.reason] ?? "Retry, or start without a backup.")} Start without a backup opens the database as it is: if the new version changes it, there's no copy from before to go back to.</p>`
    buttons += btn(SKIP_BACKUP_URL, "Start without a backup", false)
  }
  return darkPage(`<div style="padding:40px">${body}<p>${buttons}</p>${log}<p style="color:#9a9aab">Config: ${esc(page.configPath)}</p></div>`)
}

export const ProgressState = Schema.Struct({
  heading: Schema.String,
  step: Schema.String,
  detail: Schema.NullOr(Schema.String),
  share: Schema.NullOr(Schema.Finite),
  log: Schema.Array(Schema.String),
})
export interface ProgressState extends Schema.Schema.Type<typeof ProgressState> {}

const literal = (state: ProgressState) =>
  Schema.encodeEffect(Schema.fromJsonString(ProgressState))(state).pipe(
    Effect.map((json) => json.replaceAll("<", "\\u003c")),
    Effect.orDie,
  )

export const progressScript = (state: ProgressState): Effect.Effect<string> =>
  Effect.map(literal(state), (json) => `window.huntawayProgress && window.huntawayProgress(${json})`)

const PROGRESS_CSS =
  "body{display:flex;justify-content:center}main{width:min(640px,100% - 64px);margin-top:18vh}" +
  ".brand{display:flex;align-items:center;gap:8px;color:#9a9aab;font-size:13px;margin-bottom:18px}" +
  ".brand i{width:10px;height:10px;border-radius:3px;background:#6366f1;display:inline-block}h1{font-size:20px;font-weight:600;margin:0 0 18px}" +
  "#step{font-weight:500}#detail{color:#9a9aab;font-size:13px;min-height:1.5em}" +
  ".bar{position:relative;height:6px;border-radius:3px;background:#24242e;overflow:hidden;margin:10px 0 18px}" +
  ".bar>div{position:absolute;inset:0 auto 0 0;border-radius:3px;background:#6366f1;transition:width .3s ease}" +
  ".bar.moving>div{width:30%!important;animation:move 1.4s ease-in-out infinite}@keyframes move{from{left:-30%}to{left:100%}}" +
  ".note,details{color:#9a9aab;font-size:13px}.note{margin:0 0 22px}summary{cursor:pointer;user-select:none}" +
  "pre.log{max-height:40vh;margin:8px 0 0}@media(prefers-reduced-motion:reduce){.bar.moving>div{animation-duration:4s}}"

const PROGRESS_JS = `
const $ = (id) => document.getElementById(id)
window.huntawayProgress = (s) => {
  document.title = s.heading
  $("heading").textContent = s.heading + "\\u2026"
  $("step").textContent = s.step
  $("detail").textContent = s.detail ?? ""
  const bar = $("bar")
  bar.classList.toggle("moving", s.share === null)
  bar.firstElementChild.style.width = s.share === null ? "" : Math.round(Math.max(0, Math.min(1, s.share)) * 100) + "%"
  bar.setAttribute("aria-valuenow", s.share === null ? "" : String(Math.round(s.share * 100)))
  $("lines").textContent = s.log.length === 0 ? "nothing yet" : s.log.length + (s.log.length === 1 ? " line" : " lines")
  const pre = $("log")
  const atEnd = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 4
  pre.textContent = s.log.length > 0 ? s.log.join("\\n") : "Nothing yet."
  if (atEnd) pre.scrollTop = pre.scrollHeight
}
$("output").addEventListener("toggle", () => { const pre = $("log"); pre.scrollTop = pre.scrollHeight })`

export const progressPage = Effect.fnUntraced(function* (state: ProgressState) {
  const json = yield* literal(state)
  return darkPage(
    `<main><div class="brand"><i></i>Huntaway</div><h1 id="heading"></h1><div id="step" role="status" aria-live="polite"></div><div id="detail"></div>` +
      `<div id="bar" class="bar moving" role="progressbar" aria-label="Progress" aria-valuemin="0" aria-valuemax="100"><div></div></div>` +
      `<p class="note">This can take a minute, longer on a big board. Please wait, and don't reload or close this window: the board opens here by itself once the server is ready.</p>` +
      `<details id="output"><summary>The server's output (<span id="lines"></span>)</summary><pre id="log" class="log"></pre></details></main>` +
      `<script>${PROGRESS_JS}\nwindow.huntawayProgress(${json})</script>`,
    PROGRESS_CSS,
  )
})
