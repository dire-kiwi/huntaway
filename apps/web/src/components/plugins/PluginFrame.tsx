import { useAtomValue } from "@effect/atom-react"
import { pluginCall, pluginEventAtom, pluginPeersAtom, query, type PluginPeer } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { Exit } from "effect"
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react"
import { exitError, runExit } from "../../state/mutation"
import { navigate, openTask } from "../../state/route"
import { followsFrameInput, fromFrame, openable, trackBoardInput } from "../task/htmlFrame"
import { Loading } from "../ui/Loading"
import { boardVars, pluginFrame, type FrameContext } from "./frameSource"

const NO_QUERY: Readonly<Record<string, string>> = {}
const boardPath = (path: unknown): string | null => (typeof path === "string" && path.startsWith("/") && !path.startsWith("//") ? path : null)

export function PluginFrame({
  host,
  plugin,
  slot,
  path = "",
  search = "",
  taskId = null,
  fill = false,
  onTitle,
  onEmpty,
}: {
  host: string
  plugin: string
  slot: FrameContext["slot"]
  path?: string
  search?: string
  taskId?: string | null
  fill?: boolean
  onTitle?: (title: string | null) => void
  onEmpty?: (empty: boolean) => void
}) {
  const payload = useMemo(
    () => ({
      plugin,
      slot,
      path,
      query: search === "" ? NO_QUERY : Object.fromEntries(new URLSearchParams(search)),
      task_id: taskId === null ? null : TaskId.make(taskId),
    }),
    [plugin, slot, path, search, taskId],
  )
  const result = useAtomValue(query("plugins.page", host, payload))
  return (
    <Loading result={result}>
      {(page) =>
        page.type === "redirect" ? (
          <Redirect plugin={plugin} path={page.path} />
        ) : (
          <Frame
            host={host}
            html={page.html}
            empty={page.empty}
            title={page.title}
            context={{ host, plugin, slot, path, task_id: taskId }}
            fill={fill}
            onTitle={onTitle}
            onEmpty={onEmpty}
          />
        )
      }
    </Loading>
  )
}

function Redirect({ plugin, path }: { plugin: string; path: string }) {
  useEffect(() => navigate(`/${plugin}/${path.replace(/^\/+/, "")}`, { replace: true }), [plugin, path])
  return null
}

function Frame({
  host,
  html,
  empty,
  title,
  context,
  fill,
  onTitle,
  onEmpty,
}: {
  host: string
  html: string
  empty: boolean
  title: string | null
  context: FrameContext
  fill: boolean
  onTitle: ((title: string | null) => void) | undefined
  onEmpty: ((empty: boolean) => void) | undefined
}) {
  const frame = useRef<HTMLIFrameElement | null>(null)
  const [height, setHeight] = useState(0)
  const { plugin, slot, path, task_id } = context

  useEffect(() => onTitle?.(title), [onTitle, title])
  useEffect(() => onEmpty?.(empty), [onEmpty, empty])
  useLayoutEffect(() => {
    frame.current?.setAttribute("srcdoc", pluginFrame(html, boardVars(), { host, plugin, slot, path, task_id }, !fill))
  }, [html, host, plugin, slot, path, task_id, fill])

  const event = useAtomValue(pluginEventAtom(host, plugin))
  useEffect(() => {
    if (event !== null) frame.current?.contentWindow?.postMessage({ iaPluginEvent: event, host }, "*")
  }, [event, host])

  const peers = useAtomValue(pluginPeersAtom(host, plugin))
  const latestPeers = useRef(peers)
  useEffect(() => {
    if (latestPeers.current === peers) return
    latestPeers.current = peers
    frame.current?.contentWindow?.postMessage({ iaPluginHosts: peers }, "*")
  }, [peers])

  useEffect(() => {
    trackBoardInput()
    const reply = (id: number, answer: { ok: true; value: unknown } | { ok: false; error: string }) =>
      frame.current?.contentWindow?.postMessage({ iaPluginReply: { id, ...answer } }, "*")
    const onMessage = (e: MessageEvent) => {
      if (!fromFrame(frame.current, e.source) || !e.data || typeof e.data !== "object") return
      const m: unknown = e.data.iaPlugin
      if (m && typeof m === "object") {
        const kind = Reflect.get(m, "kind")
        if (kind === "call") {
          const id = Reflect.get(m, "id")
          const method = Reflect.get(m, "method")
          const asked: unknown = Reflect.get(m, "host")
          if (typeof id !== "number" || typeof method !== "string") return
          const on = typeof asked === "string" ? asked : host
          if (!latestPeers.current.some((p) => p.id === on)) return reply(id, { ok: false, error: `${plugin} isn't running on host ${on}` })
          void runExit(pluginCall(on, plugin, method, Reflect.get(m, "payload"))).then((exit) =>
            reply(id, Exit.isSuccess(exit) ? { ok: true, value: exit.value } : { ok: false, error: exitError(exit) ?? "interrupted" }),
          )
        } else if (kind === "hosts") {
          const id = Reflect.get(m, "id")
          if (typeof id === "number") reply(id, { ok: true, value: latestPeers.current })
        } else if (kind === "navigate" && navigator.userActivation?.isActive) {
          const to = boardPath(Reflect.get(m, "path"))
          if (to !== null) navigate(to)
        } else if (kind === "openTask" && navigator.userActivation?.isActive) {
          const id = Reflect.get(m, "id")
          if (typeof id === "string") openTask(id)
        } else if (kind === "height") {
          const h = Reflect.get(m, "height")
          if (typeof h === "number") setHeight(Math.min(Math.max(h, 0), 4000))
        }
        return
      }
      if (typeof e.data.iaOpen !== "string") return
      let url: URL
      try {
        url = new URL(e.data.iaOpen)
      } catch {
        return
      }
      if (url.origin === window.location.origin) {
        if (navigator.userActivation?.isActive) navigate(url.pathname + url.search + url.hash)
      } else if (openable(url.href) && followsFrameInput(frame.current)) window.open(url.href, "_blank", "noopener,noreferrer")
    }
    window.addEventListener("message", onMessage)
    return () => window.removeEventListener("message", onMessage)
  }, [host, plugin])

  if (empty) return null
  return (
    <>
      <iframe
        ref={frame}
        title={title ?? plugin}
        sandbox="allow-scripts"
        className={fill ? "h-full w-full border-0" : "w-full border-0"}
        style={fill ? undefined : { height }}
      />
      {peers.map((p) => (p.self ? null : <PeerEvents key={p.id} peer={p} plugin={plugin} frame={frame} />))}
    </>
  )
}

function PeerEvents({ peer, plugin, frame }: { peer: PluginPeer; plugin: string; frame: RefObject<HTMLIFrameElement | null> }) {
  const event = useAtomValue(pluginEventAtom(peer.id, plugin))
  useEffect(() => {
    if (event !== null) frame.current?.contentWindow?.postMessage({ iaPluginEvent: event, host: peer.id }, "*")
  }, [event, peer.id, frame])
  return null
}
