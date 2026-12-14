import { clsx } from "clsx"
import { Bell, BellRing } from "lucide-react"
import { useEffect, useId, useLayoutEffect, useRef, useState, type DragEvent, type ReactNode } from "react"
import type { HostTask as Task } from "@huntaway/client"
import { board } from "../../../state/board"
import { after } from "../../../state/timers"
import { reminderItems } from "../../task/Reminders"
import { ContextMenu, StatusIcon } from "../../ui"
import { isDue } from "../../ui/reminders"
import { TaskCard } from "../TaskCard"
import { FROM_REMINDERS, QUEUE } from "./state"
import { Cards, DropColumn, type CardsProps } from "./Views"

const EDGE = 8
const BIN_BOX = "flex min-h-0 flex-col rounded-xl border bg-panel-2 shadow-xl shadow-black/50 transition-colors"

function Bin({
  icon,
  name,
  count,
  title,
  labelled,
  hot,
  tone,
  label: labelProps,
  onLeave,
  children,
}: {
  icon: ReactNode
  name: string
  count: number
  title: string
  labelled: boolean
  hot: boolean
  tone: { hot: string; open: string }
  label: {
    onDragOver: (e: DragEvent<HTMLButtonElement>) => void
    onDrop: (e: DragEvent<HTMLButtonElement>) => void
    "data-status"?: string | undefined
    "data-bin"?: string | undefined
  }
  onLeave?: (() => void) | undefined
  children: ReactNode
}) {
  const [shown, setShown] = useState<"hover" | "pinned" | null>(null)
  const [over, setOver] = useState(false)
  const [carrying, setCarrying] = useState(false)
  const open = carrying ? over : shown !== null || over
  const root = useRef<HTMLDivElement>(null)
  const label = useRef<HTMLButtonElement>(null)
  const popover = useRef<HTMLDivElement>(null)
  const [pos, setPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null)
  const id = useId()

  useLayoutEffect(() => {
    if (!open) return undefined
    const place = () => {
      const b = label.current?.getBoundingClientRect()
      const p = popover.current?.getBoundingClientRect()
      if (!b || !p) return
      setPos({
        left: Math.max(EDGE, Math.min(b.right - p.width, window.innerWidth - p.width - EDGE)),
        top: b.bottom,
        maxHeight: window.innerHeight - b.bottom - EDGE,
      })
    }
    place()
    window.addEventListener("resize", place)
    return () => window.removeEventListener("resize", place)
  }, [open])

  useEffect(() => {
    if (shown !== "pinned") return undefined
    const onClick = (e: MouseEvent) => {
      if (!(e.target instanceof Node && root.current?.contains(e.target))) setShown(null)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return
      e.preventDefault()
      setShown(null)
    }
    document.addEventListener("click", onClick, true)
    document.addEventListener("keydown", onKey, true)
    return () => {
      document.removeEventListener("click", onClick, true)
      document.removeEventListener("keydown", onKey, true)
    }
  }, [shown])

  useEffect(() => {
    if (!over && !carrying) return undefined
    const end = () =>
      void after(0, () => {
        setOver(false)
        setCarrying(false)
        if (carrying) setShown((s) => (s === "hover" ? null : s))
      })
    window.addEventListener("drop", end, true)
    window.addEventListener("dragend", end, true)
    return () => {
      window.removeEventListener("drop", end, true)
      window.removeEventListener("dragend", end, true)
    }
  }, [over, carrying])

  return (
    <div
      ref={root}
      className="relative flex"
      onPointerEnter={(e) => e.pointerType === "mouse" && setShown((s) => s ?? "hover")}
      onPointerLeave={() => setShown((s) => (s === "hover" ? null : s))}
      onDragEnter={() => setOver(true)}
      onDragLeave={(e) => {
        if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return
        setOver(false)
        onLeave?.()
      }}
      onDragStart={() => {
        setCarrying(true)
        setOver(true)
      }}
    >
      <button
        ref={label}
        type="button"
        title={open ? undefined : title}
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label={title}
        {...labelProps}
        onClick={() => setShown(shown === "pinned" ? null : "pinned")}
        onDrop={(e) => {
          setOver(false)
          labelProps.onDrop(e)
        }}
        className={clsx(
          "inline-flex h-7 items-center gap-1.5 rounded-md border px-2 text-xs font-medium transition-colors",
          hot ? tone.hot : open ? tone.open : "border-line text-muted hover:text-fg",
        )}
      >
        {icon}
        {labelled && <span>{name}</span>}
        <span className={clsx("tabular-nums", count ? "text-fg" : "text-faint")}>{count}</span>
      </button>
      {(open || carrying) && (
        <div
          ref={popover}
          id={id}
          className={clsx("fixed z-40 flex w-[290px] flex-col pt-1.5", (!open || !pos) && "pointer-events-none invisible")}
          style={pos ?? { left: 0, top: 0 }}
        >
          {children}
        </div>
      )}
    </div>
  )
}

function BinHeader({ icon, name, count, note }: { icon: ReactNode; name: string; count: number; note: string }) {
  return (
    <div className="flex items-center gap-2 px-3 pt-3 pb-[7px]">
      {icon}
      <span className="text-[12.5px] font-medium">{name}</span>
      <span className="text-[12px] text-faint">{count}</span>
      <span className="ml-auto text-[11.5px] text-faint">{note}</span>
    </div>
  )
}

export function MergeQueue(props: CardsProps & { labelled: boolean }) {
  const { drops, stacks, labelled } = props
  const count = stacks.columnCount(QUEUE)
  const hot = stacks.overColumn(drops.dropTarget, QUEUE)
  return (
    <Bin
      icon={<StatusIcon status={QUEUE} size={13} />}
      name="Ready for merge"
      count={count}
      title={`Ready for merge: ${count} task${count === 1 ? "" : "s"} merging or waiting to merge. Drop a task here to have its agent merge it`}
      labelled={labelled}
      hot={hot}
      tone={{ hot: "border-st-merge bg-st-merge/15 text-fg ring-2 ring-st-merge/30", open: "border-st-merge/60 bg-st-merge/10 text-fg" }}
      label={{ "data-status": QUEUE, onDragOver: (e) => drops.drops.onDragOver(e, QUEUE), onDrop: (e) => drops.drops.onDrop(e, QUEUE) }}
      onLeave={drops.drops.onLeave}
    >
      <DropColumn status={QUEUE} drops={drops.drops} aria-label="The merge queue" className={clsx(BIN_BOX, hot ? "border-st-merge/60" : "border-line-strong")}>
        <BinHeader icon={<StatusIcon status={QUEUE} />} name="Ready for merge" count={count} note="top merges first" />
        <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-2 pt-px pb-3">
          <Cards {...props} status={QUEUE} />
        </div>
      </DropColumn>
    </Bin>
  )
}

export function ReminderBin({ board: tasks, drops, menus, labelled }: CardsProps & { labelled: boolean }) {
  const { reminders, reminderNow, projectOf, progressOf } = tasks
  const due = reminders.filter((t) => isDue(t, reminderNow)).length
  const [hot, setHot] = useState(false)
  const [asking, setAsking] = useState<{ x: number; y: number; task: Task } | null>(null)
  const onDragOver = (e: DragEvent) => {
    if (!e.dataTransfer.types.includes("text/task-id")) return
    e.preventDefault()
    if (!hot) setHot(true)
  }
  const onDrop = (e: DragEvent) => {
    e.preventDefault()
    setHot(false)
    const task = board.get().tasks[e.dataTransfer.getData("text/task-id")]
    if (task) setAsking({ x: e.clientX, y: e.clientY, task })
  }
  const Icon = due ? BellRing : Bell
  return (
    <>
      <Bin
        icon={<Icon size={13} className={due ? "text-amber-300" : undefined} />}
        name="Reminders"
        count={reminders.length}
        title={`Reminders: ${reminders.length} task${reminders.length === 1 ? "" : "s"}${due ? `, ${due} due` : ""}. Drop a task here to be reminded about it`}
        labelled={labelled}
        hot={hot}
        tone={{ hot: "border-amber-300 bg-amber-300/15 text-fg ring-2 ring-amber-300/30", open: "border-amber-300/60 bg-amber-300/10 text-fg" }}
        label={{ "data-bin": "reminders", onDragOver, onDrop }}
        onLeave={() => setHot(false)}
      >
        <section
          aria-label="Reminders"
          onDragOver={onDragOver}
          onDrop={onDrop}
          onDragStart={(e) => e.dataTransfer.setData(FROM_REMINDERS, "1")}
          className={clsx(BIN_BOX, hot ? "border-amber-300/60" : "border-line-strong")}
        >
          <BinHeader icon={<Icon size={14} className="text-amber-300" />} name="Reminders" count={reminders.length} note="soonest first" />
          <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-2 pt-px pb-3">
            {reminders.map((t) => (
              <TaskCard key={t.id} task={t} project={projectOf(t)} progress={progressOf(t)} onMenu={menus.onMenu} />
            ))}
            {reminders.length === 0 && (
              <div className="px-2 py-6 text-center text-[12px] text-faint">Drop a task here to be reminded about it: it leaves its column until then</div>
            )}
          </div>
        </section>
      </Bin>
      {asking && (
        <ContextMenu
          x={asking.x}
          y={asking.y}
          title="Remind me about it"
          items={reminderItems(asking.task, () => menus.setPicking(asking.task), drops.setDropErr)}
          onClose={() => setAsking(null)}
        />
      )}
    </>
  )
}
