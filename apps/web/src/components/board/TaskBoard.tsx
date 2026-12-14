import type { Effect } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { Plus, X } from "lucide-react"
import { useEffect, useMemo, type ReactNode } from "react"
import { type CallError, type HostProfile as Profile, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { useNarrow } from "../../narrow"
import { useSelection } from "../../selection"
import { useShortcutKeys } from "../../shortcuts"
import { useBoard } from "../../state/board"
import { MoveTaskModal } from "../layout/MoveTaskModal"
import { NewTaskModal } from "../layout/NewTaskModal"
import { PROJECT_KEY } from "../layout/newTask/useNewTask"
import { TitleModal } from "../layout/TitleModal"
import { ReminderModal } from "../task/Reminders"
import { DeleteTaskModal } from "../task/view/details/Modals"
import { Button, ContextMenu, IconButton } from "../ui"
import { FilterBar, FilterMenu, SearchBox, SortMenu } from "./BoardControls"
import { useConfirmDone } from "./ConfirmDone"
import { useConfirmTodos } from "./ConfirmTodos"
import { GraphView } from "./GraphView"
import { LassoPath, SelectionBar, useClearSelection, useLasso } from "./Lasso"
import { attempt, moveToPen, type PenLanes, type PenRefused } from "./penModel"
import { penItems } from "./Pens"
import { StackEditModal, StacksSwitch, stackTitle } from "./StackCard"
import { MergeQueue, ReminderBin } from "./taskBoard/Bins"
import { CardMenu, PenMenu, useBoardDrops, useBoardMenus, useBoardStacks } from "./taskBoard/interactions"
import { QUEUE, useBoardColumn, useBoardLayout, useBoardQuery, useBoardTasks } from "./taskBoard/state"
import { Kanban, KanbanLanes, ListLanes, ListView, NarrowColumns, ViewToggle, type CardsProps } from "./taskBoard/Views"

const clearPicked = (_shows: unknown): void => useSelection.getState().clear()

export function TaskBoard({
  boardKey,
  hostId,
  projects,
  group,
  profiles,
  targets,
  scratch,
  ready = true,
  notice,
  renderHeader,
  only,
  penLabels = true,
  onOpenPen,
  onCreated,
  pen,
  lanes,
  autoOpenProject = false,
}: {
  boardKey: string
  hostId?: string | undefined
  projects: ReadonlyArray<Project>
  group?: string | undefined
  profiles?: Set<string> | undefined
  targets?: Project[] | undefined
  scratch?: Profile | null | undefined
  ready?: boolean | undefined
  notice?: ReactNode | undefined
  renderHeader: (slots: { controls: ReactNode; newTask: () => void }) => ReactNode
  only?: ((t: Task) => boolean) | undefined
  penLabels?: boolean | undefined
  onOpenPen?: ((key: string) => void) | undefined
  pen?: string | undefined
  onCreated?: ((tasks: ReadonlyArray<Task>) => Effect.Effect<void, CallError<"tasks.update"> | PenRefused, AtomRegistry.AtomRegistry>) | undefined
  lanes?: PenLanes | undefined
  autoOpenProject?: boolean | undefined
}) {
  const choices = targets ?? projects
  const project = choices[0]
  const hosts = useBoard((s) => s.hosts)
  const { confirmDone, dialog: doneDialog } = useConfirmDone()
  const { confirmTodos, dialog: todosDialog } = useConfirmTodos()
  const { root, setRoot, wide, roomy, kanbanRef, onKanbanWheel } = useBoardLayout()
  const q = useBoardQuery(boardKey, kanbanRef)
  const { view, changeView, query, setQuery, search, setSearch, sort, changeSort } = q
  const narrow = useNarrow()
  const bins = view === "board" && !narrow
  const board = useBoardTasks({ hosts, hostId, projects, group, profiles, only, query, sort, snooze: bins })
  const { tasks, columns, projectOf, progressOf, shownStatuses, filtering, shown, shownTasks, total } = board
  const pickedIds = useSelection((s) => s.ids)
  const allTasks = useBoard((s) => s.tasks)
  const picked = useMemo(() => [...pickedIds].map((id) => allTasks[id]).filter((t): t is Task => t?.kind === "task"), [allTasks, pickedIds])
  const stacks = useBoardStacks({ tasks, shown, keep: board.keep, now: board.now, query, sort, kanban: view === "board" && !lanes })
  const shows = useMemo(() => ({ view, query, only, views: stacks.views }), [view, query, only, stacks.views])
  useEffect(() => clearPicked(shows), [shows])
  const lassoPath = useLasso(root)
  useClearSelection(true)
  const column = useBoardColumn({ boardKey, shownStatuses, count: stacks.columnCount, total })
  const drops = useBoardDrops({ sort, columns, shown, stacks, confirmTodos, confirmDone })
  const { dropErr, setDropErr } = drops
  const menus = useBoardMenus({ statuses: board.statuses, columns, confirmTodos, confirmDone, dropTask: drops.dropTask, setDropErr })
  const canAdd = !!project || !!scratch
  const stackMenu = stacks.menu ? stacks.byKey(stacks.menu.key) : undefined
  const editStack = stacks.editing ? stacks.byKey(stacks.editing) : undefined

  const emptyText = (status: Status) =>
    columns[status].some((t) => !stacks.inGathered(t))
      ? "No matching tasks"
      : narrow
        ? "No tasks"
        : status === "in_progress"
          ? "Drop a task here to start its agent"
          : status === "ready_for_merge"
            ? "Drop a task here to have its agent merge it"
            : "No tasks"

  const cards: CardsProps = { board, q, drops, menus, stacks, penLabels, onOpenPen, emptyText }
  const queryControls = (
    <>
      <SearchBox
        value={search}
        onChange={setSearch}
        tasks={tasks}
        keyOf={board.keyOf}
        projectName={board.projectName}
        showProject={projects.length > 1 || !!group || !!profiles}
        align={wide ? "right" : "left"}
      />
      <FilterMenu
        query={query}
        onChange={setQuery}
        statuses={board.statusOptions}
        kinds={board.kinds}
        projects={board.projectOptions}
        align={wide ? "right" : "left"}
      />
      <SortMenu sort={sort} onChange={changeSort} />
    </>
  )
  const controls = (
    <>
      {bins && <ReminderBin {...cards} labelled={roomy} />}
      {bins && shownStatuses.some((s) => s.id === QUEUE) && <MergeQueue {...cards} labelled={wide} />}
      {wide && queryControls}
      {stacks.kanban && stacks.stacks.length > 0 && <StacksSwitch gathered={stacks.views.gathered} onChange={stacks.gatherAll} labelled={roomy} />}
      <ViewToggle view={view} onChange={changeView} wide={wide} roomy={roomy} />
    </>
  )

  return (
    <div ref={setRoot} className="flex h-full min-h-0 flex-col">
      {renderHeader({ controls, newTask: () => menus.setNewIn("todo") })}
      {notice && <div className="border-b border-line bg-panel/60 px-5 py-2 text-[12.5px] text-muted narrow:px-3">{notice}</div>}
      {(filtering || !wide) && (
        <FilterBar
          query={query}
          onChange={setQuery}
          tools={!wide && queryControls}
          shown={board.shownCount}
          total={total}
          statuses={board.statusOptions}
          projects={board.projectOptions}
        />
      )}
      {dropErr && (
        <div className="flex items-center gap-2 border-b border-line bg-red-500/10 px-5 py-2 text-[12.5px] text-red-300 narrow:px-3">
          <span className="min-w-0 flex-1">{dropErr}</span>
          <IconButton className="h-6 w-6" title="Dismiss" onClick={() => setDropErr(null)}>
            <X size={14} />
          </IconButton>
        </div>
      )}
      {view === "triage" ? (
        <div className="p-8 text-muted">Triage is not yet on this server: it comes with threads.</div>
      ) : view === "graph" ? (
        <GraphView tasks={shownTasks} projectOf={projectOf} progressOf={progressOf} onMenu={menus.onMenu} />
      ) : view === "list" ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          {lanes ? <ListLanes {...cards} lanes={lanes} canAdd={canAdd} /> : <ListView {...cards} canAdd={canAdd} />}
        </div>
      ) : narrow ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <NarrowColumns {...cards} canAdd={canAdd} lanes={lanes} column={column} />
        </div>
      ) : lanes ? (
        <div ref={kanbanRef} className="kanban-scroll min-h-0 flex-1 overflow-auto">
          <KanbanLanes {...cards} lanes={lanes} canAdd={canAdd} />
        </div>
      ) : (
        <div ref={kanbanRef} onWheel={onKanbanWheel} className="kanban-scroll min-h-0 flex-1 overflow-x-auto">
          <Kanban {...cards} canAdd={canAdd} />
        </div>
      )}
      {menus.menu && menus.menuTask && <CardMenu menus={menus} task={menus.menuTask} picked={picked} projectOf={projectOf} setDropErr={setDropErr} />}
      {stackMenu && stacks.menu && (
        <ContextMenu
          x={stacks.menu.x}
          y={stacks.menu.y}
          title={`Stack: ${stackTitle(stackMenu)}`}
          items={stacks.menuItems(stackMenu, setDropErr)}
          onClose={() => stacks.setMenu((m) => (m === stacks.menu ? null : m))}
        />
      )}
      {editStack && <StackEditModal stack={editStack} onClose={() => stacks.setEditing(null)} />}
      {menus.picking && <ReminderModal task={menus.picking} onClose={() => menus.setPicking(null)} />}
      {menus.renaming && <TitleModal task={menus.renaming} onClose={() => menus.setRenaming(null)} />}
      {menus.deleting && <DeleteTaskModal task={menus.deleting} mode="board" onClose={() => menus.setDeleting(null)} />}
      {menus.moving && <MoveTaskModal task={menus.moving} onClose={() => menus.setMoving(null)} />}
      {doneDialog}
      {todosDialog}
      {menus.newPenDialog}
      {menus.penMenu && picked.length > 0 && <PenMenu at={menus.penMenu} menus={menus} picked={picked} setDropErr={setDropErr} />}
      <LassoPath path={lassoPath} />
      <SelectionBar
        count={picked.length}
        onClear={() => useSelection.getState().clear()}
        onPen={picked.some((t) => penItems(t, picked, setDropErr, menus.newPen).length) ? (e) => menus.setPenMenu({ x: e.clientX, y: e.clientY }) : undefined}
      />
      {menus.newIn && canAdd && ready && (
        <NewTaskModal
          project={(choices.length > 1 && choices.find((p) => p.id === localStorage.getItem(PROJECT_KEY))) || project}
          projects={choices.length > 1 || group || scratch ? choices : undefined}
          group={group}
          scratch={scratch}
          pen={menus.newLane?.name ?? pen}
          status={menus.newIn}
          autoOpenProject={autoOpenProject}
          onClose={() => {
            menus.setNewIn(null)
            menus.setNewLane(null)
          }}
          onCreated={(made) => {
            if (onCreated) attempt(onCreated(made), setDropErr)
            if (menus.newLane) attempt(moveToPen(made, menus.newLane.name), setDropErr)
          }}
        />
      )}
    </div>
  )
}

export function NewTaskButton({ onClick }: { onClick: () => void }) {
  const keys = useShortcutKeys()
  return (
    <Button
      size="sm"
      variant="primary"
      onClick={onClick}
      aria-label="New task"
      title={`New task (${keys["task.new"]})`}
      className="narrow:h-9 narrow:w-9 narrow:px-0"
    >
      <Plus size={14} /> <span className="narrow:hidden">New task</span>
    </Button>
  )
}
