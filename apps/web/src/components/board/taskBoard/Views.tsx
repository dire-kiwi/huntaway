import { clsx } from "clsx"
import { Archive, ChevronLeft, ChevronRight, Fence, Plus } from "lucide-react"
import type { ComponentProps } from "react"
import { PEN_COLORS } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { IconButton, STATUS_COLOR, StatusIcon } from "../../ui"
import { showsStatus } from "../boardQuery"
import { inTab, type PenLanes, type PenTab } from "../penModel"
import { CardPenLabel } from "../Pens"
import { StackCard, StackTab } from "../StackCard"
import type { ColumnEntry } from "../stacks"
import { TaskCard, TaskRow } from "../TaskCard"
import type { BoardDrops, BoardMenus, BoardStacks, Drops } from "./interactions"
import { asStrip, CAN_ADD, QUEUE, stripAction, VIEWS, type BoardColumn, type BoardQueryState, type BoardTasks, type BoardView } from "./state"

export type CardsProps = {
  board: BoardTasks
  q: BoardQueryState
  drops: BoardDrops
  menus: BoardMenus
  stacks: BoardStacks
  penLabels: boolean
  onOpenPen?: ((key: string) => void) | undefined
  emptyText: (status: Status) => string
}

export function DropColumn({
  status,
  drops,
  ...props
}: { status: Status; drops: Drops } & Omit<ComponentProps<"section">, "onDragOver" | "onDragLeave" | "onDrop">) {
  return (
    <section
      {...props}
      data-status={status}
      onDragOver={(e) => drops.onDragOver(e, status)}
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) drops.onLeave()
      }}
      onDrop={(e) => drops.onDrop(e, status)}
    />
  )
}

export function DropLine({ status, className = "mb-2 h-0.5 rounded-full" }: { status: Status; className?: string | undefined }) {
  return <div className={className} style={{ background: STATUS_COLOR[status] }} />
}

export function ViewToggle({ view, onChange, wide, roomy }: { view: BoardView; onChange: (v: BoardView) => void; wide: boolean; roomy: boolean }) {
  const labelled = (id: BoardView) => roomy || (wide && view === id)
  return (
    <div className="mr-1 flex items-center rounded-md border border-line p-0.5">
      {VIEWS.map(({ id, label, icon: Icon, title }) => (
        <button
          key={id}
          title={title}
          aria-label={`${label} view`}
          aria-pressed={view === id}
          onClick={() => onChange(id)}
          className={clsx(
            "inline-flex h-6 items-center gap-1 rounded text-xs font-medium transition-colors narrow:h-8",
            labelled(id) ? "px-2" : "px-1.5",
            view === id ? "bg-raised text-fg" : "text-muted hover:text-fg",
          )}
        >
          <Icon size={13} /> {labelled(id) && <span className="narrow:hidden">{label}</span>}
        </button>
      ))}
    </div>
  )
}

export function Cards({
  status,
  lane,
  board,
  q,
  drops,
  menus,
  stacks,
  penLabels,
  onOpenPen,
  emptyText,
}: CardsProps & { status: Status; lane?: PenTab | undefined }) {
  const { shown, shownArchived, projectOf, progressOf } = board
  const { dropTarget } = drops
  const { dragStack, spreadOf } = stacks
  const list: ColumnEntry[] = lane
    ? shown[status].filter((t) => inTab(lane, t)).map((task) => ({ task }))
    : stacks.kanban
      ? stacks.entries[status]
      : shown[status].map((task) => ({ task }))
  const here = dropTarget?.status === status && dropTarget.lane === lane?.key
  const stackDrop = dragStack && dropTarget?.status === status && !lane
  const check = stackDrop ? stacks.checkOf(dragStack) : null
  return (
    <>
      {stackDrop && (status !== "ready_for_merge" || !check?.ok) && (
        <div role="status" className="rounded-md border border-dashed border-st-attention/40 px-2 py-1.5 text-[12px] leading-snug text-amber-200/90">
          {status !== "ready_for_merge"
            ? "A gathered stack only moves to Ready for merge, which merges it. Spread it to move one of its levels."
            : `The stack can't merge yet. ${check?.reason ?? ""}`}
        </div>
      )}
      {list.map(({ task: t, stack, ...more }) => {
        const spread = spreadOf.get(t.id)
        return (
          <div key={stack ? stack.key : t.id}>
            {here && dropTarget.before === t.id && <DropLine status={status} />}
            {stack ? (
              <StackCard
                stack={stack}
                hidden={"hidden" in more ? more.hidden : 0}
                project={projectOf(stack.bottom)}
                check={stacks.checkOf(stack)}
                meta={stacks.hasMeta(stack)}
                anchor={t.id}
                onSpread={() => stacks.spread(stack, false)}
                onThread={() => stacks.openThread(stack, drops.setDropErr)}
                onMenu={stacks.onMenu}
                onDragStart={stacks.setDragStack}
                onDragEnd={() => {
                  stacks.setDragStack(null)
                  drops.setDropTarget(null)
                }}
              />
            ) : (
              <>
                {penLabels && <CardPenLabel task={t} onOpen={onOpenPen} />}
                {spread ? (
                  <div className="relative pt-[10px]">
                    <StackTab stack={spread} task={t} onGather={() => stacks.spread(spread, true)} />
                    <TaskCard task={t} project={projectOf(t)} progress={progressOf(t)} onMenu={menus.onMenu} />
                  </div>
                ) : (
                  <TaskCard task={t} project={projectOf(t)} progress={progressOf(t)} onMenu={menus.onMenu} />
                )}
              </>
            )}
          </div>
        )
      })}
      {q.sort === "manual" && here && dropTarget.before === null && !dragStack && <DropLine status={status} />}
      {list.length === 0 && !lane && <div className="px-2 py-6 text-center text-[12px] text-faint">{emptyText(status)}</div>}
      {status === "done" && !lane && shownArchived.length > 0 && (
        <button
          onClick={q.showArchived}
          title="Tasks done for two days or more are in the list view"
          className="flex w-full items-center justify-center gap-1.5 rounded-md py-1.5 text-[12px] text-faint transition-colors hover:bg-raised/40 hover:text-fg"
        >
          <Archive size={12} /> {shownArchived.length} archived
        </button>
      )}
    </>
  )
}

function ColumnHeaderRow({
  status,
  count,
  canAdd,
  onAdd,
  toggleBacklog,
  className,
}: {
  status: { id: Status; label: string }
  count: number
  canAdd: boolean
  onAdd: () => void
  toggleBacklog: () => void
  className: string
}) {
  return (
    <div className={className}>
      <StatusIcon status={status.id} />
      <span className="text-[12.5px] font-medium">{status.label}</span>
      <span className="text-[12px] text-faint">{count}</span>
      <div className="ml-auto flex items-center gap-0.5">
        {canAdd && CAN_ADD.has(status.id) && (
          <IconButton className="h-6 w-6" title={`New task in ${status.label}`} onClick={onAdd}>
            <Plus size={14} />
          </IconButton>
        )}
        {status.id === "backlog" && (
          <IconButton className="h-6 w-6" title="Collapse the backlog" onClick={toggleBacklog}>
            <ChevronLeft size={14} />
          </IconButton>
        )}
      </div>
    </div>
  )
}

function ColumnStrip({ status, count, action }: { status: { id: Status; label: string }; count: number; action: ReturnType<typeof stripAction> }) {
  const Icon = action.adds ? Plus : ChevronRight
  const inside = (
    <>
      {action.onClick && <Icon size={14} className="text-faint" />}
      <StatusIcon status={status.id} />
      <span className="text-[12px] text-faint">{count}</span>
      <span className="text-[12.5px] font-medium [writing-mode:vertical-rl]">{status.label}</span>
    </>
  )
  const cls = "flex h-full w-full flex-col items-center gap-2 rounded-xl pt-3 text-muted transition-colors"
  return action.onClick ? (
    <button title={action.title} onClick={action.onClick} className={clsx(cls, "hover:bg-raised/40 hover:text-fg")}>
      {inside}
    </button>
  ) : (
    <div title={action.title} className={cls}>
      {inside}
    </div>
  )
}

type LanesProps = CardsProps & { lanes: PenLanes; canAdd: boolean }

function LaneHeader({ lane, count, className, lanes, drops, menus, canAdd }: LanesProps & { lane: PenTab; count: number; className?: string | undefined }) {
  const open = !lanes.collapsed.has(lane.key)
  return (
    <div
      data-pen-lane={lane.name}
      {...drops.penDrop(lane)}
      className={clsx("flex items-center gap-1 rounded-md pr-1 transition-colors", drops.overLane === lane.key && "bg-accent/15", className)}
    >
      <button
        aria-expanded={open}
        onClick={() => lanes.onToggle(lane.key)}
        title={open ? `Collapse the ${lane.name} pen's row` : `Show the ${lane.name} pen's tasks`}
        className="flex min-w-0 items-center gap-2 rounded-md py-0.5 pr-1 text-left"
      >
        <ChevronRight size={14} className={clsx("shrink-0 text-faint transition-transform", open && "rotate-90")} />
        <Fence size={13} className="shrink-0" style={{ color: PEN_COLORS[lane.color].base }} />
        <h2 className="truncate text-[13px] font-medium">{lane.name}</h2>
        <span className="text-[12px] text-faint">{count}</span>
      </button>
      {canAdd && (
        <IconButton className="h-6 w-6" title={`New task in the ${lane.name} pen`} onClick={() => menus.newTaskIn("todo", lane)}>
          <Plus size={14} />
        </IconButton>
      )}
    </div>
  )
}

const NoLanes = ({ lanes }: { lanes: PenLanes }) =>
  !lanes.tabs.length ? <div className="px-4 py-12 text-center text-[12.5px] text-faint">{lanes.empty}</div> : null

export function Kanban(props: CardsProps & { canAdd: boolean }) {
  const { board, q, drops, menus, stacks, canAdd } = props
  const shownStatuses = board.shownStatuses.filter((s) => s.id !== QUEUE)
  return (
    <div className="flex h-full w-max min-w-full gap-3 p-4">
      {shownStatuses.map((s) => {
        const n = stacks.columnCount(s.id)
        const over = stacks.overColumn(drops.dropTarget, s.id) ? "border-accent/40 bg-accent/[0.03]" : "border-line/70"
        return asStrip(s.id, n, q.backlogOpen) ? (
          <DropColumn
            key={s.id}
            status={s.id}
            drops={drops.drops}
            className={clsx("flex h-full w-10 min-w-10 shrink-0 flex-col rounded-xl border bg-panel/50 transition-colors", over)}
          >
            <ColumnStrip status={s} count={n} action={stripAction(s, n, canAdd, q.toggleBacklog, menus.newTaskIn)} />
          </DropColumn>
        ) : (
          <DropColumn
            key={s.id}
            status={s.id}
            drops={drops.drops}
            className={clsx("flex h-full w-[240px] min-w-[240px] flex-1 flex-col rounded-xl border bg-panel/50 transition-colors", over)}
          >
            <ColumnHeaderRow
              status={s}
              count={n}
              canAdd={canAdd}
              onAdd={() => menus.setNewIn(s.id)}
              toggleBacklog={q.toggleBacklog}
              className="flex items-center gap-2 px-3 pt-3 pb-[7px]"
            />
            <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-2 pt-px pb-3">
              <Cards {...props} status={s.id} />
            </div>
          </DropColumn>
        )
      })}
    </div>
  )
}

export function NarrowColumns(props: CardsProps & { canAdd: boolean; lanes?: PenLanes | undefined; column: BoardColumn }) {
  const { board, drops, menus, canAdd, lanes, column } = props
  const { shownStatuses, shown } = board
  const { shownColumn, pickColumn, columnsRef, columnTabsRef, onColumnsScroll, onColumnsScrollEnd } = column
  return (
    <>
      <div
        ref={columnTabsRef}
        role="tablist"
        aria-label="Columns"
        className="flex shrink-0 gap-1.5 overflow-x-auto border-b border-line px-3 py-2 [scrollbar-width:none]"
      >
        {shownStatuses.map((s) => (
          <button
            key={s.id}
            role="tab"
            aria-selected={s.id === shownColumn}
            onClick={() => pickColumn(s.id)}
            className={clsx(
              "flex h-9 shrink-0 items-center gap-1.5 rounded-full border px-3 text-[12.5px] transition-colors",
              s.id === shownColumn ? "border-accent/50 bg-accent/10 text-fg" : "border-line text-muted",
            )}
          >
            <StatusIcon status={s.id} size={13} />
            {s.label}
            <span className="text-faint">{props.stacks.columnCount(s.id)}</span>
          </button>
        ))}
      </div>
      <div
        ref={columnsRef}
        onScroll={onColumnsScroll}
        onScrollEnd={onColumnsScrollEnd}
        className="flex min-h-0 flex-1 snap-x snap-mandatory overflow-x-auto overscroll-x-contain [scrollbar-width:none]"
      >
        {shownStatuses.map((s) => {
          const add = canAdd && CAN_ADD.has(s.id) && (
            <button
              onClick={() => menus.newTaskIn(s.id)}
              className="flex h-10 w-full items-center justify-center gap-1.5 rounded-lg border border-dashed border-line text-[12.5px] text-muted hover:text-fg"
            >
              <Plus size={14} /> New task in {s.label}
            </button>
          )
          const panel = "h-full w-full shrink-0 snap-start snap-always overflow-y-auto px-3 pt-3 pb-6"
          return lanes ? (
            <div key={s.id} role="tabpanel" aria-label={s.label} inert={s.id !== shownColumn} className={clsx(panel, "space-y-4")}>
              <NoLanes lanes={lanes} />
              {lanes.tabs.map((lane) => (
                <DropColumn key={lane.key} status={s.id} drops={drops.laneDrops(lane)} aria-label={`The ${lane.name} pen`} className="space-y-2">
                  <LaneHeader {...props} lanes={lanes} lane={lane} count={shown[s.id].filter((t) => inTab(lane, t)).length} className="w-fit" />
                  {!lanes.collapsed.has(lane.key) && <Cards {...props} status={s.id} lane={lane} />}
                </DropColumn>
              ))}
              {add}
            </div>
          ) : (
            <DropColumn
              key={s.id}
              status={s.id}
              drops={drops.drops}
              role="tabpanel"
              aria-label={s.label}
              inert={s.id !== shownColumn}
              className={clsx(panel, "space-y-2")}
            >
              <Cards {...props} status={s.id} />
              {add}
            </DropColumn>
          )
        })}
      </div>
    </>
  )
}

export function ListLanes(props: LanesProps) {
  const { lanes, board, drops, menus } = props
  return (
    <div className="space-y-5 p-6 narrow:p-3">
      <NoLanes lanes={lanes} />
      {lanes.tabs.map((lane) => {
        const items = board.shownTasks.filter((t) => inTab(lane, t))
        const over = drops.overLane === lane.key
        return (
          <section key={lane.key} {...drops.penDrop(lane)} aria-label={`The ${lane.name} pen`}>
            <LaneHeader {...props} lane={lane} count={items.length} className="mb-2 w-fit" />
            {!lanes.collapsed.has(lane.key) &&
              (items.length === 0 ? (
                <div
                  className={clsx(
                    "rounded-lg border border-dashed px-4 py-4 text-center text-[12.5px] text-faint transition-colors",
                    over ? "border-accent/40 bg-accent/[0.03]" : "border-line",
                  )}
                >
                  No tasks: drop one here to put it in the pen
                </div>
              ) : (
                <div className={clsx("overflow-hidden rounded-lg border transition-colors", over ? "border-accent/40" : "border-line")}>
                  {items.map((t, i) => (
                    <div key={t.id} className={clsx(i > 0 && "border-t border-line")}>
                      <TaskRow task={t} project={board.projectOf(t)} progress={board.progressOf(t)} onMenu={menus.onMenu} />
                    </div>
                  ))}
                </div>
              ))}
          </section>
        )
      })}
    </div>
  )
}

export function KanbanLanes(props: LanesProps) {
  const { lanes, board, q, drops, menus, canAdd } = props
  const { shown } = board
  const shownStatuses = board.shownStatuses.filter((s) => s.id !== QUEUE)
  const laneCount = (lane: PenTab) => shownStatuses.reduce((n, s) => n + shown[s.id].filter((t) => inTab(lane, t)).length, 0)
  const strip = (status: Status) => asStrip(status, shown[status].length, q.backlogOpen)
  return (
    <div className="w-max min-w-full px-4 pb-4">
      <div className="sticky top-0 z-10 flex gap-3 bg-bg pt-4 pb-1">
        {shownStatuses.map((s) => {
          const action = stripAction(s, shown[s.id].length, canAdd, q.toggleBacklog, menus.newTaskIn)
          const stripCls =
            "flex h-9 w-10 min-w-10 shrink-0 items-center justify-center rounded-xl border border-line/70 bg-panel/50 text-muted transition-colors"
          return strip(s.id) ? (
            action.onClick ? (
              <button key={s.id} title={action.title} onClick={action.onClick} className={clsx(stripCls, "hover:bg-raised/40 hover:text-fg")}>
                <StatusIcon status={s.id} />
              </button>
            ) : (
              <div key={s.id} title={action.title} className={stripCls}>
                <StatusIcon status={s.id} />
              </div>
            )
          ) : (
            <ColumnHeaderRow
              key={s.id}
              status={s}
              count={shown[s.id].length}
              canAdd={canAdd}
              onAdd={() => menus.newTaskIn(s.id)}
              toggleBacklog={q.toggleBacklog}
              className="flex h-9 w-[240px] min-w-[240px] flex-1 items-center gap-2 rounded-xl border border-line/70 bg-panel/50 px-3"
            />
          )
        })}
      </div>
      <NoLanes lanes={lanes} />
      {lanes.tabs.map((lane) => (
        <section key={lane.key} className="mt-3" aria-label={`The ${lane.name} pen`}>
          <LaneHeader {...props} lane={lane} count={laneCount(lane)} className="sticky left-4 w-fit" />
          {!lanes.collapsed.has(lane.key) && (
            <div className="mt-1.5 flex gap-3">
              {shownStatuses.map((s) => {
                const here = drops.dropTarget?.status === s.id && drops.dropTarget.lane === lane.key
                const over = here ? "border-accent/40 bg-accent/[0.03]" : "border-line/70"
                return strip(s.id) ? (
                  <DropColumn
                    key={s.id}
                    status={s.id}
                    drops={drops.laneDrops(lane)}
                    title={`In ${s.label}: ${shown[s.id].filter((t) => inTab(lane, t)).length}`}
                    className={clsx(
                      "flex w-10 min-w-10 shrink-0 justify-center rounded-xl border bg-panel/50 pt-2 text-[12px] text-faint transition-colors",
                      over,
                    )}
                  >
                    {shown[s.id].filter((t) => inTab(lane, t)).length}
                  </DropColumn>
                ) : (
                  <DropColumn
                    key={s.id}
                    status={s.id}
                    drops={drops.laneDrops(lane)}
                    className={clsx("min-h-14 w-[240px] min-w-[240px] flex-1 space-y-2 rounded-xl border bg-panel/50 p-2 transition-colors", over)}
                  >
                    <Cards {...props} status={s.id} lane={lane} />
                  </DropColumn>
                )
              })}
            </div>
          )}
        </section>
      ))}
    </div>
  )
}

export function ListView({ board, q, drops: d, menus, canAdd, emptyText }: CardsProps & { canAdd: boolean }) {
  const { shownStatuses, shown, shownArchived, archived, projectOf, progressOf } = board
  const { query, sort, collapsed, toggleCollapsed, backlogOpen, toggleBacklog, archivedOpen, toggleArchived } = q
  return (
    <div className="space-y-5 p-6 narrow:p-3">
      {shownStatuses.map((s) => {
        const items = shown[s.id]
        const open = s.id === "backlog" ? backlogOpen : !collapsed.has(s.id)
        const over = d.dropTarget?.status === s.id
        return (
          <DropColumn key={s.id} status={s.id} drops={d.drops}>
            <div className="mb-2 flex items-center gap-2">
              <button
                onClick={() => (s.id === "backlog" ? toggleBacklog() : toggleCollapsed(s.id))}
                className={clsx("flex items-center gap-2 rounded-md text-left", !open && over && "ring-1 ring-accent/40 ring-offset-4 ring-offset-bg")}
              >
                <ChevronRight size={14} className={clsx("text-faint transition-transform", open && "rotate-90")} />
                <StatusIcon status={s.id} />
                <h2 className="text-[13px] font-medium">{s.label}</h2>
                <span className="text-[12px] text-faint">{items.length}</span>
              </button>
              {canAdd && CAN_ADD.has(s.id) && (
                <IconButton className="ml-auto h-6 w-6" title={`New task in ${s.label}`} onClick={() => menus.setNewIn(s.id)}>
                  <Plus size={14} />
                </IconButton>
              )}
            </div>
            {open &&
              (items.length === 0 ? (
                <div
                  className={clsx(
                    "rounded-lg border border-dashed px-4 py-4 text-center text-[12.5px] text-faint transition-colors",
                    over ? "border-accent/40 bg-accent/[0.03]" : "border-line",
                  )}
                >
                  {emptyText(s.id)}
                </div>
              ) : (
                <div className={clsx("overflow-hidden rounded-lg border transition-colors", over ? "border-accent/40" : "border-line")}>
                  {items.map((t, i) => (
                    <div key={t.id} className={clsx(i > 0 && "border-t border-line")}>
                      {over && d.dropTarget?.before === t.id && <DropLine status={s.id} className="h-0.5" />}
                      <TaskRow task={t} project={projectOf(t)} progress={progressOf(t)} onMenu={menus.onMenu} />
                    </div>
                  ))}
                  {sort === "manual" && over && d.dropTarget?.before === null && <DropLine status={s.id} className="h-0.5" />}
                </div>
              ))}
          </DropColumn>
        )
      })}
      {showsStatus(query, "done") && (
        <section id="archived-tasks" className="scroll-mt-6">
          <div className="mb-2 flex items-center gap-2">
            <button onClick={() => toggleArchived()} className="flex items-center gap-2 rounded-md text-left" title="Tasks done for two days or more">
              <ChevronRight size={14} className={clsx("text-faint transition-transform", archivedOpen && "rotate-90")} />
              <Archive size={14} className="text-faint" />
              <h2 className="text-[13px] font-medium">Archived</h2>
              <span className="text-[12px] text-faint">{shownArchived.length}</span>
            </button>
          </div>
          {archivedOpen &&
            (shownArchived.length === 0 ? (
              <div className="rounded-lg border border-dashed border-line px-4 py-4 text-center text-[12.5px] text-faint">
                {archived.length ? "No matching tasks" : "Tasks done for two days move here"}
              </div>
            ) : (
              <div className="overflow-hidden rounded-lg border border-line">
                {shownArchived.map((t, i) => (
                  <div key={t.id} className={clsx(i > 0 && "border-t border-line")}>
                    <TaskRow task={t} project={projectOf(t)} progress={progressOf(t)} onMenu={menus.onMenu} />
                  </div>
                ))}
              </div>
            ))}
        </section>
      )}
    </div>
  )
}
