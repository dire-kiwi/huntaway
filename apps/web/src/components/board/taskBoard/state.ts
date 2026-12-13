import { useAtom } from "@effect/atom-react"
import { Schema } from "effect"
import { Inbox, Kanban, List, Network } from "lucide-react"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject, type UIEvent, type WheelEvent } from "react"
import {
  hostStatuses,
  isArchived,
  isAssistants,
  isLearningThread,
  isPenThreads,
  keyPrefix,
  STATUSES,
  taskLabels,
  type HostProject as Project,
  type HostTask as Task,
} from "@huntaway/client"
import { Status, type Host } from "@huntaway/contracts"
import { groupTasks } from "../../../projectGroups"
import { useBoard } from "../../../state/board"
import { archivedSectionAtom, backlogAtom, boardColumnAtom, boardSortAtom, boardViewAtom } from "../../../state/prefs"
import { after } from "../../../state/timers"
import { isGroupTask, useShallow } from "../../boardHelpers"
import { useReminderClock } from "../../task/Reminders"
import { useClock } from "../../ui"
import { parseJson, toJson } from "../../ui/json"
import { isDue, reminderTasks } from "../../ui/reminders"
import type { FilterOption } from "../BoardControls"
import {
  EMPTY_QUERY,
  isFiltering,
  isSortKey,
  showsStatus,
  sortTasks,
  TASK_FLAGS,
  TASK_KINDS,
  taskKinds,
  taskMatcher,
  type BoardQuery,
  type SortKey,
  type TaskFlag,
  type TaskKind,
} from "../boardQuery"
import { byStatus } from "../stacks"
import { useCreatedProgress } from "../TaskCard"

export const CAN_ADD: ReadonlySet<Status> = new Set<Status>(["todo", "backlog"])
export const COLLAPSE_EMPTY: ReadonlySet<Status> = new Set<Status>(["todo", "backlog", "needs_attention"])
export const asStrip = (status: Status, count: number, backlogOpen: boolean) =>
  (status === "backlog" && !backlogOpen) || (count === 0 && COLLAPSE_EMPTY.has(status))
export const QUEUE: Status = "ready_for_merge"
export const FROM_REMINDERS = "text/from-reminders"
export const WIDE_VIEWS = 1500
export const WIDE_BOARD = 1180

export const VIEWS = [
  { id: "board", label: "Board", icon: Kanban, title: "Board view: a column for each status" },
  { id: "list", label: "List", icon: List, title: "List view: a section for each status" },
  { id: "triage", label: "Triage", icon: Inbox, title: "Triage view: what needs you, most pressing first" },
  { id: "graph", label: "Graph", icon: Network, title: "Graph view: which tasks led to which, and what waits on what" },
] as const
export type BoardView = (typeof VIEWS)[number]["id"]
export type DropTarget = { status: Status; before: string | null; lane?: string | undefined }

export function stripAction(
  s: { id: Status; label: string },
  count: number,
  canAdd: boolean,
  toggleBacklog: () => void,
  newTaskIn: (status: Status) => void,
): { title: string; onClick?: (() => void) | undefined; adds?: boolean } {
  if (count > 0) return { title: `Show the backlog (${count})`, onClick: toggleBacklog }
  if (canAdd && CAN_ADD.has(s.id)) return { title: `${s.label} is empty. New task in ${s.label}`, onClick: () => newTaskIn(s.id), adds: true }
  return { title: `${s.label}: nothing here` }
}

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [])
const isKind = (k: string): k is TaskKind => TASK_KINDS.some((x) => x.id === k)
const isFlag = (f: string): f is TaskFlag => TASK_FLAGS.some((x) => x.id === f)
const queryKey = (board: string) => `ia.board.query.${board}`

function loadQuery(board: string): BoardQuery {
  try {
    const q = parseJson(sessionStorage.getItem(queryKey(board)) ?? "null")
    if (!q || typeof q !== "object") return EMPTY_QUERY
    const kept: Partial<Record<keyof BoardQuery, unknown>> = q
    return {
      statuses: strings(kept.statuses).filter(Schema.is(Status)),
      kinds: strings(kept.kinds).filter(isKind),
      projects: strings(kept.projects),
      flags: strings(kept.flags).filter(isFlag),
    }
  } catch {
    return EMPTY_QUERY
  }
}

export function dropPosition(column: { id: string; position: number }[], at: number): { position: number; moves: { id: string; position: number }[] } {
  const prev = column[at - 1]
  const next = column[at]
  const position = !prev && !next ? 1 : !next ? (prev?.position ?? 0) + 1 : !prev ? next.position - 1 : (prev.position + next.position) / 2
  if ((!prev || prev.position < position) && (!next || position < next.position)) return { position, moves: [] }
  return {
    position: at + 1,
    moves: column.map((t, i) => ({ id: t.id, position: i < at ? i + 1 : i + 2 })).filter((m, i) => m.position !== column[i]?.position),
  }
}

const onKanbanWheel = (e: WheelEvent<HTMLDivElement>) => {
  const el0 = e.currentTarget
  if (e.shiftKey || e.ctrlKey || e.deltaY === 0 || Math.abs(e.deltaX) >= Math.abs(e.deltaY) || el0.scrollWidth <= el0.clientWidth) return
  for (let el = e.target instanceof HTMLElement ? e.target : null; el && el !== el0; el = el.parentElement) {
    const y = getComputedStyle(el).overflowY
    if ((y === "auto" || y === "scroll") && (e.deltaY < 0 ? el.scrollTop > 0 : el.scrollTop + el.clientHeight < el.scrollHeight - 1)) return
  }
  el0.scrollLeft += e.deltaMode === 1 ? e.deltaY * 16 : e.deltaMode === 2 ? e.deltaY * el0.clientWidth : e.deltaY
}

export function useBoardLayout() {
  const [root, setRoot] = useState<HTMLDivElement | null>(null)
  const [wide, setWide] = useState(true)
  const [roomy, setRoomy] = useState(true)
  useLayoutEffect(() => {
    if (!root) return undefined
    const fits = (w: number) => {
      setWide(w >= WIDE_BOARD)
      setRoomy(w >= WIDE_VIEWS)
    }
    fits(root.getBoundingClientRect().width)
    const ro = new ResizeObserver(([e]) => e && fits(e.contentRect.width))
    ro.observe(root)
    return () => ro.disconnect()
  }, [root])
  const kanbanRef = useRef<HTMLDivElement>(null)
  return { root, setRoot, wide, roomy, kanbanRef, onKanbanWheel }
}

export function useBoardQuery(boardKey: string, kanbanRef: RefObject<HTMLDivElement | null>) {
  const [view, changeView] = useAtom(boardViewAtom)
  const [collapsed, setCollapsed] = useState<Set<Status>>(() => new Set())
  const [backlog, setBacklog] = useAtom(backlogAtom)
  const backlogOpen = backlog === "open"
  const [archived, setArchived] = useAtom(archivedSectionAtom)
  const archivedOpen = archived === "open"
  const [query, setQuery] = useState(() => loadQuery(boardKey))
  const [search, setSearch] = useState("")
  useEffect(() => {
    if (isFiltering(query)) sessionStorage.setItem(queryKey(boardKey), toJson(query))
    else sessionStorage.removeItem(queryKey(boardKey))
  }, [boardKey, query])
  const [keptSort, changeSort] = useAtom(boardSortAtom)
  const sort: SortKey = isSortKey(keptSort) ? keptSort : "manual"
  const toggleBacklog = () => {
    setBacklog(backlogOpen ? "closed" : "open")
    if (!backlogOpen) requestAnimationFrame(() => kanbanRef.current?.scrollTo({ left: 0, behavior: "smooth" }))
  }
  const toggleArchived = (open = !archivedOpen) => setArchived(open ? "open" : "closed")
  const showArchived = () => {
    changeView("list")
    toggleArchived(true)
    requestAnimationFrame(() => document.getElementById("archived-tasks")?.scrollIntoView({ behavior: "smooth", block: "start" }))
  }
  const toggleCollapsed = (status: Status) =>
    setCollapsed((c) => {
      const next = new Set(c)
      if (!next.delete(status)) next.add(status)
      return next
    })
  return {
    view,
    changeView,
    collapsed,
    toggleCollapsed,
    backlogOpen,
    toggleBacklog,
    archivedOpen,
    toggleArchived,
    showArchived,
    query,
    setQuery,
    search,
    setSearch,
    sort,
    changeSort,
  }
}
export type BoardQueryState = ReturnType<typeof useBoardQuery>

const shownColumns = new WeakSet<HTMLElement>()

export function useBoardColumn({
  boardKey,
  shownStatuses,
  count,
  total,
}: {
  boardKey: string
  shownStatuses: { id: Status; label: string }[]
  count: (status: Status) => number
  total: number
}) {
  const [picked, setPicked] = useAtom(boardColumnAtom(boardKey))
  const [settled, setColumn] = useState<Status | null>(null)
  const column = picked ?? settled
  const work = shownStatuses.filter((s) => s.id !== "backlog")
  const firstColumn = (work.find((s) => s.id === "needs_attention" && count(s.id)) ?? work.find((s) => count(s.id)) ?? work[0] ?? shownStatuses[0])?.id
  const shownColumn = column && shownStatuses.some((s) => s.id === column) ? column : firstColumn
  if (!column && total > 0 && shownColumn) setColumn(shownColumn)
  const columnIndex = shownStatuses.findIndex((s) => s.id === shownColumn)
  const [columnsEl, columnsRef] = useState<HTMLDivElement | null>(null)
  const columnTabsRef = useRef<HTMLDivElement>(null)
  const scrollingTo = useRef<{ index: number; cancel?: (() => void) | undefined } | null>(null)
  const pickColumn = (s: Status) => setPicked(s)
  useLayoutEffect(() => {
    const el = columnsEl
    if (!el || columnIndex < 0) return
    columnTabsRef.current?.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest", inline: "nearest" })
    const smooth = shownColumns.has(el)
    shownColumns.add(el)
    const left = columnIndex * el.clientWidth
    if (Math.abs(el.scrollLeft - left) <= 1) return
    if (smooth) {
      scrollingTo.current?.cancel?.()
      scrollingTo.current = { index: columnIndex, cancel: "onscrollend" in window ? undefined : after(800, () => (scrollingTo.current = null)) }
    }
    el.scrollTo({ left, behavior: smooth ? "smooth" : "instant" })
  }, [columnIndex, columnsEl])
  const onColumnsScroll = (e: UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget
    const i = Math.round(el.scrollLeft / el.clientWidth)
    if (Math.abs(el.scrollLeft - i * el.clientWidth) > 2) return
    if (scrollingTo.current) {
      if (scrollingTo.current.index === i) scrollingTo.current = null
      return
    }
    const s = shownStatuses[i]?.id
    if (s && s !== shownColumn) pickColumn(s)
  }
  const onColumnsScrollEnd = (e: UIEvent<HTMLDivElement>) => {
    if (!scrollingTo.current) return
    scrollingTo.current = null
    onColumnsScroll(e)
  }
  return { shownColumn, pickColumn, columnsRef, columnTabsRef, onColumnsScroll, onColumnsScrollEnd }
}
export type BoardColumn = ReturnType<typeof useBoardColumn>

const lastPicked = new WeakMap<object, { from: Readonly<Record<string, Task>>; picked: Task[] }>()

export function useBoardTasks({
  hosts,
  hostId,
  projects,
  group,
  profiles,
  only,
  query,
  sort,
  snooze = false,
}: {
  hosts: ReadonlyArray<Host>
  hostId?: string | undefined
  projects: ReadonlyArray<Project>
  group?: string | undefined
  profiles?: Set<string> | undefined
  only?: ((t: Task) => boolean) | undefined
  query: BoardQuery
  sort: SortKey
  snooze?: boolean | undefined
}) {
  const statuses = useMemo(() => {
    const on = hostId
      ? [hosts.find((h) => h.id === hostId)]
      : hosts.filter((h) => projects.some((p) => p.host_id === h.id) || [...(profiles ?? [])].some((k) => k.startsWith(`${h.id}:`)))
    const ids = new Set(on.flatMap((h) => hostStatuses(h).map((s) => s.id)))
    const shown = STATUSES.filter((s) => ids.has(s.id) || s.id === "todo")
    return [...shown.filter((s) => s.id === "backlog"), ...shown.filter((s) => s.id !== "backlog")]
  }, [hosts, hostId, projects, profiles])
  const createdProgress = useCreatedProgress()
  const progressOf = (t: Task) => (isGroupTask(t) || taskLabels(t).includes("plan") ? createdProgress[t.id] : undefined)
  const byId = useMemo(() => new Map(projects.map((p) => [`${p.host_id}:${p.id}`, p])), [projects])

  const pickTasks = useMemo(() => {
    const pick = (s: { tasks: Readonly<Record<string, Task>> }): Task[] => {
      const last = lastPicked.get(pick)
      if (last?.from === s.tasks) return last.picked
      const list = Object.values(s.tasks)
      const picked = [
        ...list.filter((t) => t.project_id && byId.has(`${t.host_id}:${t.project_id}`) && t.kind === "task" && !t.parent_id && !isLearningThread(t)),
        ...(group && hostId ? groupTasks(list, hostId, group) : []),
        ...(profiles
          ? list.filter(
              (t) =>
                !t.project_id &&
                t.kind === "task" &&
                !isAssistants(t) &&
                !isPenThreads(t) &&
                !isLearningThread(t) &&
                profiles.has(`${t.host_id}:${t.profile_id}`),
            )
          : []),
      ]
      const kept = only ? picked.filter(only) : picked
      lastPicked.set(pick, { from: s.tasks, picked: kept })
      return kept
    }
    return pick
  }, [byId, group, hostId, profiles, only])
  const tasks = useBoard(useShallow(pickTasks))

  const now = useClock(60_000)
  const { columns, archived } = useMemo(() => {
    const by = byStatus((): Task[] => [])
    const old: Task[] = []
    for (const t of tasks) (isArchived(t, now) ? old : by[t.status]).push(t)
    const doneAt = (t: Task) => t.done_at ?? t.updated_at
    return {
      columns: byStatus((k) => by[k].toSorted((a, b) => a.position - b.position || a.created_at.localeCompare(b.created_at))),
      archived: old.toSorted((a, b) => doneAt(b).localeCompare(doneAt(a))),
    }
  }, [tasks, now])
  const projectOf = (t: Task) => byId.get(`${t.host_id}:${t.project_id ?? ""}`)
  const shownStatuses = useMemo(() => statuses.filter((s) => showsStatus(query, s.id)), [statuses, query])
  const filtering = isFiltering(query)
  const keep = useMemo(() => taskMatcher(query), [query])
  const keyOf = useCallback((t: Task) => `${keyPrefix(t, byId.get(`${t.host_id}:${t.project_id ?? ""}`))}-${t.number}`, [byId])
  const projectName = useCallback((t: Task) => byId.get(`${t.host_id}:${t.project_id ?? ""}`)?.name ?? t.group_name ?? undefined, [byId])
  const reminders = useMemo(() => reminderTasks(tasks).filter(keep), [tasks, keep])
  const reminderNow = useReminderClock(snooze ? reminders : [])
  const snoozedIds = snooze
    ? reminders
        .filter((t) => !isDue(t, reminderNow))
        .map((t) => t.id)
        .join(" ")
    : ""
  const { shown, shownArchived } = useMemo(() => {
    const snoozed = new Set(snoozedIds.split(" "))
    const show = (t: Task) => keep(t) && !snoozed.has(t.id)
    return { shown: byStatus((k) => sortTasks(columns[k].filter(show), sort)), shownArchived: sortTasks(archived.filter(show), sort) }
  }, [columns, archived, sort, keep, snoozedIds])
  const shownTasks = useMemo(
    () => [...shownStatuses.flatMap((s) => shown[s.id]), ...(showsStatus(query, "done") ? shownArchived : [])],
    [shown, shownArchived, shownStatuses, query],
  )
  const total = statuses.reduce((n, s) => n + columns[s.id].length, archived.length)
  const shownCount = shownStatuses.reduce((n, s) => n + shown[s.id].length, showsStatus(query, "done") ? shownArchived.length : 0)
  const statusOptions: FilterOption<Status>[] = statuses.map((s) => ({ id: s.id, label: s.label }))
  const kinds = useMemo(() => {
    const on = new Set<TaskKind>(query.kinds)
    for (const ts of [...Object.values(columns), archived]) for (const t of ts) for (const k of taskKinds(t)) on.add(k)
    return [...on]
  }, [columns, archived, query.kinds])
  const projectOptions = useMemo(() => {
    const options: FilterOption<string>[] = projects.map((p) => ({
      id: `${p.host_id}:${p.id}`,
      label: hosts.length > 1 && !hostId ? `${p.name} (${hosts.find((h) => h.id === p.host_id)?.name ?? "?"})` : p.name,
    }))
    if (group || profiles) options.push({ id: "", label: group ? "Group tasks" : "No project" })
    return options
  }, [projects, hosts, hostId, group, profiles])

  return {
    statuses,
    progressOf,
    tasks,
    columns,
    archived,
    projectOf,
    shownStatuses,
    filtering,
    keyOf,
    projectName,
    keep,
    now,
    shown,
    shownArchived,
    shownTasks,
    reminders,
    reminderNow,
    total,
    shownCount,
    statusOptions,
    kinds,
    projectOptions,
  }
}
export type BoardTasks = ReturnType<typeof useBoardTasks>
