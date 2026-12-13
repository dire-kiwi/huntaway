import { useAtom } from "@effect/atom-react"
import { hostSocketUrl, mutate, type HostTask as Task } from "@huntaway/client"
import { clsx } from "clsx"
import { Effect, Exit } from "effect"
import { Loader2 } from "lucide-react"
import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react"
import { exitError, useAction } from "../../state/mutation"
import { browserUrlAtom } from "../../state/prefs"
import { after } from "../../state/timers"
import { parseJson, toJson } from "../ui"
import { BrowserBar, field, isWeb, NoPage, numField, retryDelay, textField } from "./BrowserBar"

type Conn =
  | { readonly state: "connecting" }
  | { readonly state: "open" }
  | { readonly state: "installing"; readonly received: number; readonly total: number; readonly phase: string }
  | { readonly state: "desktop" }
  | { readonly state: "error"; readonly message: string }
  | { readonly state: "failed"; readonly message: string }

const modifiers = (e: { altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }) =>
  (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0)
const BUTTONS = ["left", "middle", "right"] as const

const pointIn = (cv: HTMLCanvasElement | null, vp: { readonly width: number; readonly height: number }, clientX: number, clientY: number) => {
  if (!cv || !cv.width || !vp.width) return null
  const r = cv.getBoundingClientRect()
  const scale = Math.min(r.width / cv.width, r.height / cv.height)
  const x = (clientX - r.left - (r.width - cv.width * scale) / 2) / scale
  const y = (clientY - r.top - (r.height - cv.height * scale) / 2) / scale
  return x < 0 || y < 0 || x > cv.width || y > cv.height ? null : { x: (x * vp.width) / cv.width, y: (y * vp.height) / cv.height }
}

export function BrowserStream({ task, onClose }: { task: Task; onClose: () => void }) {
  const [attempt, setAttempt] = useState(0)
  return <Stream key={attempt} task={task} onClose={onClose} onRetry={() => setAttempt((n) => n + 1)} />
}

function Stream({ task, onClose, onRetry }: { task: Task; onClose: () => void; onRetry: () => void }) {
  const [saved, save] = useAtom(browserUrlAtom(`${task.host_id}:${task.id}`))
  const start = useRef(saved ?? task.preview_url ?? "")
  const [conn, setConn] = useState<Conn>({ state: "connecting" })
  const [page, setPage] = useState({ url: "", title: "", loading: false })
  const [failure, setFailure] = useState<string | null>(null)
  const [hasFrame, setHasFrame] = useState(false)
  const box = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const viewport = useRef({ width: 0, height: 0 })
  const sendRef = useRef<(v: unknown) => void>(() => undefined)
  const [, run] = useAction()

  useEffect(() => {
    const el = box.current
    const cv = canvas.current
    const ctx = cv?.getContext("2d")
    if (!el || !cv || !ctx) return undefined
    const at: { disposed: boolean; done: boolean; shown: boolean; ws: WebSocket | null; retries: number; cancelRetry?: () => void; cancelResize?: () => void } =
      {
        disposed: false,
        done: false,
        shown: false,
        ws: null,
        retries: 0,
      }
    const size = () => ({ width: Math.max(200, Math.round(el.clientWidth)), height: Math.max(150, Math.round(el.clientHeight)) })
    const send = (v: unknown) => {
      if (at.ws?.readyState === WebSocket.OPEN) at.ws.send(toJson(v))
    }
    sendRef.current = send

    const draw = (data: ArrayBuffer) => {
      createImageBitmap(new Blob([data], { type: "image/jpeg" })).then(
        (bitmap) => {
          if (!at.disposed) {
            if (cv.width !== bitmap.width || cv.height !== bitmap.height) {
              cv.width = bitmap.width
              cv.height = bitmap.height
            }
            ctx.drawImage(bitmap, 0, 0)
            setHasFrame(true)
          }
          bitmap.close()
          send({ type: "ack" })
        },
        () => send({ type: "ack" }),
      )
    }

    const handle = (frame: unknown) => {
      switch (textField(frame, "type")) {
        case "page": {
          const url = textField(frame, "url")
          setPage({ url: url === "about:blank" ? "" : url, title: textField(frame, "title"), loading: field(frame, "loading") === true })
          if (isWeb(url)) save(url)
          return
        }
        case "viewport":
          viewport.current = { width: numField(frame, "width"), height: numField(frame, "height") }
          at.shown = true
          at.retries = 0
          setConn({ state: "open" })
          return
        case "installing":
          setConn({ state: "installing", received: numField(frame, "received"), total: numField(frame, "total"), phase: textField(frame, "phase") })
          return
        case "desktop":
          at.done = true
          setConn({ state: "desktop" })
          return
        case "error":
          if (!at.shown) {
            at.done = true
            setConn({ state: "failed", message: textField(frame, "message") })
          } else setFailure(textField(frame, "message"))
          return
        default:
      }
    }

    const retry = (why: string) => {
      at.retries += 1
      setConn({ state: "error", message: why })
      at.cancelRetry = after(retryDelay(at.retries), connect)
    }
    const connect = () => {
      if (at.disposed) return
      const s = size()
      const url = start.current === "" ? {} : { url: start.current }
      const q = new URLSearchParams({ width: String(s.width), height: String(s.height), ...url })
      const opened = mutate("browser.open", task.host_id, { task_id: task.id, ...s, ...url }).pipe(
        Effect.flatMap(({ ticket }) => hostSocketUrl(task.host_id, `/api/browser/${encodeURIComponent(ticket)}`, `?${q.toString()}`)),
      )
      void run(opened).then((exit) => {
        if (at.disposed) return
        if (!Exit.isSuccess(exit)) return retry(exitError(exit) ?? "Can't reach the task's browser")
        const ws = new WebSocket(exit.value)
        ws.binaryType = "arraybuffer"
        at.ws = ws
        ws.addEventListener("open", () => {
          at.shown = false
        })
        ws.addEventListener("message", (e: MessageEvent<unknown>) => {
          if (e.data instanceof ArrayBuffer) draw(e.data)
          else if (typeof e.data === "string") handle(parseJson(e.data))
        })
        ws.addEventListener("close", () => {
          if (at.ws !== ws) return
          at.ws = null
          if (!at.disposed && !at.done) retry("The browser's connection closed: trying again…")
        })
      })
    }

    const ro = new ResizeObserver(() => {
      at.cancelResize?.()
      at.cancelResize = after(150, () => send({ type: "resize", ...size() }))
    })
    ro.observe(el)
    const wheel = (e: WheelEvent) => {
      e.preventDefault()
      const p = pointIn(cv, viewport.current, e.clientX, e.clientY)
      if (p) send({ type: "wheel", ...p, dx: e.deltaX, dy: e.deltaY, modifiers: modifiers(e) })
    }
    cv.addEventListener("wheel", wheel, { passive: false })
    connect()
    return () => {
      at.disposed = true
      at.cancelRetry?.()
      at.cancelResize?.()
      ro.disconnect()
      cv.removeEventListener("wheel", wheel)
      at.ws?.close()
    }
  }, [task.host_id, task.id, run, save])

  const mouse = (action: "down" | "up" | "move") => (e: MouseEvent<HTMLCanvasElement>) => {
    const p = pointIn(canvas.current, viewport.current, e.clientX, e.clientY)
    if (!p) return
    if (action === "down") e.currentTarget.focus()
    sendRef.current({
      type: "mouse",
      action,
      ...p,
      button: action === "move" ? "none" : (BUTTONS[e.button] ?? "none"),
      buttons: e.buttons,
      clickCount: action === "move" ? 0 : Math.max(1, e.detail),
      modifiers: modifiers(e),
    })
  }

  const key = (action: "down" | "up") => (e: KeyboardEvent<HTMLCanvasElement>) => {
    if (action === "down" && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") return
    e.preventDefault()
    const typing = e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey
    const text = action === "down" ? (typing ? e.key : e.key === "Enter" ? "\r" : undefined) : undefined
    sendRef.current({ type: "key", action, key: e.key, code: e.code, keyCode: e.keyCode, ...(text === undefined ? {} : { text }), modifiers: modifiers(e) })
  }

  const go = (to: "back" | "forward" | "reload" | "stop") => sendRef.current({ type: "go", go: to })
  const shown = conn.state === "open" || hasFrame

  return (
    <div className="flex h-full min-w-0 flex-col bg-bg">
      <BrowserBar
        url={page.url}
        title={page.title}
        loading={page.loading}
        canGo={conn.state === "open"}
        back={conn.state === "open"}
        forward={conn.state === "open"}
        onGo={(url) => {
          setFailure(null)
          sendRef.current({ type: "navigate", url })
        }}
        onBack={() => go("back")}
        onForward={() => go("forward")}
        onReload={() => go("reload")}
        onStop={() => go("stop")}
        onClose={onClose}
      />
      <div ref={box} className="relative min-h-0 flex-1 bg-white/[0.02]">
        <canvas
          ref={canvas}
          tabIndex={0}
          aria-label={page.title || "The task's browser"}
          className={clsx("absolute inset-0 h-full w-full object-contain outline-none", !shown && "invisible")}
          onMouseDown={mouse("down")}
          onMouseUp={mouse("up")}
          onMouseMove={mouse("move")}
          onContextMenu={(e) => e.preventDefault()}
          onKeyDown={key("down")}
          onKeyUp={key("up")}
          onPaste={(e) => {
            const text = e.clipboardData.getData("text/plain")
            if (text) sendRef.current({ type: "text", text })
            e.preventDefault()
          }}
        />
        {!shown && !page.url && conn.state === "connecting" && <NoPage />}
        {conn.state === "connecting" && !hasFrame && (
          <div className="absolute inset-x-0 top-3 flex justify-center text-[12px] text-muted">
            <Loader2 size={13} className="mr-1.5 animate-spin" /> Opening the task&apos;s browser…
          </div>
        )}
        {conn.state === "installing" && (
          <NoPage>
            <p>
              The host is getting its headless browser for the first time ({conn.phase}
              {conn.phase === "downloading" && conn.total > 0 ? `, ${Math.round(conn.received / 1e6)} of ${Math.round(conn.total / 1e6)} MB` : ""}).
            </p>
          </NoPage>
        )}
        {conn.state === "desktop" && (
          <NoPage>
            <p>This task&apos;s browser is open in the desktop app on its host, so it isn&apos;t streamed here.</p>
          </NoPage>
        )}
        {conn.state === "failed" && (
          <NoPage>
            <p className="max-w-md break-words text-red-400">{conn.message}</p>
            <button className="rounded-md border border-line px-3 py-1 text-fg hover:bg-white/5" onClick={onRetry}>
              Retry
            </button>
          </NoPage>
        )}
        {conn.state === "error" && !hasFrame && (
          <NoPage>
            <p className="max-w-md break-words text-red-400">{conn.message}</p>
          </NoPage>
        )}
        {failure !== null && (
          <div className="absolute inset-x-3 bottom-3 flex items-start gap-2 rounded bg-black/75 px-2 py-1 text-[12px] text-red-300">
            <span className="min-w-0 flex-1 break-words">{failure}</span>
            <button className="text-muted hover:text-fg" onClick={() => setFailure(null)}>
              Dismiss
            </button>
          </div>
        )}
      </div>
    </div>
  )
}
