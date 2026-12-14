import { useAtom, useAtomValue } from "@effect/atom-react"
import { mutate, query, type HostTask as Task } from "@huntaway/client"
import { paneParts } from "@huntaway/shared"
import { clsx } from "clsx"
import { Exit } from "effect"
import { Bug, ExternalLink } from "lucide-react"
import { useEffect, useRef, useState } from "react"
import { useBoard } from "../../state/board"
import { useAction } from "../../state/mutation"
import { browserUrlAtom } from "../../state/prefs"
import { after } from "../../state/timers"
import { IconButton, parseJson, resultValue, toJson } from "../ui"
import { BrowserBar, field, isWeb, NoPage, retryDelay, textField } from "./BrowserBar"

interface WebviewElement extends HTMLWebViewElement {
  loadURL(url: string): Promise<void>
  goBack(): void
  goForward(): void
  canGoBack(): boolean
  canGoForward(): boolean
  reload(): void
  stop(): void
  openDevTools(): void
  getWebContentsId(): number
}

interface PaneDebugger {
  readonly attach: (id: number) => Promise<unknown>
  readonly send: (id: number, method: string, params: unknown) => Promise<unknown>
  readonly detach: (id: number) => void
  readonly onEvent: (listener: (id: unknown, method: unknown, params: unknown) => void) => () => void
  readonly onDetached: (listener: (id: unknown) => void) => () => void
}

const isFn = (v: unknown): v is (...args: Array<never>) => unknown => typeof v === "function"
const unsubscriber = (v: unknown) => () => {
  if (typeof v === "function") Reflect.apply(v, undefined, [])
}

export function paneDebugger(): PaneDebugger | null {
  const d = field(Reflect.get(window, "huntawayDesktop"), "paneDebugger")
  if (typeof d !== "object" || d === null) return null
  const [attach, send, detach, onEvent, onDetached]: Array<unknown> = ["attach", "send", "detach", "onEvent", "onDetached"].map((k) => Reflect.get(d, k))
  if (!isFn(attach) || !isFn(send) || !isFn(detach) || !isFn(onEvent) || !isFn(onDetached)) return null
  const call = (f: (...args: Array<never>) => unknown, args: ReadonlyArray<unknown>): unknown => Reflect.apply(f, d, args)
  return {
    attach: (id) => Promise.resolve(call(attach, [id])),
    send: (id, method, params) => Promise.resolve(call(send, [id, method, params])),
    detach: (id) => void call(detach, [id]),
    onEvent: (listener) => unsubscriber(call(onEvent, [listener])),
    onDetached: (listener) => unsubscriber(call(onDetached, [listener])),
  }
}

export function paneProxySetter(): ((proxy: string | null) => Promise<unknown>) | null {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  const set = field(bridge, "setBrowserProxy")
  return isFn(set) ? (proxy) => Promise.resolve(Reflect.apply(set, bridge, [proxy])) : null
}

const ALLOW_POPUPS = { allowpopups: "true" } as object
const PARTITION = "persist:huntaway-browser"

export function BrowserWebview({ task, onClose }: { task: Task; onClose: () => void }) {
  const [saved, save] = useAtom(browserUrlAtom(`${task.host_id}:${task.id}`))
  const known = [saved ?? "", task.preview_url ?? ""].find(isWeb) ?? ""
  const [src, setSrc] = useState(known)
  const status = resultValue(useAtomValue(query("browser.status", task.host_id, { task_id: task.id }, src === "" ? { refresh: "2 seconds" } : undefined)))
  const agentUrl = status != null && isWeb(status.url) ? status.url : null
  const first = known || agentUrl || ""
  if (src === "" && first !== "") setSrc(first)
  const [went, setWent] = useState("")
  const url = went || src
  const [title, setTitle] = useState("")
  const [loading, setLoading] = useState(false)
  const [nav, setNav] = useState({ back: false, forward: false })
  const [error, setError] = useState<string | null>(null)
  const [relay, setRelay] = useState<{ readonly on: boolean; readonly problem: string | null }>({ on: false, problem: null })
  const ref = useRef<WebviewElement>(null)
  const [, run] = useAction()
  const proxy = useBoard((s) => s.hostSettings[task.host_id]?.socks_proxy) ?? null
  const [proxied, setProxied] = useState(() => paneProxySetter() === null)
  useEffect(() => {
    const setProxy = paneProxySetter()
    if (setProxy !== null) void setProxy(proxy).finally(() => setProxied(true))
  }, [proxy])

  useEffect(() => {
    const wv = ref.current
    if (!wv || !src || !proxied) return undefined
    const navState = () => {
      try {
        setNav({ back: wv.canGoBack(), forward: wv.canGoForward() })
      } catch {
        /* not attached */
      }
    }
    const navigated = (e: Event) => {
      if (field(e, "isMainFrame") === false) return
      const to = textField(e, "url")
      setWent(to)
      if (isWeb(to)) save(to)
      navState()
    }
    const on: Record<string, (e: Event) => void> = {
      "did-start-loading": () => {
        setLoading(true)
        setError(null)
      },
      "did-stop-loading": () => {
        setLoading(false)
        navState()
      },
      "did-navigate": navigated,
      "did-navigate-in-page": navigated,
      "did-fail-load": (e) => {
        const code = Number(field(e, "errorCode"))
        if (field(e, "isMainFrame") === true && code !== -3)
          setError(`Couldn't load ${textField(e, "validatedURL")}: ${textField(e, "errorDescription") || `error ${code}`}`)
      },
      "page-title-updated": (e) => setTitle(textField(e, "title")),
      "dom-ready": navState,
    }
    for (const [type, f] of Object.entries(on)) wv.addEventListener(type, f)
    return () => {
      for (const [type, f] of Object.entries(on)) wv.removeEventListener(type, f)
    }
  }, [src, save, proxied])

  useEffect(() => {
    const wv = ref.current
    const bridge = paneDebugger()
    if (!wv || !bridge || !src || !proxied) return undefined
    const at: { disposed: boolean; id: number | null; ws: WebSocket | null; retries: number; cancelRetry?: () => void; unsubscribe: Array<() => void> } = {
      disposed: false,
      id: null,
      ws: null,
      retries: 0,
      unsubscribe: [],
    }
    const send = (v: unknown) => {
      const ws = at.ws
      if (ws?.readyState !== WebSocket.OPEN) return
      const parts = paneParts(toJson(v))
      if (parts === null) {
        const cmd = field(v, "id")
        if (typeof cmd === "number") ws.send(toJson({ id: cmd, error: { message: "the answer is too big to pass on (over 100 MiB)" } }))
        return
      }
      for (const part of parts) ws.send(part)
    }
    const retry = (why: string) => {
      setRelay({ on: false, problem: why })
      at.retries += 1
      at.cancelRetry = after(retryDelay(at.retries), connect)
    }
    const connect = () => {
      const id = at.id
      if (at.disposed || id === null) return
      void run(mutate("browser.pane", task.host_id, { task_id: task.id })).then((exit) => {
        if (at.disposed) return
        if (!Exit.isSuccess(exit)) return retry("The agent can't reach this browser: trying again…")
        const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/browser/${encodeURIComponent(exit.value.ticket)}`)
        at.ws = ws
        ws.addEventListener("open", () => {
          at.retries = 0
          setRelay({ on: true, problem: null })
        })
        ws.addEventListener("message", (e: MessageEvent<unknown>) => {
          const m = typeof e.data === "string" ? parseJson(e.data) : undefined
          const cmd = field(m, "id")
          const method = field(m, "method")
          if (typeof cmd !== "number" || typeof method !== "string") return
          void bridge.send(id, method, field(m, "params") ?? {}).then(
            (answer) => {
              const failed = field(answer, "error")
              send(typeof failed === "string" ? { id: cmd, error: { message: failed } } : { id: cmd, result: field(answer, "result") ?? {} })
            },
            (cause: unknown) => send({ id: cmd, error: { message: cause instanceof Error ? cause.message : "the pane didn't answer" } }),
          )
        })
        ws.addEventListener("close", () => {
          if (at.ws !== ws) return
          at.ws = null
          setRelay({ on: false, problem: null })
          if (!at.disposed) retry("The agent's connection to this browser closed: trying again…")
        })
      })
    }
    const ready = () => {
      if (at.id !== null || at.disposed) return
      const id = wv.getWebContentsId()
      void bridge.attach(id).then((answer) => {
        if (at.disposed) return
        const refused = field(answer, "error")
        if (typeof refused === "string") return setRelay({ on: false, problem: refused })
        at.id = id
        at.unsubscribe.push(
          bridge.onEvent((from, method, params) => {
            if (from === id) send({ method, params })
          }),
          bridge.onDetached((from) => {
            if (from !== id) return
            at.id = null
            at.ws?.close()
            setRelay({ on: false, problem: "The page's debugger was let go: the agent can't use this browser until the pane opens again." })
          }),
        )
        connect()
      })
    }
    wv.addEventListener("dom-ready", ready)
    return () => {
      at.disposed = true
      wv.removeEventListener("dom-ready", ready)
      at.cancelRetry?.()
      for (const u of at.unsubscribe) u()
      at.ws?.close()
      if (at.id !== null) bridge.detach(at.id)
    }
  }, [src, task.host_id, task.id, run, proxied])

  const go = (to: string) => {
    setError(null)
    setWent(to)
    if (!src) setSrc(to)
    else ref.current?.loadURL(to).catch(() => undefined)
  }

  return (
    <div className="flex h-full min-w-0 flex-col bg-bg">
      <BrowserBar
        url={url}
        title={title}
        loading={loading}
        canGo={!!src}
        back={nav.back}
        forward={nav.forward}
        onGo={go}
        onBack={() => ref.current?.goBack()}
        onForward={() => ref.current?.goForward()}
        onReload={() => (error !== null && url ? go(url) : ref.current?.reload())}
        onStop={() => ref.current?.stop()}
        onClose={onClose}
        extra={
          <>
            <span
              title={relay.on ? "The agent uses this browser" : (relay.problem ?? "The agent isn't connected to this browser")}
              className={clsx("mx-1 h-1.5 w-1.5 shrink-0 rounded-full", relay.on ? "bg-emerald-400" : relay.problem === null ? "bg-faint" : "bg-amber-400")}
            />
            <IconButton title="The page's DevTools" disabled={!src} onClick={() => ref.current?.openDevTools()}>
              <Bug size={14} />
            </IconButton>
            <IconButton title="Open in your browser" disabled={!url} onClick={() => window.open(url, "_blank", "noopener")}>
              <ExternalLink size={13} />
            </IconButton>
          </>
        }
      />
      <div className="relative min-h-0 flex-1">
        {src ? (
          proxied && (
            <webview
              ref={ref}
              src={src}
              partition={PARTITION}
              {...ALLOW_POPUPS}
              className={clsx("absolute inset-0 h-full w-full bg-white", error !== null && "invisible")}
            />
          )
        ) : (
          <NoPage />
        )}
        {error !== null && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 p-6 text-center text-[13px] text-muted">
            <p className="max-w-md break-words text-red-400">{error}</p>
            {url && (
              <button className="rounded-md border border-line px-3 py-1 text-fg hover:bg-white/5" onClick={() => go(url)}>
                Retry
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
