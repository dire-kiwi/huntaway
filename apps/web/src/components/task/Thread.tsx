import { backgroundIdle, isLearningThread, type HostTask as Task } from "@huntaway/client"
import type { Turn } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Hourglass, Loader2 } from "lucide-react"
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { SummaryBar } from "./Review"
import { RewindDialog, rewound } from "./Rewind"
import { BackgroundBanner } from "./thread/Background"
import { Composer } from "./thread/Composer"
import { InMainThread, ThreadCtx, ThreadSource } from "./thread/context"
import { ItemList, TurnsCtx } from "./thread/ItemList"
import { itemModel } from "./thread/itemModel"
import { SubagentBar, SubagentRows, SubagentThread } from "./thread/subagents"
import { useSubagentView, type Subagent } from "./thread/subagentView"
import type { Item, ThreadModel } from "./thread/threadModel"
import { useLoadOlder, usePreviewText, useReloadThread, useThreadView } from "./thread/threadView"
import { useTurns } from "./turns"
import { RunningDot, WaitReason, waitTitle } from "../ui"

type ThreadProps = { task: Task; cwd?: string | null | undefined; placeholder?: string | undefined; empty?: ReactNode; summaries?: boolean | undefined }

export const Thread = memo(function Thread(props: ThreadProps) {
  const view = useItemsView(props.task)
  return <ThreadView {...props} model={view.model} paging={view.paging} notice={view.notice} />
})

interface Paging {
  loaded: boolean
  more: boolean
  loading: boolean
  oldest: number | undefined
  loadOlder: () => Promise<void>
  before: (sub: Subagent) => boolean
  retry: () => void
}

const NO_SNAPSHOT = { items: [], requests: [] }

function useItemsView(task: Task): { model: ThreadModel; paging: Paging; notice: string | undefined } {
  const thread = useThreadView(task)
  const loadOlder = useLoadOlder(task)
  const retry = useReloadThread(task)
  const snap = thread.snap
  const start = snap?.start ?? 0
  const context = snap?.context
  const items = snap?.items
  const paging = useMemo<Paging>(
    () => ({
      loaded: !!items,
      more: start > 0,
      loading: thread.loading,
      oldest: start,
      loadOlder,
      before: (sub) => !!context && (items ?? []).slice(0, context.length).some((i) => i.id === sub.id),
      retry,
    }),
    [items, start, context, thread.loading, loadOlder, retry],
  )
  return { model: itemModel(task.id, snap ?? NO_SNAPSHOT, task.running), paging, notice: thread.failed ?? undefined }
}

function ThreadView({
  task,
  cwd,
  placeholder,
  empty,
  summaries,
  model,
  paging,
  notice,
}: ThreadProps & { model: ThreadModel; paging: Paging; notice: string | undefined }) {
  const [olderFailed, setOlderFailed] = useState(false)
  const scroller = useRef<HTMLDivElement>(null)
  const root = useRef<HTMLDivElement>(null)
  const list = useRef<HTMLDivElement>(null)
  const pinned = useRef(true)
  const follow = useCallback(() => {
    const el = scroller.current
    if (el && pinned.current) el.scrollTop = el.scrollHeight
  }, [])

  const turns = useTurns(task)
  const [rewinding, setRewinding] = useState<Turn | null>(null)
  const turnsCtx = useMemo(() => {
    const all = turns.data?.turns
    if (!all?.length) return null
    const byMessage = new Map<number, Turn>()
    for (const t of all) if (t.message_id !== null && !byMessage.has(t.message_id)) byMessage.set(t.message_id, t)
    return { byMessage, rewind: setRewinding }
  }, [turns.data])
  const items = useStableGroupKeys(model.items, task.id)
  const more = paging.more
  const loadEarlier = useCallback(() => void paging.loadOlder().catch(() => setOlderFailed(true)), [paging])
  const data = useMemo(
    () => ({ ...model, running: task.running, cwd, hostId: task.host_id, taskId: task.id, follow, more, loadEarlier }),
    [model, task.running, cwd, task.host_id, task.id, follow, more, loadEarlier],
  )
  const [threadSource] = useState(() => new ThreadSource())
  useLayoutEffect(() => threadSource.update(data), [threadSource, data])

  const viewId = useSubagentView((s) => s.open[task.id])
  const show = useSubagentView((s) => s.show)
  const viewed = viewId ? model.subagents.get(viewId) : undefined
  const viewKey = viewed?.id ?? null
  const [failedIn, setFailedIn] = useState(viewKey)
  if (failedIn !== viewKey) {
    setFailedIn(viewKey)
    setOlderFailed(false)
  }
  const mainScroll = useRef<number | null>(null)
  const shownView = useRef(viewKey)
  const oldest = paging.oldest
  const shownOldest = useRef(oldest)
  const anchor = useRef<{ el: Element; top: number } | null>(null)
  const noteTop = useCallback(() => {
    if (shownView.current === null) anchor.current = topItem(scroller.current, list.current)
  }, [])

  useLayoutEffect(() => {
    const el = scroller.current
    const moved = anchor.current
    const back = shownView.current !== null && viewKey === null
    const paged = shownOldest.current !== oldest
    shownOldest.current = oldest
    if (!el) return
    const restore = () => {
      if (moved?.el.isConnected) el.scrollTop += moved.el.getBoundingClientRect().top - moved.top
    }
    if (shownView.current !== viewKey) {
      shownView.current = viewKey
      el.scrollTop = viewKey || mainScroll.current == null ? el.scrollHeight : mainScroll.current
      if (back) restore()
      pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80
    } else if (pinned.current) el.scrollTop = el.scrollHeight
    else if (viewKey === null && paged) restore()
    noteTop()
  })

  const fetchOlder = () => void paging.loadOlder().catch(() => setOlderFailed(true))
  const loadOlder = () => {
    setOlderFailed(false)
    fetchOlder()
  }
  const nearTop = () => {
    const el = scroller.current
    if (el && shownView.current === null && paging.more && !paging.loading && !olderFailed && el.scrollTop < 800) fetchOlder()
  }
  useEffect(nearTop)
  const viewedBefore = !!viewed && paging.before(viewed)
  useEffect(() => {
    if (viewedBefore && paging.more && !paging.loading && !olderFailed) paging.loadOlder().catch(() => setOlderFailed(true))
  }, [viewedBefore, paging, olderFailed])

  // Escape goes back from a subagent thread before the task panel's window handler closes it.
  useEffect(() => {
    if (!viewed) return undefined
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return
      const target = e.target instanceof Element ? e.target : null
      if (target?.closest("input, textarea, [role=combobox], [contenteditable]") || document.querySelector("[data-modal]")) return
      const modal = document.querySelector("[data-task-modal]")
      if (modal && !modal.contains(root.current)) return
      e.preventDefault()
      show(task.id, viewed.parent)
    }
    document.addEventListener("keydown", onKey)
    return () => document.removeEventListener("keydown", onKey)
  }, [viewed, show, task.id])

  return (
    <ThreadCtx.Provider value={threadSource}>
      <div ref={root} className="flex h-full min-h-0 flex-col" data-thread={notice ? "notice" : paging.loaded ? "items" : undefined}>
        {viewed && <SubagentBar sub={viewed} />}
        <div
          ref={scroller}
          data-autoscroll=""
          onScroll={(e) => {
            const el = e.currentTarget
            pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80
            if (shownView.current === null) mainScroll.current = el.scrollTop
            noteTop()
            nearTop()
          }}
          className="min-h-0 flex-1 overflow-y-auto"
        >
          {notice && (
            <>
              <div className="mx-auto w-full max-w-3xl px-5 pt-6 text-[12.5px] text-muted narrow:px-3 narrow:pt-4">{notice}</div>
              <div className="flex justify-center pt-5 text-[12px] text-faint">
                <button onClick={paging.retry} className="hover:text-muted">
                  Couldn't load the thread. Try again
                </button>
              </div>
            </>
          )}
          {paging.more && (!viewed || paging.loading || viewedBefore) && (
            <div className="flex justify-center pt-5 text-[12px] text-faint">
              {paging.loading ? (
                <span className="flex items-center gap-1.5">
                  <Loader2 size={12} className="animate-spin" /> Loading earlier messages…
                </span>
              ) : (
                <button onClick={loadOlder} className="hover:text-muted">
                  {olderFailed ? "Couldn't load earlier messages. Try again" : "Load earlier messages"}
                </button>
              )}
            </div>
          )}
          {viewed && (
            <div key={viewed.id} className="mx-auto w-full max-w-3xl space-y-4 px-5 py-6 narrow:px-3 narrow:py-4">
              <InMainThread.Provider value={false}>
                <SubagentRows>
                  <SubagentThread sub={viewed} />
                </SubagentRows>
              </InMainThread.Provider>
            </div>
          )}
          <div ref={list} className={clsx("mx-auto w-full max-w-3xl space-y-4 px-5 py-6 narrow:px-3 narrow:py-4", viewed && "hidden")}>
            {paging.loaded && items.length === 0 && !task.running && !paging.more && empty}
            <TurnsCtx.Provider value={turnsCtx}>
              <SubagentRows>
                <ItemList items={items} running={task.running} hostId={task.host_id} cwd={cwd} learning={isLearningThread(task)} />
              </SubagentRows>
            </TurnsCtx.Provider>
            <StreamingText task={task} onGrow={follow} />
            {task.running && !backgroundIdle(task) && (
              <div className="flex items-center gap-2 text-[12.5px] text-muted">
                {task.agent_wait ? (
                  <>
                    <Hourglass size={12} className="shrink-0" />{" "}
                    {task.agent_wait.pull_request ? (
                      <WaitReason wait={{ ...task.agent_wait, reason: `Waiting${task.agent_wait.reason ? `: ${task.agent_wait.reason}` : ""}` }} />
                    ) : (
                      <span title={waitTitle(task.agent_wait)}>Waiting{task.agent_wait.reason ? `: ${task.agent_wait.reason}` : "…"}</span>
                    )}
                  </>
                ) : (
                  <>
                    <RunningDot /> Working…
                  </>
                )}
              </div>
            )}
          </div>
        </div>
        {summaries && <SummaryBar task={task} />}
        <BackgroundBanner task={task} />
        <Composer key={task.id} task={task} placeholder={placeholder} />
        {rewinding && (
          <RewindDialog
            task={task}
            turn={rewinding}
            head={turns.data?.available ? turns.data.head : null}
            onClose={() => setRewinding(null)}
            onDone={(r, convo) => rewound(task, r, convo)}
          />
        )}
      </div>
    </ThreadCtx.Provider>
  )
}

function topItem(scroller: HTMLElement | null, list: HTMLElement | null): { el: Element; top: number } | null {
  if (!scroller || !list) return null
  const top = scroller.getBoundingClientRect().top
  const first = (els: Iterable<Element>) => {
    for (const el of els) {
      const r = el.getBoundingClientRect()
      if (r.bottom > top) return { el, top: r.top }
    }
    return null
  }
  const item = first(list.children)
  return (item && first(item.el.querySelectorAll("[data-tool-row]"))) ?? item
}

const groupKeys = new Map<string, { byCall: Map<string, string>; copies: WeakMap<Item, Item> }>()

function useStableGroupKeys(items: Item[], taskId: string): Item[] {
  return useMemo(() => {
    let entry = groupKeys.get(taskId)
    if (!entry) groupKeys.set(taskId, (entry = { byCall: new Map(), copies: new WeakMap() }))
    const { byCall, copies } = entry
    const out = items.map((it) => {
      if (it.type !== "tools") return it
      const key = it.calls.map((c) => byCall.get(c.id)).find((k) => k != null) ?? it.key
      for (const c of it.calls) byCall.set(c.id, key)
      if (key === it.key) return it
      let copy = copies.get(it)
      if (copy?.key !== key) copies.set(it, (copy = { ...it, key }))
      return copy
    })
    return out.some((it, i) => it !== items[i]) ? out : items
  }, [items, taskId])
}

function StreamingText({ task, onGrow }: { task: Task; onGrow: () => void }) {
  const delta = usePreviewText(task)
  useLayoutEffect(onGrow, [delta, onGrow])
  if (!delta) return null
  return (
    <div className="prose-chat break-words whitespace-pre-wrap">
      {delta
        .split(/\n{2,}/)
        .map((p, n) => [n, p] as const)
        .map(([n, p]) => (
          <p key={n}>{p}</p>
        ))}
    </div>
  )
}
