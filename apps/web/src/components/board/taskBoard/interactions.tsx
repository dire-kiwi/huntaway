import { useAtom } from "@effect/atom-react"
import { Effect, Exit, Schema } from "effect"
import { Atom } from "effect/reactivity"
import { useCallback, useMemo, useState, type DragEvent, type MouseEvent } from "react"
import { isArchived, isAssistant, keyPrefix, mutate, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import { Resolution, TaskId, type Status } from "@huntaway/contracts"
import { useSelection } from "../../../selection"
import { board, useBoard } from "../../../state/board"
import { nowMillis } from "../../../state/clock"
import { exitError, runExit, useMutation } from "../../../state/mutation"
import { stacksAtom, stackViewsAtom } from "../../../state/prefs"
import { openCompare, openTask } from "../../../state/route"
import { moveTaskEffect, shouldStartOnMove } from "../../boardHelpers"
import { moveItem } from "../../layout/MoveTaskModal"
import { titleItem } from "../../layout/TitleModal"
import { reminderMenu, saveMarks, settleItem, starItem } from "../../task/Reminders"
import { taskFacts } from "../../task/view/details/taskFacts"
import { ContextMenu, errorText, isoOf, RESOLUTION_LABELS, StatusIcon, useClock, type MenuItem } from "../../ui"
import { showsStatus, type BoardQuery, type SortKey } from "../boardQuery"
import type { TaskUpdateOptions } from "../ConfirmTodos"
import { attempt, inTab, moveToPen, type PenTab } from "../penModel"
import { penItems, penMenu, useNewPen } from "../Pens"
import { stackTitle, type OnStackMenu } from "../StackCard"
import { columnEntries, groupStacks, isGathered, mergeCheck, withAll, withStack, type MergeCheck, type Stack, type StackViews } from "../stacks"
import { dropPosition, FROM_REMINDERS, type DropTarget } from "./state"

export type Drops = { onDragOver: (e: DragEvent, status: Status) => void; onDrop: (e: DragEvent, status: Status) => void; onLeave: () => void }

const stackViewsKept = Atom.writable(
  (get): StackViews => ({ gathered: get(stacksAtom) !== "spread", own: get(stackViewsAtom) }),
  (ctx, v: StackViews) => {
    ctx.set(stacksAtom, v.gathered ? "gathered" : "spread")
    ctx.set(stackViewsAtom, v.own)
  },
)
const checkOf = (st: Stack): MergeCheck | null => mergeCheck(st, board.get().tasks)
const hasMeta = (_st: Stack) => true

export function useBoardStacks({
  tasks,
  shown,
  keep,
  now,
  query,
  sort,
  kanban,
}: {
  tasks: Task[]
  shown: Record<Status, Task[]>
  keep: (t: Task) => boolean
  now: number
  query: BoardQuery
  sort: SortKey
  kanban: boolean
}) {
  const [views, changeViews] = useAtom(stackViewsKept)
  const [menu, setMenu] = useState<{ x: number; y: number; key: string } | null>(null)
  const [dragStack, setDragStack] = useState<Stack | null>(null)
  const [editing, setEditing] = useState<string | null>(null)
  const [, mergeStackCall] = useMutation("tasks.mergeStack")
  const [, stackThreadCall] = useMutation("tasks.stackThread")

  const stacks = useMemo(() => groupStacks(tasks), [tasks])
  const gathered = useMemo(() => (kanban ? stacks.filter((st) => isGathered(views, st)) : []), [kanban, stacks, views])
  const entries = useMemo(
    () => columnEntries(shown, gathered, keep, (st) => showsStatus(query, st), sort, now, stackTitle),
    [shown, gathered, keep, query, sort, now],
  )
  const spreadOf = useMemo(() => {
    const m = new Map<string, Stack>()
    if (kanban) for (const st of stacks) if (!isGathered(views, st)) for (const t of st.tasks) m.set(t.id, st)
    return m
  }, [kanban, stacks, views])
  const byKey = (key: string) => stacks.find((st) => st.key === key)
  const overColumn = (dropTarget: DropTarget | null, status: Status) =>
    dropTarget?.status === status && (!dragStack || (status === "ready_for_merge" && !!checkOf(dragStack)?.ok))
  const columnCount = (status: Status) => (kanban ? entries[status].length : shown[status].length)
  const inGathered = (t: Task) => gathered.some((st) => st.tasks.includes(t))

  const mergeStack = (st: Stack, setErr: (msg: string | null) => void) => {
    const check = checkOf(st)
    if (!check) return
    if (!check.ok) return setErr(`The stack can't merge yet. ${check.reason}`)
    setErr(null)
    void mergeStackCall(st.bottom.host_id, { id: TaskId.make(st.bottom.id) }).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) setErr(`Couldn't merge the stack: ${failed}`)
    })
  }
  const openThread = (st: Stack, setErr: (msg: string | null) => void) => {
    setErr(null)
    void stackThreadCall(st.bottom.host_id, { id: TaskId.make(st.bottom.id) }).then((exit) => {
      if (Exit.isSuccess(exit)) return openTask(exit.value.id)
      setErr(`Couldn't open the stack's thread: ${exitError(exit) ?? "it failed"}`)
    })
  }
  const onMenu: OnStackMenu = (e, st, button) => {
    e.preventDefault()
    const r = button && e.currentTarget instanceof HTMLElement ? e.currentTarget.getBoundingClientRect() : null
    setMenu({ x: r ? r.right : e.clientX, y: r ? r.bottom + 4 : e.clientY, key: st.key })
  }
  const spread = (st: Stack, gather: boolean) => changeViews(withStack(views, st, gather))
  const menuItems = (st: Stack, setErr: (msg: string | null) => void): MenuItem[] => {
    const check = checkOf(st)
    return [
      ...(check && st.main.some((t) => t.status !== "done")
        ? [
            {
              label: (
                <span className="flex flex-col">
                  <span className="flex items-center gap-2">
                    <StatusIcon status="ready_for_merge" size={13} /> Merge the stack
                  </span>
                  {!check.ok && <span className="max-w-64 pl-[21px] text-[11.5px] whitespace-normal text-faint">{check.reason}</span>}
                </span>
              ),
              onSelect: () => mergeStack(st, setErr),
            },
          ]
        : []),
      { label: "Open the stack's thread", divider: !!check, onSelect: () => openThread(st, setErr) },
      { label: "Spread its cards", onSelect: () => spread(st, false) },
      { label: "Edit its title and description…", onSelect: () => setEditing(st.key) },
    ]
  }
  return {
    kanban,
    views,
    gatherAll: (g: boolean) => changeViews(withAll(g)),
    stacks,
    entries,
    spreadOf,
    byKey,
    checkOf,
    hasMeta,
    overColumn,
    columnCount,
    inGathered,
    mergeStack,
    openThread,
    spread,
    dragStack,
    setDragStack,
    menu,
    setMenu,
    onMenu,
    menuItems,
    editing,
    setEditing,
  }
}
export type BoardStacks = ReturnType<typeof useBoardStacks>

export function useBoardDrops({
  sort,
  columns,
  shown,
  stacks,
  confirmTodos,
  confirmDone,
}: {
  sort: SortKey
  columns: Record<Status, Task[]>
  shown: Record<Status, Task[]>
  stacks: BoardStacks
  confirmTodos: (task: Task, status: Status) => Promise<TaskUpdateOptions | null>
  confirmDone: (task: Task, resolution?: Resolution) => Promise<boolean>
}) {
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)
  const [overLane, setOverLane] = useState<string | null>(null)
  const [dropErr, setDropErr] = useState<string | null>(null)

  const onDragOver = (e: DragEvent, status: Status, lane?: string) => {
    if (e.dataTransfer.types.includes("text/stack-id")) {
      if (status === "ready_for_merge" && !lane) e.preventDefault()
      else e.dataTransfer.dropEffect = "none"
      if (dropTarget?.status !== status || dropTarget.before !== null) setDropTarget({ status, before: null })
      return
    }
    if (!e.dataTransfer.types.includes("text/task-id")) return
    e.preventDefault()
    const cards = e.currentTarget instanceof HTMLElement ? Array.from(e.currentTarget.querySelectorAll<HTMLElement>("[data-task], [data-drop-before]")) : []
    const before = cards.find((c) => {
      const r = c.getBoundingClientRect()
      return e.clientY < r.top + r.height / 2
    })
    const beforeId = sort === "manual" ? (before?.dataset.task ?? before?.dataset.dropBefore ?? null) : null
    if (dropTarget?.status !== status || dropTarget.before !== beforeId || dropTarget.lane !== lane) setDropTarget({ status, before: beforeId, lane })
  }

  const dropTask = (task: Task, status: Status, before: string | null): Promise<void> => {
    const id = task.id
    if (before === id) return Promise.resolve()
    const unarchive = status === "done" && isArchived(task, nowMillis())
    if (sort !== "manual" && task.status === status && !unarchive) return Promise.resolve()
    const col = columns[status].filter((t) => t.id !== id)
    const last = (stacks.kanban ? stacks.entries[status].map((x) => x.task) : shown[status]).findLast((t) => t.id !== id)
    const idx = sort !== "manual" ? -1 : before ? col.findIndex((t) => t.id === before) : last ? col.findIndex((t) => t.id === last.id) + 1 : -1
    const { position, moves } = dropPosition(col, idx === -1 ? col.length : idx)
    if (task.status === status && task.position === position && !moves.length && !unarchive) return Promise.resolve()
    return runExit(
      Effect.gen(function* () {
        const anyway = yield* Effect.promise(() => confirmTodos(task, status))
        if (!anyway) return
        if (status === "done" && !(yield* Effect.promise(() => confirmDone(task)))) return
        const done_at = status !== "done" ? null : unarchive || task.status !== "done" ? isoOf(nowMillis()) : task.done_at
        const all = board.get().tasks
        const moved = moves.flatMap((m) => {
          const was = all[m.id]
          return was ? [{ before: was, position: m.position }] : []
        })
        setDropErr(null)
        yield* Effect.all(
          [
            moveTaskEffect(task, { status, position, ...anyway, ...(unarchive && done_at && { done_at }) }),
            ...moved.map((m) => moveTaskEffect(m.before, { position: m.position })),
          ],
          { concurrency: "unbounded" },
        )
        if (shouldStartOnMove(task, status)) yield* mutate("tasks.send", task.host_id, { id: task.id, text: "" })
      }),
    ).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) setDropErr(failed)
    })
  }

  const onDrop = (e: DragEvent, status: Status, lane?: PenTab) => {
    e.preventDefault()
    const target = dropTarget
    setDropTarget(null)
    const stackKey = e.dataTransfer.getData("text/stack-id")
    if (stackKey) {
      stacks.setDragStack(null)
      const st = stacks.byKey(stackKey)
      if (st && status === "ready_for_merge") stacks.mergeStack(st, setDropErr)
      return
    }
    const id = e.dataTransfer.getData("text/task-id")
    const task = board.get().tasks[id]
    if (!task) return
    if (lane && !inTab(lane, task)) attempt(moveToPen([task], lane.name), setDropErr)
    if (e.dataTransfer.types.includes(FROM_REMINDERS) && task.remind_at)
      saveMarks(task, { remind_at: null }).catch((err: unknown) => setDropErr(errorText(err)))
    void dropTask(board.get().tasks[id] ?? task, status, target?.before ?? null)
  }
  const drops: Drops = { onDragOver, onDrop, onLeave: () => setDropTarget(null) }
  const laneDrops = (lane: PenTab): Drops => ({
    onDragOver: (e, status) => onDragOver(e, status, lane.key),
    onDrop: (e, status) => onDrop(e, status, lane),
    onLeave: drops.onLeave,
  })
  const penDrop = (lane: PenTab) => ({
    onDragOver: (e: DragEvent) => {
      if (!e.dataTransfer.types.includes("text/task-id")) return
      e.preventDefault()
      e.stopPropagation()
      if (dropTarget) setDropTarget(null)
      if (overLane !== lane.key) setOverLane(lane.key)
    },
    onDragLeave: (e: DragEvent) => {
      if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) setOverLane((o) => (o === lane.key ? null : o))
    },
    onDrop: (e: DragEvent) => {
      e.preventDefault()
      e.stopPropagation()
      setOverLane(null)
      const task = board.get().tasks[e.dataTransfer.getData("text/task-id")]
      if (task && !inTab(lane, task)) attempt(moveToPen([task], lane.name), setDropErr)
    },
  })
  return { dropTarget, setDropTarget, overLane, dropErr, setDropErr, drops, laneDrops, penDrop, dropTask }
}
export type BoardDrops = ReturnType<typeof useBoardDrops>

export function useBoardMenus({
  statuses,
  columns,
  confirmTodos,
  confirmDone,
  dropTask,
  setDropErr,
}: {
  statuses: { id: Status; label: string }[]
  columns: Record<Status, Task[]>
  confirmTodos: (task: Task, status: Status) => Promise<TaskUpdateOptions | null>
  confirmDone: (task: Task, resolution?: Resolution) => Promise<boolean>
  dropTask: (task: Task, status: Status, before: string | null) => Promise<void>
  setDropErr: (msg: string | null) => void
}) {
  const [newIn, setNewIn] = useState<Status | null>(null)
  const [newLane, setNewLane] = useState<PenTab | null>(null)
  const [menu, setMenu] = useState<{ x: number; y: number; taskId: string; move?: boolean | undefined } | null>(null)
  const [picking, setPicking] = useState<Task | null>(null)
  const [renaming, setRenaming] = useState<Task | null>(null)
  const [deleting, setDeleting] = useState<Task | null>(null)
  const [moving, setMoving] = useState<Task | null>(null)
  const [penMenuState, setPenMenu] = useState<{ x: number; y: number } | null>(null)
  const { newPen, dialog: newPenDialog } = useNewPen(setDropErr)

  const complete = (task: Task, resolution: Resolution): Promise<void> => {
    const unarchive = isArchived(task, nowMillis())
    const stays = task.status === "done" && !unarchive
    if (stays && task.resolution === resolution) return Promise.resolve()
    return runExit(
      Effect.gen(function* () {
        const anyway = yield* Effect.promise(() => confirmTodos(task, "done"))
        if (!anyway) return
        if (!(yield* Effect.promise(() => confirmDone(task, resolution)))) return
        const done = columns.done.filter((t) => t.id !== task.id)
        const position = stays ? task.position : (done.at(-1)?.position ?? 0) + 1
        const done_at = stays ? task.done_at : isoOf(nowMillis())
        setDropErr(null)
        yield* moveTaskEffect(task, { status: "done", resolution, position, ...anyway, ...(unarchive && done_at && { done_at }) })
      }),
    ).then((exit) => {
      const failed = exitError(exit)
      if (failed !== null) setDropErr(failed)
    })
  }
  const onMenu = useCallback((e: MouseEvent, task: Task, move?: boolean) => {
    e.preventDefault()
    const r = move && e.currentTarget instanceof HTMLElement ? e.currentTarget.getBoundingClientRect() : null
    setMenu({ x: r ? r.right : e.clientX, y: r ? r.bottom + 4 : e.clientY, taskId: task.id, move })
  }, [])
  const menuTask = useBoard((s) => (menu ? s.tasks[menu.taskId] : null))
  const menuSiblings = useBoard((s) =>
    menuTask?.fanout_id ? Object.values(s.tasks).filter((t) => t.host_id === menuTask.host_id && t.fanout_id === menuTask.fanout_id).length : 0,
  )
  const moveItems = (task: Task): MenuItem[] =>
    statuses
      .filter((s) => s.id !== "done")
      .map((s) => ({
        label: (
          <span className="flex items-center gap-2">
            <StatusIcon status={s.id} size={13} /> {s.label}
          </span>
        ),
        checked: task.status === s.id && !isArchived(task, nowMillis()),
        onSelect: () => {
          if (task.status !== s.id || isArchived(task, nowMillis())) void dropTask(task, s.id, null)
        },
      }))
  const newTaskIn = (status: Status, lane: PenTab | null = null) => {
    setNewIn(status)
    setNewLane(lane)
  }
  return {
    newIn,
    setNewIn,
    newLane,
    setNewLane,
    newTaskIn,
    menu,
    setMenu,
    menuTask,
    menuSiblings,
    moveItems,
    complete,
    onMenu,
    picking,
    setPicking,
    renaming,
    setRenaming,
    deleting,
    setDeleting,
    moving,
    setMoving,
    penMenu: penMenuState,
    setPenMenu,
    newPen,
    newPenDialog,
  }
}
export type BoardMenus = ReturnType<typeof useBoardMenus>

export function CardMenu({
  menus,
  task: menuTask,
  picked,
  projectOf,
  setDropErr,
}: {
  menus: BoardMenus
  task: Task
  picked: Task[]
  projectOf: (t: Task) => Project | undefined
  setDropErr: (msg: string | null) => void
}) {
  const { menu, setMenu, moveItems, complete, setPicking, setRenaming, setMoving, setDeleting, newPen, menuSiblings } = menus
  const now = useClock(1000)
  if (!menu) return null
  const key = `${keyPrefix(menuTask, projectOf(menuTask))}-${menuTask.number}`
  const moves = [
    ...moveItems(menuTask),
    ...Object.keys(RESOLUTION_LABELS)
      .filter(Schema.is(Resolution))
      .map((r, i) => ({
        label: (
          <span className="flex items-center gap-2">
            <StatusIcon status="done" size={13} /> {RESOLUTION_LABELS[r]}
          </span>
        ),
        checked: menuTask.status === "done" && menuTask.resolution === r && !isArchived(menuTask, now),
        divider: i === 0,
        onSelect: () => void complete(menuTask, r),
      })),
  ]
  return (
    <ContextMenu
      x={menu.x}
      y={menu.y}
      title={menu.move ? `Move ${key} to` : key}
      items={[
        ...(menu.move ? moves : [{ label: "Move to", items: moves }]),
        starItem(menuTask, setDropErr, true),
        reminderMenu(menuTask, () => setPicking(menuTask), setDropErr),
        settleItem(menuTask, setDropErr),
        ...penMenu(menuTask, picked, setDropErr, newPen),
        titleItem(() => setRenaming(menuTask), true),
        ...(menuTask.kind === "task" && !taskFacts(menuTask).lasting ? [moveItem(() => setMoving(menuTask))] : []),
        ...(menuSiblings > 1 ? [{ label: `Compare all ${menuSiblings} from its prompt`, onSelect: () => openCompare(menuTask.id) }] : []),
        ...(isAssistant(menuTask) ? [] : [{ label: "Delete…", divider: true, danger: true, onSelect: () => setDeleting(menuTask) }]),
      ]}
      onClose={() => setMenu((m) => (m === menu ? null : m))}
    />
  )
}

export function PenMenu({
  at,
  menus,
  picked,
  setDropErr,
}: {
  at: { x: number; y: number }
  menus: BoardMenus
  picked: Task[]
  setDropErr: (msg: string | null) => void
}) {
  return (
    <ContextMenu
      x={at.x}
      y={at.y}
      title={`Put ${picked.length} task${picked.length === 1 ? "" : "s"} in a pen`}
      items={(picked[0] ? penItems(picked[0], picked, setDropErr, menus.newPen) : []).map((i) => {
        const select = i.onSelect
        return Object.assign(i, {
          divider: false,
          onSelect: () => {
            select?.()
            useSelection.getState().clear()
          },
        })
      })}
      onClose={() => menus.setPenMenu(null)}
    />
  )
}
