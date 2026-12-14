import { useEffect, useImperativeHandle, useRef } from "react"
import type { FrameHandle, FrameViewProps } from "./frameView"

export type { FrameHandle, FrameViewProps }

const isPosts = (v: unknown): v is { readonly postMessage: (m: unknown, t: string) => void } =>
  (typeof v === "object" || typeof v === "function") && v !== null && typeof Reflect.get(v, "postMessage") === "function"

const isListens = (
  v: unknown,
): v is {
  readonly addEventListener: (t: "message", fn: (e: unknown) => void) => void
  readonly removeEventListener: (t: "message", fn: (e: unknown) => void) => void
} =>
  typeof v === "object" && v !== null && typeof Reflect.get(v, "addEventListener") === "function" && typeof Reflect.get(v, "removeEventListener") === "function"

const winOf = (f: unknown): unknown => (typeof f === "object" && f !== null ? Reflect.get(f, "contentWindow") : null)

export function FrameView({ html, title, height, onMessage, ref }: FrameViewProps) {
  const frame = useRef<HTMLIFrameElement>(null)
  useImperativeHandle(
    ref,
    () => ({
      deliver: (reply) => {
        const w = winOf(frame.current)
        if (isPosts(w)) w.postMessage(reply, "*")
      },
    }),
    [],
  )
  useEffect(() => {
    const page: unknown = globalThis
    if (!isListens(page)) return undefined
    const listener = (event: unknown): void => {
      if (typeof event !== "object" || event === null) return
      const from: unknown = Reflect.get(event, "source")
      if (from !== null && from === winOf(frame.current)) onMessage(Reflect.get(event, "data"))
    }
    page.addEventListener("message", listener)
    return () => page.removeEventListener("message", listener)
  }, [onMessage])
  return (
    <iframe
      ref={frame}
      title={title}
      sandbox="allow-scripts"
      srcDoc={html}
      style={{ border: 0, width: "100%", display: "block", ...(height === null ? { flex: 1, height: "100%" } : { height }) }}
    />
  )
}
