import { useAtom, useAtomValue } from "@effect/atom-react"
import { hostHas, isSettled, keyPrefix, mutate, STATUSES, type HostProject as Project, type HostTask as Task } from "@huntaway/client"
import { Capability, Resolution, type Status } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Effect, Schema } from "effect"
import {
  Archive,
  ArrowDownWideNarrow,
  Bell,
  Bot,
  ChartColumn,
  CheckCircle2,
  ChevronRight,
  CircleHelp,
  Clock,
  Inbox,
  ListTodo,
  Plus,
  Search,
  Settings,
  Star,
  X,
} from "lucide-react"
import { useCallback, useMemo, useState, type MouseEvent, type ReactNode } from "react"
import { useDrawer } from "../../../narrow"
import { type Route } from "../../../router"
import { PROJECT_SEARCH_CHORD, useShortcutKeys } from "../../../shortcuts"
import { deletedTasksAtom, useBoard } from "../../../state/board"
import { exitError, runExit } from "../../../state/mutation"
import { inboxOpenSectionsAtom, inboxProjectAtom, inboxSortAtom, type LayoutMode } from "../../../state/prefs"
import { navigate, openCompare, usePanel } from "../../../state/route"
import { moveTaskEffect, scratchHost, shouldStartOnMove } from "../../boardHelpers"
import { ProfileAvatar } from "../../board/Board"
import { useConfirmDone } from "../../board/ConfirmDone"
import { useConfirmTodos } from "../../board/ConfirmTodos"
import { NewProjectModal } from "../../settings/NewProjectModal"
import { ReloadButton, UpdateButton } from "../../settings/Server"
import { UsagePanel } from "../../settings/Usage"
import { ReminderModal, reminderMenu, saveMarks, settleItem, starItem, useReminderClock } from "../../task/Reminders"
import { DeleteTaskModal } from "../../task/view/details/Modals"
import { taskFacts } from "../../task/view/details/taskFacts"
import { Button, ContextMenu, errorText, IconButton, RESOLUTION_LABELS, Select, StatusIcon, type MenuItem } from "../../ui"
import { MoveTaskModal, moveItem } from "../MoveTaskModal"
import { NewTaskModal } from "../NewTaskModal"
import { PROJECT_KEY } from "../newTask/draft"
import { TitleModal, titleItem } from "../TitleModal"
import { WindowControlsSpace } from "../WindowControls"
import { AssistantEntry } from "./AssistantEntry"
import { LayoutModeToggle } from "./LayoutModeToggle"
import { NavItem } from "./NavItem"
import { LearnEntry, PluginEntries } from "./PluginEntries"
import { ThreadInboxItem } from "./ThreadInboxItem"
import { inboxCountsByProfile, nextInboxTaskId, NO_PROJECT_FILTER, partitionInbox, profileInboxTasks } from "./inboxModel"
import type { ProfileOf } from "./useProfileOf"

const SETTLED_PAGE_SIZE = 25

function InboxSectionHeading({
  label,
  count,
  open,
  icon,
  onToggle,
  right,
}: {
  label: string
  count: number
  open: boolean
  icon?: ReactNode | undefined
  onToggle: () => void
  right?: ReactNode | undefined
}) {
  return (
    <div className="flex h-7 items-center gap-1 px-1">
      <button
        type="button"
        onClick={onToggle}
        aria-expanded={open}
        className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-[11px] font-semibold tracking-wide text-faint uppercase hover:text-muted"
      >
        <ChevronRight size={12} className={clsx("shrink-0 transition-transform", open && "rotate-90")} />
        {icon}
        <span className="truncate">{label}</span>
        <span className="font-mono text-[10.5px] font-normal text-faint/80 tabular-nums">{count}</span>
      </button>
      {right}
    </div>
  )
}

export function ThreadSidebar({
  route,
  drawer,
  names,
  active,
  switchTo,
  profileOf,
  mode,
  onSwitchMode,
  onOpenProjectSearch,
}: {
  route: Route
  drawer?: boolean | undefined
  names: string[]
  active: string | undefined
  switchTo: (name: string) => void
  profileOf: ProfileOf
  mode: LayoutMode
  onSwitchMode: (next: LayoutMode) => void
  onOpenProjectSearch: () => void
}) {
  const keys = useShortcutKeys()
  const profiles = useBoard((s) => s.profiles)
  const hosts = useBoard((s) => s.hosts)
  const projects = useBoard((s) => s.projects)
  const hostSettings = useBoard((s) => s.hostSettings)
  const tasks = useBoard((s) => s.tasks)
  const connected = useBoard((s) => s.connected)
  const panelTask = usePanel()?.taskId

  const [sort, setSort] = useAtom(inboxSortAtom)
  const [openSections, setOpenSections] = useAtom(inboxOpenSectionsAtom)
  const [projectFilter, setProjectFilter] = useAtom(inboxProjectAtom(active ?? ""))
  const [search, setSearch] = useState("")
  const [settledLimit, setSettledLimit] = useState(SETTLED_PAGE_SIZE)
  const [seenProfile, setSeenProfile] = useState(active)
  if (seenProfile !== active) {
    setSeenProfile(active)
    setSearch("")
    setSettledLimit(SETTLED_PAGE_SIZE)
  }
  const [addingTask, setAddingTask] = useState(false)
  const [addingProject, setAddingProject] = useState(false)
  const [err, setErr] = useState<string | null>(null)
  const [menu, setMenu] = useState<{ x: number; y: number; task: Task } | null>(null)
  const [picking, setPicking] = useState<Task | null>(null)
  const [renaming, setRenaming] = useState<Task | null>(null)
  const [moving, setMoving] = useState<Task | null>(null)
  const [deleting, setDeleting] = useState<Task | null>(null)

  const { confirmDone, dialog: doneDialog } = useConfirmDone()
  const { confirmTodos, dialog: todosDialog } = useConfirmTodos()

  const profileIds = useMemo(() => new Set(active ? profiles.filter((p) => p.name === active).map((p) => `${p.host_id}:${p.id}`) : []), [profiles, active])

  const profileProjects = useMemo(() => projects.filter((p) => profileIds.has(`${p.host_id}:${p.profile_id}`)), [projects, profileIds])

  const targets = useMemo(() => profileProjects.filter((p) => hosts.some((h) => h.id === p.host_id && h.connected)), [profileProjects, hosts])

  const scratch = useMemo(() => (active ? scratchHost(active, { profiles, hosts, hostSettings }) : null), [active, profiles, hosts, hostSettings])

  const projectByKey = useMemo(() => {
    const map = new Map<string, Project>()
    for (const p of projects) map.set(`${p.host_id}:${p.id}`, p)
    return map
  }, [projects])

  const projectOf = useCallback((t: Task): Project | undefined => (t.project_id ? projectByKey.get(`${t.host_id}:${t.project_id}`) : undefined), [projectByKey])

  const deletedTasks = useAtomValue(deletedTasksAtom)
  const allTasks = useMemo(() => Object.values(tasks).filter((t) => !deletedTasks.includes(t.id)), [tasks, deletedTasks])
  const scopedTasks = useMemo(() => profileInboxTasks(allTasks, profileIds), [allTasks, profileIds])
  const now = useReminderClock(allTasks)
  const profileCounts = useMemo(() => inboxCountsByProfile(allTasks, profileOf, now), [allTasks, profileOf, now])

  // Validate stored project filter against the current profile's projects.
  const validFilter =
    projectFilter === null ||
    projectFilter === NO_PROJECT_FILTER ||
    profileProjects.some((p) => `${p.host_id}:${p.id}` === projectFilter || p.id === projectFilter)
      ? projectFilter
      : null

  // HE-163: the project picked in the filter, whose own assistant opens beside it (on a host that has project assistants).
  const pickedProject = profileProjects.find((p) => `${p.host_id}:${p.id}` === validFilter || p.id === validFilter)
  const pickedHost = useBoard((s) => s.hosts.find((h) => h.id === pickedProject?.host_id))
  const assistantFor = pickedProject && hostHas(pickedHost, Capability.projectAssistants) ? pickedProject : undefined

  const buckets = useMemo(
    () => partitionInbox(scopedTasks, { now, sort, projectFilter: validFilter, search, projectOf }),
    [scopedTasks, now, sort, validFilter, search, projectOf],
  )

  // Unfiltered active count for the mode switcher badge.
  const unfilteredBuckets = useMemo(
    () => (validFilter === null && search.trim() === "" ? buckets : partitionInbox(scopedTasks, { now, sort, projectFilter: null, search: "", projectOf })),
    [buckets, scopedTasks, now, sort, validFilter, search, projectOf],
  )

  const attentionCount = useMemo(() => unfilteredBuckets.active.filter((t) => t.status === "needs_attention").length, [unfilteredBuckets.active])

  // Per-project active counts for the filter dropdown.
  const countsByProject = useMemo(() => {
    const map = new Map<string, number>()
    let noProject = 0
    for (const t of unfilteredBuckets.active) {
      if (t.project_id === null) noProject++
      else {
        const k = `${t.host_id}:${t.project_id}`
        map.set(k, (map.get(k) ?? 0) + 1)
      }
    }
    return { map, noProject }
  }, [unfilteredBuckets.active])

  const openId = route.name === "task" ? route.taskId : panelTask
  const openSet = useMemo(() => new Set(openSections), [openSections])
  const isSearching = search.trim() !== ""
  const isSectionOpen = (id: string) => isSearching || openSet.has(id)
  const toggleSection = (id: string) =>
    setOpenSections((prev) => {
      const next = new Set(prev)
      if (!next.delete(id)) next.add(id)
      return [...next]
    })

  const selectTask = useCallback((task: Task) => {
    navigate({ name: "task", taskId: task.id })
  }, [])

  const toggleSettle = useCallback(
    (task: Task) => {
      setErr(null)
      const nextSettled = !isSettled(task)
      if (nextSettled && openId === task.id) {
        const nextId = nextInboxTaskId(buckets.active, task.id)
        if (nextId !== null) navigate({ name: "task", taskId: nextId })
        else if (active !== undefined) navigate({ name: "profile", profile: active })
      }
      void saveMarks(task, { settled: nextSettled }).catch((e: unknown) => setErr(errorText(e)))
    },
    [openId, buckets.active, active],
  )

  const toggleStar = useCallback((task: Task) => {
    setErr(null)
    void saveMarks(task, { starred: !task.starred }).catch((e: unknown) => setErr(errorText(e)))
  }, [])

  const openSnooze = useCallback((task: Task) => {
    setErr(null)
    setPicking(task)
  }, [])

  const openContextMenu = useCallback((e: MouseEvent, task: Task) => {
    e.preventDefault()
    setErr(null)
    setMenu({ x: e.clientX, y: e.clientY, task })
  }, [])

  const moveStatus = (task: Task, status: Status, resolution?: Resolution) => {
    if (task.status === status && (status !== "done" || task.resolution === resolution)) return
    const move = Effect.gen(function* () {
      const anyway = yield* Effect.promise(() => confirmTodos(task, status))
      if (!anyway) return
      if (status === "done" && !(yield* Effect.promise(() => confirmDone(task, resolution)))) return
      setErr(null)
      const patch = {
        status,
        ...(resolution ? { resolution } : {}),
        ...anyway,
      }
      yield* moveTaskEffect(task, patch)
      if (shouldStartOnMove(task, status)) yield* mutate("tasks.send", task.host_id, { id: task.id, text: "" })
    })
    void runExit(move).then((exit) => {
      const msg = exitError(exit)
      if (msg !== null) setErr(msg)
    })
  }

  const menuTask = menu ? (tasks[menu.task.id] ?? menu.task) : null
  const menuItems: MenuItem[] = !menuTask
    ? []
    : (() => {
        const proj = projectOf(menuTask)
        const moves: MenuItem[] = [
          ...STATUSES.filter((s) => s.id !== "done").map((s) => ({
            label: (
              <span className="flex items-center gap-2">
                <StatusIcon status={s.id} size={13} /> {s.label}
              </span>
            ),
            checked: menuTask.status === s.id,
            onSelect: () => moveStatus(menuTask, s.id),
          })),
          ...Object.keys(RESOLUTION_LABELS)
            .filter(Schema.is(Resolution))
            .map((r, i) => ({
              label: (
                <span className="flex items-center gap-2">
                  <StatusIcon status="done" size={13} /> {RESOLUTION_LABELS[r]}
                </span>
              ),
              checked: menuTask.status === "done" && menuTask.resolution === r,
              divider: i === 0,
              onSelect: () => moveStatus(menuTask, "done", r),
            })),
        ]
        const movable = menuTask.kind === "task" && !taskFacts(menuTask).lasting
        const siblings = menuTask.fanout_id
          ? Object.values(tasks).filter((t) => t.kind === "task" && t.host_id === menuTask.host_id && t.fanout_id === menuTask.fanout_id).length
          : 0
        return [
          settleItem(menuTask, setErr, false, (next) => {
            if (next && openId === menuTask.id) {
              const nextId = nextInboxTaskId(buckets.active, menuTask.id)
              if (nextId !== null) navigate({ name: "task", taskId: nextId })
              else if (active !== undefined) navigate({ name: "profile", profile: active })
            }
          }),
          { label: "Kanban status", items: moves, divider: true },
          starItem(menuTask, setErr, true),
          reminderMenu(menuTask, () => setPicking(menuTask), setErr),
          titleItem(() => setRenaming(menuTask), true),
          ...(movable ? [moveItem(() => setMoving(menuTask))] : []),
          ...(siblings > 1 ? [{ label: `Compare all ${siblings} from its prompt`, onSelect: () => openCompare(menuTask.id) }] : []),
          ...(proj
            ? [
                {
                  label: `Open ${proj.name} board`,
                  divider: true,
                  onSelect: () => {
                    onSwitchMode("kanban")
                    navigate({ name: "board", projectId: proj.id })
                  },
                },
              ]
            : []),
          { label: "Delete…", divider: true, danger: true, onSelect: () => setDeleting(menuTask) },
        ]
      })()

  const filteredProjectObj = useMemo(
    () => (validFilter && validFilter !== NO_PROJECT_FILTER ? targets.find((p) => `${p.host_id}:${p.id}` === validFilter || p.id === validFilter) : undefined),
    [validFilter, targets],
  )
  const defaultNewProject =
    filteredProjectObj ?? (targets.length > 1 ? targets.find((p) => p.id === localStorage.getItem(PROJECT_KEY)) : undefined) ?? targets[0]
  const canAddTask = targets.length > 0 || scratch !== null

  const renderItem = (task: Task, compact = false) => (
    <ThreadInboxItem
      key={`${task.host_id}:${task.id}`}
      task={task}
      project={projectOf(task)}
      active={openId === task.id}
      showProject={validFilter === null}
      now={now}
      compact={compact}
      onSelect={selectTask}
      onSettle={toggleSettle}
      onStar={toggleStar}
      onSnooze={openSnooze}
      onContextMenu={openContextMenu}
    />
  )

  const totalMatches = buckets.pinned.length + buckets.inbox.length + buckets.snoozed.length + buckets.backlog.length + buckets.settled.length

  return (
    <aside aria-label="Thread inbox" className={clsx("flex h-full shrink-0 flex-col border-r border-line bg-panel", drawer ? "w-full" : "w-72")}>
      {/* Brand header */}
      <div className="drag flex h-12 shrink-0 items-center gap-2 px-3.5">
        {!drawer && <WindowControlsSpace side="left" className="-ml-3.5" />}
        <img src="/icon.svg" className="h-5 w-5" alt="" />
        <span className="text-[13.5px] font-semibold tracking-tight">Huntaway</span>
        <span
          title={connected ? "Connected" : "Reconnecting…"}
          className={clsx("h-1.5 w-1.5 rounded-full", connected ? "bg-emerald-400" : "bg-red-400 animate-pulse-dot")}
        />
        <div className="no-drag ml-auto flex items-center gap-1">
          {canAddTask && (
            <Button
              size="sm"
              variant="primary"
              title={`Start a new thread (${keys["task.new"]})`}
              onClick={() => setAddingTask(true)}
              className="h-7 gap-1 px-2 text-[11.5px]"
            >
              <Plus size={13} />
              <span>New</span>
            </Button>
          )}
          {drawer && (
            <IconButton className="-mr-1.5" title="Close the menu" onClick={() => useDrawer.getState().setOpen(false)}>
              <X size={18} />
            </IconButton>
          )}
        </div>
      </div>

      {/* Mode toggle: Threads | Kanban */}
      <div className="shrink-0 px-2.5 pb-2">
        <LayoutModeToggle mode={mode} onChange={onSwitchMode} inboxCount={unfilteredBuckets.active.length} attentionCount={attentionCount} />
      </div>

      {/* Multi-profile switcher: threads inbox is scoped per profile */}
      {names.length > 1 && (
        <div className="flex shrink-0 items-center gap-1 overflow-x-auto px-2.5 pb-2 [scrollbar-width:none]" role="tablist" aria-label="Profiles">
          {names.map((name) => {
            const current = name === active
            const counts = profileCounts[name] ?? { active: 0, attention: 0 }
            return (
              <button
                key={name}
                type="button"
                role="tab"
                aria-selected={current}
                title={current ? `${name}'s threads (${counts.active} in inbox)` : `Switch to ${name}'s threads (${counts.active} in inbox)`}
                onClick={() => switchTo(name)}
                className={clsx(
                  "flex shrink-0 items-center gap-1.5 rounded-md border px-2 py-1 text-[11.5px] font-medium transition-colors",
                  current ? "border-line-strong bg-raised text-fg" : "border-transparent text-muted hover:bg-white/[0.04] hover:text-fg",
                )}
              >
                <ProfileAvatar name={name} muted={!current} className="h-4 w-4 text-[9px]" />
                <span>{name}</span>
                {counts.active > 0 && (
                  <span
                    className={clsx(
                      "rounded-full px-1.5 py-0.5 text-[10px] leading-none font-semibold tabular-nums",
                      counts.attention > 0 ? "bg-st-attention/20 text-amber-300" : "bg-white/[0.07] text-muted",
                    )}
                    title={counts.attention > 0 ? `${counts.attention} need attention` : `${counts.active} in inbox`}
                  >
                    {counts.active}
                  </span>
                )}
              </button>
            )
          })}
        </div>
      )}

      {active && (
        <div className="shrink-0 px-2 pb-2 empty:hidden">
          <AssistantEntry route={route} profile={active} />
        </div>
      )}

      {/* Search + Project filter + Sort */}
      <div className="shrink-0 space-y-1.5 border-b border-line px-2.5 pb-2.5">
        <div className="relative flex items-center">
          <Search size={13} className="pointer-events-none absolute left-2.5 text-faint" />
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search threads…"
            aria-label="Search threads"
            className="h-7.5 w-full rounded-md border border-line bg-bg/80 pr-7 pl-7.5 text-[12px] text-fg placeholder:text-faint outline-none focus:border-accent/60"
          />
          {search && (
            <button
              type="button"
              aria-label="Clear search"
              onClick={() => setSearch("")}
              className="absolute right-1.5 flex h-5 w-5 items-center justify-center rounded text-faint hover:text-fg"
            >
              <X size={12} />
            </button>
          )}
        </div>
        <div className="flex items-center gap-1.5">
          <Select
            aria-label="Filter by project"
            value={validFilter ?? ""}
            onChange={(v) => setProjectFilter(v === "" ? null : v)}
            className="h-7 min-w-0 flex-1 rounded-md border border-line bg-bg/70 px-2 text-[11.5px] text-fg hover:border-line-strong"
          >
            <option value="">All projects ({unfilteredBuckets.active.length})</option>
            {profileProjects.map((p) => {
              const k = `${p.host_id}:${p.id}`
              const n = countsByProject.map.get(k) ?? 0
              return (
                <option key={k} value={k}>
                  {p.key} · {p.name} ({n})
                </option>
              )
            })}
            {(countsByProject.noProject > 0 || validFilter === NO_PROJECT_FILTER) && (
              <option value={NO_PROJECT_FILTER}>Scratch / no project ({countsByProject.noProject})</option>
            )}
          </Select>
          {assistantFor && (
            <IconButton
              className="h-7 w-7 shrink-0 border border-line bg-bg/70"
              title={`${assistantFor.name}'s assistant: a lasting conversation about this project, its tasks and its open work`}
              aria-label={`${assistantFor.name}'s assistant`}
              onClick={() => navigate({ name: "projectAssistant", projectId: assistantFor.id })}
            >
              <Bot size={13} />
            </IconButton>
          )}
          <IconButton
            className="h-7 w-7 shrink-0 border border-line bg-bg/70"
            title={
              sort === "priority"
                ? "Sorted by priority (attention & review first). Click for most recent"
                : "Sorted by most recent activity. Click for priority"
            }
            aria-label="Toggle thread sort order"
            onClick={() => setSort(sort === "priority" ? "recent" : "priority")}
          >
            {sort === "priority" ? <ArrowDownWideNarrow size={13} /> : <Clock size={13} />}
          </IconButton>
          <IconButton
            className="h-7 w-7 shrink-0 border border-line bg-bg/70"
            title={`Search projects (${keys["project.search"]} or ${PROJECT_SEARCH_CHORD})`}
            aria-label="Search projects"
            onClick={onOpenProjectSearch}
          >
            <Search size={13} />
          </IconButton>
          <IconButton
            className="h-7 w-7 shrink-0 border border-line bg-bg/70"
            title="Add project"
            aria-label="Add project"
            onClick={() => setAddingProject(true)}
          >
            <Plus size={13} />
          </IconButton>
        </div>
      </div>

      {err && (
        <div className="flex shrink-0 items-start gap-1 border-b border-line bg-red-500/10 px-2.5 py-1.5 text-[11.5px] text-red-300">
          <span className="min-w-0 flex-1">{err}</span>
          <IconButton className="h-5 w-5" title="Dismiss" onClick={() => setErr(null)}>
            <X size={12} />
          </IconButton>
        </div>
      )}

      {/* Scrollable thread inbox list */}
      <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto px-2 py-2">
        {isSearching && totalMatches === 0 ? (
          <div className="rounded-lg border border-dashed border-line px-3 py-6 text-center text-[12px] text-faint">No threads match “{search}”</div>
        ) : (
          <>
            {/* Pinned / Starred */}
            {buckets.pinned.length > 0 && (
              <section aria-label="Pinned threads">
                <InboxSectionHeading
                  label="Pinned"
                  count={buckets.pinned.length}
                  open={isSectionOpen("pinned")}
                  icon={<Star size={11} className="shrink-0 text-amber-300" fill="currentColor" />}
                  onToggle={() => toggleSection("pinned")}
                />
                {isSectionOpen("pinned") && <div className="mt-1 space-y-1">{buckets.pinned.map((t) => renderItem(t))}</div>}
              </section>
            )}

            {/* Active Inbox */}
            <section aria-label="Inbox threads">
              <InboxSectionHeading
                label="Inbox"
                count={buckets.inbox.length}
                open={isSectionOpen("inbox")}
                icon={<Inbox size={11} className="shrink-0" />}
                onToggle={() => toggleSection("inbox")}
              />
              {isSectionOpen("inbox") && (
                <div className="mt-1 space-y-1">
                  {buckets.inbox.length > 0 ? (
                    buckets.inbox.map((t) => renderItem(t))
                  ) : buckets.pinned.length === 0 && !isSearching ? (
                    <div className="rounded-lg border border-dashed border-line/80 bg-panel-2/40 px-3 py-5 text-center">
                      <CheckCircle2 size={20} className="mx-auto mb-1.5 text-st-done/80" />
                      <div className="text-[12.5px] font-medium text-fg">Inbox zero</div>
                      <div className="mt-0.5 text-[11.5px] text-faint">
                        {buckets.settled.length > 0 ? "All active threads are settled." : "No active threads yet."}
                      </div>
                    </div>
                  ) : null}
                </div>
              )}
            </section>

            {/* Snoozed (future reminders) */}
            {buckets.snoozed.length > 0 && (
              <section aria-label="Snoozed threads">
                <InboxSectionHeading
                  label="Snoozed"
                  count={buckets.snoozed.length}
                  open={isSectionOpen("snoozed")}
                  icon={<Bell size={11} className="shrink-0" />}
                  onToggle={() => toggleSection("snoozed")}
                />
                {isSectionOpen("snoozed") && <div className="mt-1 space-y-1">{buckets.snoozed.map((t) => renderItem(t))}</div>}
              </section>
            )}

            {/* Backlog */}
            {buckets.backlog.length > 0 && (
              <section aria-label="Backlog threads">
                <InboxSectionHeading
                  label="Backlog"
                  count={buckets.backlog.length}
                  open={isSectionOpen("backlog")}
                  icon={<ListTodo size={11} className="shrink-0" />}
                  onToggle={() => toggleSection("backlog")}
                />
                {isSectionOpen("backlog") && <div className="mt-1 space-y-1">{buckets.backlog.map((t) => renderItem(t, true))}</div>}
              </section>
            )}

            {/* Settled history */}
            {buckets.settled.length > 0 && (
              <section aria-label="Settled threads">
                <InboxSectionHeading
                  label="Settled"
                  count={buckets.settled.length}
                  open={isSectionOpen("settled")}
                  icon={<Archive size={11} className="shrink-0" />}
                  onToggle={() => toggleSection("settled")}
                />
                {isSectionOpen("settled") && (
                  <div className="mt-1 space-y-0.5">
                    {buckets.settled.slice(0, settledLimit).map((t) => renderItem(t, true))}
                    {buckets.settled.length > settledLimit && (
                      <button
                        type="button"
                        onClick={() => setSettledLimit((n) => n + SETTLED_PAGE_SIZE)}
                        className="mt-1 w-full rounded-md py-1.5 text-center text-[11.5px] text-muted hover:bg-white/[0.04] hover:text-fg"
                      >
                        Show {Math.min(SETTLED_PAGE_SIZE, buckets.settled.length - settledLimit)} more settled ({buckets.settled.length - settledLimit}{" "}
                        remaining)
                      </button>
                    )}
                  </div>
                )}
              </section>
            )}
          </>
        )}
      </div>

      {/* Footer: usage, plugins/learn, and utility nav */}
      <UsagePanel profile={active} />
      <div className="shrink-0 border-t border-line p-2">
        <div className="space-y-0.5 pb-1 empty:hidden">
          <PluginEntries route={route} />
          <LearnEntry route={route} profile={active} />
        </div>
        <UpdateButton />
        <ReloadButton />
        <div className="flex items-center gap-0.5">
          <div className="min-w-0 flex-1">
            <NavItem active={route.name === "settings"} onClick={() => navigate({ name: "settings" })} icon={<Settings size={14} />}>
              Settings
            </NavItem>
          </div>
          <IconButton
            className={clsx("h-8 w-8", route.name === "analytics" && "bg-raised text-fg")}
            title="Analytics"
            aria-label="Analytics"
            onClick={() => navigate({ name: "analytics" })}
          >
            <ChartColumn size={14} />
          </IconButton>
          <IconButton
            className={clsx("h-8 w-8", route.name === "guide" && "bg-raised text-fg")}
            title="Guide"
            aria-label="Guide"
            onClick={() => navigate({ name: "guide" })}
          >
            <CircleHelp size={14} />
          </IconButton>
        </div>
      </div>

      {/* Context menu & dialogs */}
      {menu && menuTask && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          title={`${keyPrefix(menuTask, projectOf(menuTask))}-${menuTask.number}`}
          items={menuItems}
          onClose={() => setMenu(null)}
        />
      )}
      {picking && <ReminderModal task={picking} onClose={() => setPicking(null)} />}
      {renaming && <TitleModal task={renaming} onClose={() => setRenaming(null)} />}
      {moving && <MoveTaskModal task={moving} onClose={() => setMoving(null)} />}
      {deleting && (
        <DeleteTaskModal
          task={deleting}
          mode="board"
          onClose={() => setDeleting(null)}
          onDeleted={() => {
            if (openId !== deleting.id) return
            const nextId = nextInboxTaskId(buckets.active, deleting.id)
            if (nextId !== null) navigate({ name: "task", taskId: nextId }, true)
            else if (active !== undefined) navigate({ name: "profile", profile: active }, true)
          }}
        />
      )}
      {doneDialog}
      {todosDialog}
      {addingProject && <NewProjectModal profile={active} onClose={() => setAddingProject(false)} />}
      {addingTask && canAddTask && (
        <NewTaskModal
          project={defaultNewProject}
          projects={targets.length > 1 || scratch ? targets : undefined}
          scratch={scratch}
          preferInitial={filteredProjectObj !== undefined}
          autoOpenProject
          status="todo"
          onClose={() => setAddingTask(false)}
          onCreated={(made) => {
            if (made[0]) navigate({ name: "task", taskId: made[0].id })
          }}
        />
      )}
    </aside>
  )
}
