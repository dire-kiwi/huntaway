import { useAtomValue } from "@effect/atom-react"
import { type PluginPeer, pluginCall, pluginEventAtom, pluginPeersAtom, query } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { Cause, Exit } from "effect"
import { AsyncResult } from "effect/reactivity"
import { type RefObject, useCallback, useEffect, useMemo, useRef, useState } from "react"
import { ActivityIndicator, View } from "react-native"
import { frameBase, type FrameContext, frameDocument, frameLink, frameMessage, type PageRef, pagePath, queryOf, targetOfBoardPath } from "../logic/pages"
import { openTarget } from "../state/board"
import { errorText, exitError, nowMillis, runExit } from "../state/core"
import { colors, frameVars } from "../theme"
import { type FrameHandle, FrameView } from "./frameView"
import { Empty } from "./ui"

export function PluginFrame(p: {
  readonly host: string
  readonly page: PageRef
  readonly slot?: FrameContext["slot"]
  readonly taskId?: string | null
  readonly fill?: boolean
  readonly onTitle?: (title: string | null) => void
  readonly onEmpty?: (empty: boolean) => void
  readonly onRedirect?: (to: PageRef) => void
  readonly onLeave?: () => void
}) {
  const slot = p.slot ?? "page"
  const taskId = p.taskId ?? null
  const path = pagePath(p.page.path)
  const payload = useMemo(
    () => ({ plugin: p.page.plugin, slot, path, query: queryOf(p.page.search), task_id: taskId === null ? null : TaskId.make(taskId) }),
    [p.page.plugin, p.page.search, slot, path, taskId],
  )
  const result = useAtomValue(query("plugins.page", p.host, payload))
  const shown = AsyncResult.isSuccess(result) ? result.value : null
  const redirect = shown?.type === "redirect" ? shown.path : null
  useEffect(() => {
    if (redirect !== null) p.onRedirect?.({ plugin: p.page.plugin, path: redirect.replace(/^\/+/, ""), search: "" })
  }, [redirect, p.onRedirect, p.page.plugin])
  const title = shown?.type === "html" ? shown.title : null
  const empty = shown?.type === "html" && shown.empty
  useEffect(() => p.onTitle?.(title), [p.onTitle, title])
  useEffect(() => p.onEmpty?.(empty), [p.onEmpty, empty])
  if (shown === null) {
    if (!p.fill) return null
    return AsyncResult.isFailure(result) ? (
      <Empty icon="alert-circle-outline" title="This page can't be shown." hint={errorText(Cause.squash(result.cause))} />
    ) : (
      <ActivityIndicator style={{ marginTop: 32 }} color={colors.accent} />
    )
  }
  if (shown.type === "redirect" || shown.empty) return null
  return (
    <Frame
      host={p.host}
      html={shown.html}
      title={shown.title ?? p.page.plugin}
      context={{ host: p.host, plugin: p.page.plugin, slot, path, task_id: taskId }}
      base={frameBase(p.page)}
      fill={Boolean(p.fill)}
      onLeave={p.onLeave}
    />
  )
}

function Frame(p: {
  readonly host: string
  readonly html: string
  readonly title: string
  readonly context: FrameContext
  readonly base: string
  readonly fill: boolean
  readonly onLeave: (() => void) | undefined
}) {
  const frame = useRef<FrameHandle>(null)
  const moved = useRef(0)
  const scrolled = useRef(0)
  const [height, setHeight] = useState(0)
  const { plugin, slot, path, task_id } = p.context
  const doc = useMemo(
    () =>
      frameDocument(p.html, { vars: frameVars, context: { host: p.host, plugin, slot, path, task_id }, base: p.base, report: !p.fill, y: scrolled.current }),
    [p.html, p.host, plugin, slot, path, task_id, p.base, p.fill],
  )
  const event = useAtomValue(pluginEventAtom(p.host, plugin))
  useEffect(() => {
    if (event !== null) frame.current?.deliver({ iaPluginEvent: event, host: p.host })
  }, [event, p.host])
  const peers = useAtomValue(pluginPeersAtom(p.host, plugin))
  const latestPeers = useRef(peers)
  useEffect(() => {
    if (latestPeers.current === peers) return
    latestPeers.current = peers
    frame.current?.deliver({ iaPluginHosts: peers })
  }, [peers])
  const onMessage = useCallback(
    (data: unknown) => {
      const m = frameMessage(data)
      if (!m) return
      if (m.kind === "height") return setHeight(m.height)
      if (m.kind === "scroll") {
        scrolled.current = m.y
        return
      }
      if (m.kind === "hosts") return frame.current?.deliver({ iaPluginReply: { id: m.id, ok: true, value: latestPeers.current } })
      if (m.kind === "call") {
        const on = m.host ?? p.host
        if (!latestPeers.current.some((x) => x.id === on))
          return frame.current?.deliver({ iaPluginReply: { id: m.id, ok: false, error: `${plugin} isn't running on host ${on}` } })
        return runExit(pluginCall(on, plugin, m.method, m.payload), (exit) =>
          frame.current?.deliver({
            iaPluginReply: Exit.isSuccess(exit) ? { id: m.id, ok: true, value: exit.value } : { id: m.id, ok: false, error: exitError(exit) ?? "interrupted" },
          }),
        )
      }
      const target = m.kind === "open" ? frameLink(m.url) : m.kind === "openTask" ? ({ kind: "task", id: m.id } as const) : targetOfBoardPath(m.path)
      const now = nowMillis()
      if (!target || now - moved.current < 700) return
      moved.current = now
      p.onLeave?.()
      openTarget(target, { ask: true, host: p.host })
    },
    [p.host, plugin, p.onLeave],
  )
  return (
    <View style={p.fill ? { flex: 1, backgroundColor: colors.bg } : { height }}>
      <FrameView ref={frame} html={doc} title={p.title} height={p.fill ? null : height} onMessage={onMessage} />
      {peers.map((peer) => (peer.self ? null : <PeerEvents key={peer.id} peer={peer} plugin={plugin} frame={frame} />))}
    </View>
  )
}

function PeerEvents(p: { readonly peer: PluginPeer; readonly plugin: string; readonly frame: RefObject<FrameHandle | null> }) {
  const event = useAtomValue(pluginEventAtom(p.peer.id, p.plugin))
  useEffect(() => {
    if (event !== null) p.frame.current?.deliver({ iaPluginEvent: event, host: p.peer.id })
  }, [event, p.peer.id, p.frame])
  return null
}
