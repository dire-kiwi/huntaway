import { frameDoc } from "../task/htmlFrame"
import { toJson } from "../ui/json"

export interface FrameContext {
  readonly host: string
  readonly plugin: string
  readonly slot: "page" | "settings" | "task"
  readonly path: string
  readonly task_id: string | null
}

export function boardVars(root: Element = document.documentElement): string {
  const style = getComputedStyle(root)
  const vars: Array<string> = []
  for (let i = 0; i < style.length; i++) {
    const name = style.item(i)
    if (name.startsWith("--color-") || name.startsWith("--font-")) vars.push(`${name}:${style.getPropertyValue(name).trim()}`)
  }
  return [`color-scheme:${style.colorScheme && style.colorScheme !== "normal" ? style.colorScheme : "dark"}`, ...vars].join(";")
}

function bridge(context: FrameContext, report: boolean) {
  type Listener = (event: unknown, host: string) => void
  const waiting = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>()
  const listeners: Array<{ listener: Listener; everyHost: boolean }> = []
  const hostListeners: Array<(hosts: unknown) => void> = []
  let next = 0
  const board = parent
  const post = (message: Record<string, unknown>) => board.postMessage({ iaPlugin: message }, "*")
  const ask = (message: Record<string, unknown>): Promise<unknown> => {
    const id = ++next
    const { promise, resolve, reject } = Promise.withResolvers<unknown>()
    waiting.set(id, { resolve, reject })
    post({ ...message, id })
    return promise
  }
  const huntaway = {
    context,
    call: (method: string, payload?: unknown, options?: { host?: string }) =>
      ask({
        kind: "call",
        method,
        payload: payload ?? null,
        ...(typeof options?.host === "string" && options.host !== context.host && { host: options.host }),
      }),
    hosts: () => ask({ kind: "hosts" }),
    onHosts: (listener: (hosts: unknown) => void) => void hostListeners.push(listener),
    navigate: (path: string) => post({ kind: "navigate", path }),
    openTask: (id: string) => post({ kind: "openTask", id }),
    onEvent: (listener: Listener, options?: { everyHost?: boolean }) => void listeners.push({ listener, everyHost: options?.everyHost === true }),
  }
  Object.assign(window, { huntaway })
  addEventListener("message", (e) => {
    if (e.source !== board || !e.data || typeof e.data !== "object") return
    const reply = e.data.iaPluginReply
    if (reply && typeof reply.id === "number") {
      const w = waiting.get(reply.id)
      waiting.delete(reply.id)
      if (w) {
        if (reply.ok) w.resolve(reply.value)
        else w.reject(new Error(String(reply.error)))
      }
    }
    if (e.data.iaPluginEvent) {
      const host = typeof e.data.host === "string" ? e.data.host : context.host
      for (const l of listeners) if (l.everyHost || host === context.host) l.listener(e.data.iaPluginEvent, host)
    }
    if (Array.isArray(e.data.iaPluginHosts)) for (const listener of hostListeners) listener(e.data.iaPluginHosts)
  })
  if (report) {
    const tell = () => post({ kind: "height", height: Math.ceil(document.documentElement.getBoundingClientRect().height) })
    addEventListener("load", tell)
    new ResizeObserver(tell).observe(document.documentElement)
  }
}

const arg = (v: unknown) => toJson(v).replace(/</g, "\\u003c")

export const pluginFrame = (html: string, vars: string, context: FrameContext, report: boolean): string =>
  frameDoc(
    `<!doctype html><meta charset="utf-8"><style>:root{${vars}}html,body{margin:0}${report ? "html{overflow:hidden}" : ""}</style>\n<script>(${String(bridge)})(${arg(context)}, ${report})</script>\n${html}`,
    0,
    0,
  )
