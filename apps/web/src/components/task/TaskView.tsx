import { useAtomValue } from "@effect/atom-react"
import {
  assistantProjectOf,
  backgroundIdle,
  canRunAgents,
  dependencyQueued,
  documentsOnly,
  isAssistant,
  isLearningThread,
  isPenThreads,
  isRoutine,
  isScratch,
  isStackThread,
  keyPrefix,
  LABELS,
  mutate,
  runningAgentSteers,
  stopTitle,
  taskLabels,
  unreadInReview,
  type DocumentType,
  type HostTask,
} from "@huntaway/client"
import type { TerminalTool } from "@huntaway/contracts"
import { clsx } from "clsx"
import type { Effect } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import { ChevronLeft, ChevronRight, Clock, Folder, Play, Square, Workflow as WorkflowIcon, X } from "lucide-react"
import { lazy, Suspense, useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { useNarrow } from "../../narrow"
import { boardTaskUrl, groupTaskUrl, href, profileTaskUrl, type Panel } from "../../router"
import { board, useBoard } from "../../state/board"
import { nowMillis } from "../../state/clock"
import { exitError, runExit, useAction } from "../../state/mutation"
import { inboxProjectAtom, inboxSortAtom, layoutModeAtom } from "../../state/prefs"
import { registry } from "../../state/registry"
import { closeTask, closeTaskModal, navigate, setPanelExpanded } from "../../state/route"
import { useVisible } from "../../state/visibility"
import { isGroupTask, useHost, useProfileName, useProject } from "../boardHelpers"
import { AgentsPill } from "../layout/AgentsPill"
import { nextInboxTaskId, NO_PROJECT_FILTER, partitionInbox, profileInboxTasks } from "../layout/sidebar/inboxModel"
import { WindowControlsSpace } from "../layout/WindowControls"
import { Button, IconButton, MenuButton } from "../ui"
import { AgentIcon } from "../ui/AgentIcon"
import { AssistantHostPicker } from "./AssistantHostPicker"
import { BrowserButton, BrowserPane, useBrowserShare } from "./Browser"
import { ContextPill } from "./Context"
import { DesktopButton, DesktopPane, useDesktopOn } from "./Desktop"
import { TaskTypeBadge } from "./documentInfo"
import { openingTab } from "./openingTab"
import { ReminderButton, SettleButton, StarButton, useCanMark } from "./Reminders"
import { ReviewDot } from "./Review"
import { useOpenTools } from "./terminalTools"
import { useSubagentView } from "./thread/subagentView"
import { DetailsSide } from "./view/details/Details"
import { KeyItems } from "./view/details/KeyItems"
import { SubagentsSection, TodosSection } from "./view/details/sections"
import { PanelButtons, useControlsFit, useWide, type Mode, type Tab } from "./view/layout"
import { ReviewThreadView } from "./view/ReviewThreadView"
import { TabContent } from "./view/TabContent"
import { TitleEditor } from "./view/Title"
import { useHydratedTask, useSoughtTask } from "./view/useSoughtTask"
import { isWorkflowTab, useWorkflowRuns, workflowRunning, workflowTab, workflowTabs } from "./Workflows"

const SIDE = "w-[320px] shrink-0 overflow-y-auto border-l border-line bg-panel/40"
const MODAL_BOX =
  "fixed inset-3 mx-auto max-w-[1400px] overflow-hidden rounded-xl border border-line shadow-2xl shadow-black/50 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8"
const isLabel = (t: Tab): t is DocumentType => LABELS.some((l) => l === t)
const TerminalPane = lazy(() => import("./Terminal").then((m) => ({ default: m.TerminalPane })))
const NO_TOOLS: readonly TerminalTool[] = []
const toolTab = (id: string) => `tool:${id}`
const isTerminalTab = (t: Tab) => t === "terminal" || t.startsWith("tool:")

function useEscapeClose(blocker: string, onClose: () => void, prevent = false) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return
      const target = e.target instanceof Element ? e.target : null
      if (target?.closest("input, textarea, [role=combobox], [contenteditable]") || document.querySelector(blocker)) return
      if (prevent) e.preventDefault()
      onClose()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [blocker, onClose, prevent])
}

export function TaskPanel({ panel }: { panel: Panel }) {
  const narrow = useNarrow()
  useEscapeClose("[data-modal], [data-task-modal]", closeTask)
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (panel.expanded || narrow) return undefined
    const inside = (e: Event) => (e.target instanceof Node ? (ref.current?.contains(e.target) ?? true) : true)
    const press: { from: string | null } = { from: null }
    const onDown = (e: MouseEvent) => {
      const keep = document.querySelector("[data-modal], [data-task-modal]") || ref.current?.querySelector("[data-draft]")
      press.from = e.button === 0 && !inside(e) && !keep ? window.location.href : null
    }
    const onClick = (e: MouseEvent) => {
      const from = press.from
      press.from = null
      if (from === null || inside(e)) return
      if (window.location.href !== from || document.querySelector("[data-modal], [data-task-modal]") || !window.getSelection()?.isCollapsed) return
      closeTask()
    }
    window.addEventListener("mousedown", onDown)
    window.addEventListener("click", onClick)
    return () => {
      window.removeEventListener("mousedown", onDown)
      window.removeEventListener("click", onClick)
    }
  }, [panel.expanded, narrow])
  return (
    <>
      {panel.expanded && !narrow && <div className="fixed inset-0 z-40 bg-black/60 backdrop-blur-[2px]" onMouseDown={() => closeTask()} />}
      <div
        ref={ref}
        className={clsx(
          "min-w-0 bg-bg",
          narrow
            ? "animate-slide-in-right absolute inset-0 z-30"
            : panel.expanded
              ? clsx("z-40", MODAL_BOX)
              : "animate-slide-in-right absolute top-12 right-0 bottom-0 z-30 w-1/2 min-w-[min(100%-3rem,480px)] border-l border-line shadow-2xl shadow-black/50",
        )}
      >
        <TaskView taskId={panel.taskId} mode={panel.expanded ? "expanded" : "panel"} />
      </div>
    </>
  )
}

export function TaskModal({ taskId }: { taskId: string }) {
  useEscapeClose("[data-modal]", closeTaskModal, true)
  return (
    <div data-task-modal className="fixed inset-0 z-50 bg-black/60 backdrop-blur-[2px]" onMouseDown={(e) => e.target === e.currentTarget && closeTaskModal()}>
      <div role="dialog" aria-modal="true" aria-label="Task" className={clsx("bg-bg narrow:inset-0 narrow:rounded-none narrow:border-0", MODAL_BOX)}>
        <TaskView taskId={taskId} mode="modal" />
      </div>
    </div>
  )
}

function useMarkSeen(task: HostTask | undefined) {
  const visible = useVisible()
  const unread = !!task && unreadInReview(task)
  const host = task?.host_id
  const id = task?.id
  useEffect(() => {
    if (unread && visible && host !== undefined && id !== undefined) void runExit(mutate("tasks.update", host, { id, patch: { review_unread: false } }))
  }, [unread, visible, host, id])
}

export interface ExtraTab {
  readonly id: string
  readonly content: ReactNode
  readonly shown: boolean
  readonly onPick: (own: boolean) => void
}

export function TaskView({ taskId, mode = "page", aside, extra }: { taskId: string; mode?: Mode; aside?: ReactNode; extra?: ExtraTab }) {
  const boardTask = useHydratedTask(useBoard((s) => s.tasks[taskId]))
  const sought = useSoughtTask(taskId, !!boardTask)
  const task = boardTask ?? sought.task
  const loaded = useBoard((s) => s.loaded)
  const project = useProject(task?.project_id)
  const ownProject = useProject(task ? assistantProjectOf(task) : null)
  const host = useHost(task?.host_id)
  const profileName = useProfileName(task)
  const threadsMode = useAtomValue(layoutModeAtom) === "threads"
  const agents = canRunAgents(host)
  const [rootRef, wide, width] = useWide()
  const [titleRowRef, controlsInRow] = useControlsFit(wide, width, taskId)
  const narrow = useNarrow()
  const canMark = useCanMark(task)
  const [markErr, setMarkErr] = useState<string | null>(null)
  const tools = useBoard((s) => (task ? s.hostSettings[task.host_id]?.terminal_tools : undefined)) ?? NO_TOOLS
  const { open: allOpen, openTool, closeTool } = useOpenTools()
  const [, act] = useAction()
  const openIds = useMemo(() => allOpen.filter((o) => o.taskId === taskId && o.hostId === task?.host_id).map((o) => o.toolId), [allOpen, taskId, task?.host_id])
  const [desktop, setDesktop] = useState(false)
  const desktopOn = useDesktopOn(task?.host_id)
  const [browser, setBrowser] = useState(false)
  const [keptFor, setKeptFor] = useState<string | null>(null)
  const [share, splitter] = useBrowserShare()
  const workflows = useWorkflowRuns(task)
  const found = !!task
  const [picked, setTab] = useState<Tab>(() => openingTab(task))
  const tab = extra?.shown === true ? extra.id : picked
  const [mounted, setMounted] = useState<Tab[]>([])
  const [shownFor, setShownFor] = useState({ taskId, found })
  if (shownFor.taskId !== taskId || shownFor.found !== found) {
    setShownFor({ taskId, found })
    setTab(openingTab(board.get().tasks[taskId] ?? sought.task))
    setMounted([])
    if (shownFor.taskId !== taskId) setMarkErr(null)
  } else if (isTerminalTab(tab) && !mounted.includes(tab)) setMounted([...mounted, tab])

  const hostTools = host?.connected ? tools : undefined
  useEffect(() => {
    if (!task || !hostTools) return
    for (const id of openIds) {
      if (!hostTools.some((t) => t.id === id)) {
        void act(mutate("terminal.kill", task.host_id, { task_id: task.id, tool: id }))
        closeTool({ hostId: task.host_id, taskId: task.id, toolId: id })
      }
    }
  }, [task, hostTools, openIds, act, closeTool])
  useEffect(() => () => useSubagentView.getState().show(taskId, null), [taskId])
  useMarkSeen(task)

  if (!task)
    return (
      <div className="flex h-full flex-col">
        {mode !== "page" && (
          <div className="flex h-12 shrink-0 items-center justify-end px-3">
            <PanelButtons mode={mode} />
          </div>
        )}
        <div className="p-8 text-muted">{loaded && !sought.seeking ? "Task not found." : "Loading task…"}</div>
      </div>
    )
  if (task.kind === "review") return <ReviewThreadView thread={task} mode={mode} />

  const group = isGroupTask(task) ? (task.group_name ?? undefined) : undefined
  const scratch = isScratch(task)
  const assistant = isAssistant(task)
  const routine = isRoutine(task)
  const pensThread = isPenThreads(task) || isStackThread(task)
  const learning = isLearningThread(task)
  const profileScratch = scratch && !task.project_id
  const labels = task.document_at ? taskLabels(task) : []
  const docsOnly = documentsOnly(task)
  const projectAssistant = task.kind === "task" ? assistantProjectOf(task) : null
  const noRepo = group !== undefined || scratch || assistant || routine || pensThread || learning || docsOnly
  const reviews = task.kind === "task" && !noRepo && (!project?.use_workflows || task.review?.state === "running")
  const summaries = reviews && (task.summaries.length > 0 || task.review?.state === "passed")
  const tabs: Tab[] = [
    ...(extra ? [extra.id] : []),
    ...labels,
    ...(noRepo ? ["thread"] : ["thread", "changes", "code"]),
    ...(aside !== undefined && !wide ? ["objectives"] : []),
    ...(assistant ? (projectAssistant === null ? ["brief", "memory", "routines"] : ["memory"]) : []),
    ...(reviews ? ["review"] : []),
    ...(task.kind === "task" ? workflowTabs(workflows).map(workflowTab) : []),
    ...(assistant ? ["actions"] : []),
    "terminal",
    "details",
  ]
  const shown = (isLabel(tab) && !labels.includes(tab)) || (!tabs.includes(tab) && !tab.startsWith("tool:")) ? "thread" : tab
  const docShown = labels.find((l) => l === shown)
  const key = `${keyPrefix(task, project)}-${task.number}`
  const selectTab = (t: Tab) => {
    if (isTerminalTab(t) && mode === "panel") setPanelExpanded(true)
    if (extra !== undefined) extra.onPick(t === extra.id)
    if (t !== extra?.id) setTab(t)
  }
  const endTool = (t: TerminalTool) => {
    void act(mutate("terminal.kill", task.host_id, { task_id: task.id, tool: t.id }))
    closeTool({ hostId: task.host_id, taskId: task.id, toolId: t.id })
    setMounted((m) => m.filter((x) => x !== toolTab(t.id)))
    if (tab === toolTab(t.id)) setTab("thread")
  }
  const toProject = () => {
    if (threadsMode && !assistant && !routine && !learning) {
      if (project && profileName !== undefined) registry.set(inboxProjectAtom(profileName), `${project.host_id}:${project.id}`)
      else if (profileScratch && profileName !== undefined) registry.set(inboxProjectAtom(profileName), NO_PROJECT_FILTER)
      return
    }
    if (group !== undefined) navigate(mode === "page" ? href({ name: "group", hostId: task.host_id, group }) : groupTaskUrl(task.host_id, group, task.id))
    else if (profileScratch && profileName) navigate(mode === "page" ? href({ name: "profile", profile: profileName }) : profileTaskUrl(profileName, task.id))
    else if (projectAssistant !== null) navigate({ name: "board", projectId: projectAssistant })
    else if (assistant && profileName) navigate({ name: "profile", profile: profileName })
    else if (routine && profileName) navigate({ name: "assistant", profile: profileName })
    else if (learning && project) navigate({ name: "learn", projectId: project.id })
    else if (learning && profileName) navigate({ name: "profileLearn", profile: profileName })
    else if (project) navigate(mode === "page" ? href({ name: "board", projectId: project.id }) : boardTaskUrl(project.id, task.id))
  }

  const paneKey = `${task.host_id}:${task.id}`
  const browserMounted = browser || keptFor === paneKey
  const closeBrowser = () => {
    setBrowser(false)
    setKeptFor(paneKey)
  }
  const toggleDesktop = () => {
    if (!desktop && mode === "panel") setPanelExpanded(true)
    if (!desktop && browser) closeBrowser()
    setDesktop(!desktop)
  }
  const toggleBrowser = () => {
    if (!browser && mode === "panel") setPanelExpanded(true)
    if (!browser) setDesktop(false)
    setBrowser(!browser)
    setKeptFor(paneKey)
  }

  const runShowing = <A, E>(what: string, effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => {
    setMarkErr(null)
    void act(effect).then((exit) => {
      const err = exitError(exit)
      if (err !== null) setMarkErr(`${what}: ${err}`)
    })
  }
  const reviewing = task.review?.state === "running" || task.summaries.some((s) => s.state === "running") || workflowRunning(workflows)
  const run =
    task.running || reviewing ? (
      <Button
        size="sm"
        onClick={() => runShowing("Couldn't stop the agent", mutate("tasks.stop", task.host_id, { id: task.id }))}
        title={
          backgroundIdle(task)
            ? "Stop the agent's run, and the background work it left going with it (the banner above the message field stops just that). The agent is told what stopped with your next message."
            : task.running
              ? stopTitle(task, runningAgentSteers(task))
              : "Stop the review, the summaries and the task's workflows"
        }
      >
        <Square size={11} fill="currentColor" /> {backgroundIdle(task) ? "Stop all" : "Stop"}
      </Button>
    ) : dependencyQueued(task) ? (
      <span className="flex items-center gap-1 text-[12px] text-muted" title="Its agent starts once the tasks it depends on are merged">
        <Clock size={12} /> Queued
      </span>
    ) : !task.session_id && agents && !assistant && !routine && !pensThread && !learning ? (
      <Button
        size="sm"
        variant="primary"
        onClick={() => {
          runShowing("Couldn't start the agent", mutate("tasks.send", task.host_id, { id: task.id, text: "" }))
          setTab("thread")
        }}
      >
        <Play size={12} fill="currentColor" /> Start
      </Button>
    ) : null

  const side = wide && !desktop && !browser && !docShown && !["changes", "code", "memory", "brief", extra?.id].includes(shown) && !isTerminalTab(tab)
  const keyItems = side && shown !== "details" && !pensThread
  const canSettle = canMark && task.kind === "task" && !assistant && !routine && !pensThread && !learning && !task.parent_id
  const onSettledChange = (settled: boolean) => {
    if (!settled || !threadsMode || mode !== "page") return
    const state = board.get()
    const profileIds = new Set(
      profileName ? state.profiles.filter((p) => p.name === profileName).map((p) => `${p.host_id}:${p.id}`) : [`${task.host_id}:${task.profile_id}`],
    )
    const buckets = partitionInbox(profileInboxTasks(Object.values(state.tasks), profileIds), {
      now: nowMillis(),
      sort: registry.get(inboxSortAtom),
      projectFilter: registry.get(inboxProjectAtom(profileName ?? "")),
      search: "",
      projectOf: (t) => state.projects.find((p) => p.host_id === t.host_id && p.id === t.project_id),
    })
    const nextId = nextInboxTaskId(buckets.active, task.id)
    if (nextId !== null) navigate({ name: "task", taskId: nextId })
    else if (profileName !== undefined) navigate({ name: "profile", profile: profileName })
  }

  const controls = (
    <>
      {assistant && projectAssistant === null && profileName && <AssistantHostPicker profile={profileName} onError={setMarkErr} />}
      {canSettle && <SettleButton task={task} onError={setMarkErr} onChanged={onSettledChange} />}
      {canMark && <ReminderButton task={task} onError={setMarkErr} />}
      {!keyItems && <AgentsPill task={task} onReveal={() => setTab("thread")} />}
      <ContextPill task={task} />
      <div className="flex items-center gap-1 rounded-lg border border-line bg-panel p-0.5 narrow:order-first narrow:gap-0.5">
        {tabs.map((t) => (
          <button
            key={t}
            onClick={() => selectTab(t)}
            className={clsx(
              "flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[12px] capitalize narrow:px-1.5 narrow:py-1.5",
              shown === t ? "bg-raised text-fg" : "text-muted hover:text-fg",
            )}
          >
            {t === "review" && <ReviewDot task={task} />}
            {isWorkflowTab(t) ? (
              <span className="flex items-center gap-1 normal-case" title="A workflow's tab">
                <WorkflowIcon size={11} className="text-faint" />
                {t.slice(3)}
              </span>
            ) : (
              t
            )}
          </button>
        ))}
      </div>
      {tools.length > 0 && (
        <div className="flex items-center gap-1 rounded-lg border border-line bg-panel p-0.5" title="Terminal tools (Settings → host)">
          {tools.map((t) => (
            <button
              key={t.id}
              onClick={() => {
                openTool({ hostId: task.host_id, taskId: task.id, toolId: t.id })
                selectTab(toolTab(t.id))
              }}
              title={openIds.includes(t.id) ? `${t.command} (open)` : `Open ${t.command} in a terminal`}
              className={clsx(
                "flex items-center gap-1.5 rounded-md px-2.5 py-1 font-mono text-[12px]",
                tab === toolTab(t.id) ? "bg-raised text-fg" : "text-muted hover:text-fg",
              )}
            >
              {openIds.includes(t.id) && <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />}
              {t.name}
            </button>
          ))}
        </div>
      )}
      <BrowserButton open={browser} onClick={toggleBrowser} />
      {desktopOn && <DesktopButton open={desktop} onClick={toggleDesktop} />}
      {!narrow && run}
    </>
  )

  const back = () =>
    project
      ? navigate(learning ? { name: "learn", projectId: project.id } : { name: "board", projectId: project.id })
      : group !== undefined
        ? navigate({ name: "group", hostId: task.host_id, group })
        : learning && profileName
          ? navigate({ name: "profileLearn", profile: profileName })
          : projectAssistant !== null
            ? navigate({ name: "board", projectId: projectAssistant })
            : (profileScratch || assistant) && profileName
              ? navigate({ name: "profile", profile: profileName })
              : history.back()

  return (
    <div ref={rootRef} className="flex h-full min-h-0 flex-col">
      <header className={clsx("shrink-0 border-b border-line", mode === "page" && "drag")}>
        <div ref={titleRowRef} className="flex h-12 items-center gap-2 px-3">
          {mode === "page" && threadsMode ? (
            <MenuButton />
          ) : (
            (mode === "page" || narrow) && (
              <IconButton
                className="no-drag narrow:-ml-1.5"
                title="Back"
                onClick={mode === "page" ? back : mode === "modal" ? () => closeTaskModal() : () => closeTask()}
              >
                <ChevronLeft size={narrow ? 20 : 16} />
              </IconButton>
            )
          )}
          <button className={clsx("no-drag shrink-0 text-[12.5px] text-muted hover:text-fg narrow:hidden", mode !== "page" && "pl-1")} onClick={toProject}>
            {group !== undefined ? (
              <span className="flex items-center gap-1" title="A group task: it plans the work of the group's projects">
                <Folder size={12} /> {group}
              </span>
            ) : profileScratch ? (
              <span title="A scratch task: in no project, on its profile's board">{profileName}</span>
            ) : projectAssistant !== null ? (
              <span title={`${ownProject?.name ?? "The project"}'s own assistant: back to its board`}>{ownProject?.name ?? profileName}</span>
            ) : assistant ? (
              <span title="The profile's assistant: in no project, and off the board">{profileName}</span>
            ) : routine ? (
              <span title="A routine's run of the profile's assistant: back to the assistant">{profileName}'s assistant</span>
            ) : learning ? (
              <span title={`A learning subject's thread: back to the ${project ? "project" : "profile"}'s Learn page`}>
                {project?.name ?? profileName} · Learn
              </span>
            ) : (
              project?.name
            )}
          </button>
          <ChevronRight size={12} className="shrink-0 text-faint narrow:hidden" />
          <AgentIcon task={task} />
          <span className="-ml-1 shrink-0 font-mono text-[12px] text-faint">{key}</span>
          {scratch && (
            <span className="shrink-0 text-[11.5px]">
              <TaskTypeBadge type="scratch" />
            </span>
          )}
          <TitleEditor key={task.id} task={task} onError={setMarkErr} />
          {canMark && (
            <span className="no-drag -ml-1 shrink-0">
              <StarButton task={task} onError={setMarkErr} />
            </span>
          )}
          <div className="no-drag ml-auto flex shrink-0 items-center gap-2">
            {controlsInRow && controls}
            {narrow && run}
            {mode !== "page" && <PanelButtons mode={mode} />}
          </div>
          {mode === "page" && <WindowControlsSpace side="right" className="-mr-3" />}
        </div>
        {!controlsInRow && (
          <div className="no-drag flex flex-wrap items-center gap-2 px-3 pb-2 narrow:flex-nowrap narrow:overflow-x-auto narrow:pr-4 narrow:[mask-image:linear-gradient(to_right,black_calc(100%-1.5rem),transparent)] narrow:[scrollbar-width:none] narrow:*:shrink-0">
            {controls}
          </div>
        )}
        {markErr && (
          <div className="no-drag flex items-start gap-1 px-3 pb-2 text-[11.5px] text-red-400">
            <span className="min-w-0 flex-1">{markErr}</span>
            <IconButton className="h-5 w-5" title="Dismiss" onClick={() => setMarkErr(null)}>
              <X size={12} />
            </IconButton>
          </div>
        )}
      </header>
      <div className="flex min-h-0 flex-1">
        <main className={clsx("min-w-0 flex-1", (desktop || browser) && !wide && "hidden")}>
          {mounted.includes("terminal") && (
            <div className={clsx("h-full", tab !== "terminal" && "hidden")}>
              <Suspense fallback={null}>
                <TerminalPane task={task} active={tab === "terminal"} />
              </Suspense>
            </div>
          )}
          {tools
            .filter((t) => openIds.includes(t.id) && mounted.includes(toolTab(t.id)))
            .map((t) => (
              <div key={t.id} className={clsx("h-full", tab !== toolTab(t.id) && "hidden")}>
                <Suspense fallback={null}>
                  <TerminalPane task={task} tool={t} active={tab === toolTab(t.id)} onClose={() => endTool(t)} />
                </Suspense>
              </div>
            ))}
          {extra !== undefined && shown === extra.id ? (
            extra.content
          ) : shown === "objectives" && aside !== undefined ? (
            <div className="h-full overflow-y-auto">{aside}</div>
          ) : (
            <TabContent
              task={task}
              project={project}
              mode={mode}
              tab={tab}
              shown={shown}
              docShown={docShown}
              wide={wide}
              summaries={summaries}
              onShowThread={() => setTab("thread")}
              onShowCode={() => setTab("code")}
            />
          )}
        </main>
        {desktop && (
          <div className={clsx("min-w-0", wide ? "w-1/2 shrink-0" : "flex-1")}>
            <DesktopPane key={paneKey} task={task} onClose={() => setDesktop(false)} />
          </div>
        )}
        {browserMounted && (
          <>
            {browser && wide && splitter}
            <div
              className={clsx("min-w-0", browser ? (wide ? "shrink-0" : "flex-1") : "pointer-events-none fixed top-0 -left-[300vw] h-[800px] w-[1280px]")}
              aria-hidden={!browser}
              style={browser && wide ? { width: `${share * 100}%` } : undefined}
            >
              <BrowserPane key={paneKey} task={task} visible={browser} onClose={closeBrowser} />
            </div>
          </>
        )}
        {side &&
          (shown === "details" ? (
            <DetailsSide key={task.id} task={task} mode={mode} className={SIDE} />
          ) : (
            keyItems &&
            (aside !== undefined ? (
              <aside className={SIDE} data-key-items>
                <TodosSection task={task} />
                <SubagentsSection task={task} onReveal={() => setTab("thread")} />
                {aside}
              </aside>
            ) : (
              <KeyItems key={task.id} task={task} className={SIDE} onReveal={() => setTab("thread")} />
            ))
          ))}
      </div>
    </div>
  )
}
