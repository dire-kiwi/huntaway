import { useAtomValue } from "@effect/atom-react"
import {
  backgroundIdle,
  canRunAgents,
  dependencyQueued,
  documentsOnly,
  assistantProjectOf,
  isAssistant,
  isLearningThread,
  isPenThreads,
  isStackThread,
  isRoutine,
  isScratch,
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
import { boardTaskUrl, groupTaskUrl, href, profileTaskUrl, type Panel } from "../../router"
import { closeTask, closeTaskModal, navigate, setPanelExpanded } from "../../state/route"
import { board, useBoard } from "../../state/board"
import { inboxProjectAtom, inboxSortAtom, layoutModeAtom } from "../../state/prefs"
import { registry } from "../../state/registry"
import { exitError, runExit, useAction } from "../../state/mutation"
import { useVisible } from "../../state/visibility"
import { isGroupTask, useHost, useProfileName, useProject } from "../boardHelpers"
import { useNarrow } from "../../narrow"
import { openingTab } from "./openingTab"
import { useSubagentView } from "./thread/subagentView"
import { AgentIcon } from "../ui/AgentIcon"
import { AgentsPill } from "../layout/AgentsPill"
import { AssistantHostPicker } from "./AssistantHostPicker"
import { ContextPill } from "./Context"
import { TaskTypeBadge } from "./documentInfo"
import { ReminderButton, SettleButton, StarButton, useCanMark } from "./Reminders"
import { Button, IconButton, MenuButton } from "../ui"
import { nextInboxTaskId, NO_PROJECT_FILTER, partitionInbox, profileInboxTasks } from "../layout/sidebar/inboxModel"
import { nowMillis } from "../../state/clock"
import { DetailsSide } from "./view/details/Details"
import { KeyItems } from "./view/details/KeyItems"
import { SubagentsSection } from "./view/details/SubagentsSection"
import { TodosSection } from "./view/details/TodosSection"
import { PanelButtons, useControlsFit, useWide, type Mode, type Tab } from "./view/layout"
import { TabContent } from "./view/TabContent"
import { TitleEditor } from "./view/Title"
import { ReviewDot } from "./Review"
import { ReviewThreadView } from "./view/ReviewThreadView"
import { useOpenTools } from "./terminalTools"
// 6.10: the desktop view.
import { DesktopButton, DesktopPane, useDesktopOn } from "./Desktop"
// HE-62: the task's browser.
import { BrowserButton, BrowserPane, useBrowserShare } from "./Browser"
// 6.7: a routine's thread, which the board's snapshot leaves out.
import { useHydratedTask, useSoughtTask } from "./view/useSoughtTask"
// 6.6: a workflow's tabs and runs.
import { isWorkflowTab, useWorkflowRuns, workflowRunning, workflowTab, workflowTabs } from "./Workflows"
import { WindowControlsSpace } from "../layout/WindowControls"

// Step 1 (docs/plan/09-frontend.md, "Step 1 as done for task/"): what the task view has that needs a later milestone is
// left out here, each with a note: none of the browser pane any more (HE-62, which brought its splitter; the desktop view,
// 6.10, still has a fixed half of the width). Subprojects are a legacy branch, deleted. The assistant's brief, memory, routines and action log tabs, and finding a routine's thread,
// are 6.7's.

/** The column beside the main area, where there's room: the key items, or beside the Details tab the rest of the details. */
const SIDE = "w-[320px] shrink-0 overflow-y-auto border-l border-line bg-panel/40"

const isLabel = (t: Tab): t is DocumentType => LABELS.some((l) => l === t)

// 6.1: the terminal and the host's terminal tools. xterm is large; load it with the first terminal.
const TerminalPane = lazy(() => import("./Terminal").then((m) => ({ default: m.TerminalPane })))
const NO_TOOLS: readonly TerminalTool[] = []
/** A terminal tool's tab. */
const toolTab = (id: string) => `tool:${id}`
/** A terminal or a terminal tool: shown expanded, without the details column. */
const isTerminalTab = (t: Tab) => t === "terminal" || t.startsWith("tool:")

/**
 * A task in a dialog over the board, as it opens (HE-30), or collapsed beside it taking half the width; in the narrow
 * layout, over the whole screen.
 */
export function TaskPanel({ panel }: { panel: Panel }) {
  const narrow = useNarrow()
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return
      // Leave Escape to whatever is being typed in, and to an open dialog.
      // A task dialog over the page (TaskModal) takes it first.
      const target = e.target instanceof Element ? e.target : null
      if (target?.closest("input, textarea, [role=combobox], [contenteditable]") || document.querySelector("[data-modal], [data-task-modal]")) return
      closeTask()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])
  // A click outside the side panel closes it (the expanded dialog has its own backdrop for that),
  // unless that would throw away something unsaved in it: fields holding one are marked `data-draft`.
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (panel.expanded || narrow) return undefined
    const inside = (e: Event) => (e.target instanceof Node ? (ref.current?.contains(e.target) ?? true) : true)
    // Pressed outside with no dialog open (a dialog's backdrop closes just the dialog) and no draft: where from.
    const press: { from: string | null } = { from: null }
    const onDown = (e: MouseEvent) => {
      const keep = document.querySelector("[data-modal], [data-task-modal]") || ref.current?.querySelector("[data-draft]")
      press.from = e.button === 0 && !inside(e) && !keep ? window.location.href : null
    }
    const onClick = (e: MouseEvent) => {
      const from = press.from
      press.from = null
      if (from === null || inside(e)) return
      // Left to what the click did: opening another task or page, or a dialog, or selecting text.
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
      {/* The same element either way, so expanding keeps the thread, terminals and edits as they are. */}
      <div
        ref={ref}
        className={clsx(
          "min-w-0 bg-bg",
          narrow
            ? "animate-slide-in-right absolute inset-0 z-30"
            : panel.expanded
              ? "fixed inset-3 z-40 mx-auto max-w-[1400px] overflow-hidden rounded-xl border border-line shadow-2xl shadow-black/50 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8"
              : // At least 480 wide where half would be less (a tablet, a small window), leaving a strip of the board.
                "animate-slide-in-right absolute top-12 right-0 bottom-0 z-30 w-1/2 min-w-[min(100%-3rem,480px)] border-l border-line shadow-2xl shadow-black/50",
        )}
      >
        <TaskView taskId={panel.taskId} mode={panel.expanded ? "expanded" : "panel"} />
      </div>
    </>
  )
}

/**
 * Task `taskId` in a dialog over whatever page is open (`?modal=<id>`, HA-326), apart from the side panel: from a task's
 * key in a thread, or an assistant's tracked item. Escape, its backdrop and its close button close it, leaving the page
 * (and its side panel) as it was. It's marked `data-task-modal`, which the page's and the side panel's own keys and
 * clicks leave alone; not `data-modal`, which the task view inside it takes as a dialog over it (and leaves its keys to).
 */
export function TaskModal({ taskId }: { taskId: string }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return
      // Leave Escape to what's being typed in, and to a dialog or menu over this one.
      const target = e.target instanceof Element ? e.target : null
      if (target?.closest("input, textarea, [role=combobox], [contenteditable]") || document.querySelector("[data-modal]")) return
      e.preventDefault()
      closeTaskModal()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])
  return (
    <div data-task-modal className="fixed inset-0 z-50 bg-black/60 backdrop-blur-[2px]" onMouseDown={(e) => e.target === e.currentTarget && closeTaskModal()}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Task"
        className="fixed inset-3 mx-auto max-w-[1400px] overflow-hidden rounded-xl border border-line bg-bg shadow-2xl shadow-black/50 narrow:inset-0 narrow:rounded-none narrow:border-0 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8"
      >
        <TaskView taskId={taskId} mode="modal" />
      </div>
    </div>
  )
}

/**
 * Opened (and shown) in In review, the task has been seen there (HE-65): it isn't marked new on the board any more. A
 * failed save is left be: the mark stays, and opening it again tries again.
 */
function useMarkSeen(task: HostTask | undefined) {
  const visible = useVisible()
  const unread = !!task && unreadInReview(task)
  const host = task?.host_id
  const id = task?.id
  useEffect(() => {
    if (!unread || !visible || host === undefined || id === undefined) return
    void runExit(mutate("tasks.update", host, { id, patch: { review_unread: false } }))
  }, [unread, visible, host, id])
}

/** A tab of the caller's own, first of the task's tabs (a learning subject's guide: HE-137). */
export interface ExtraTab {
  readonly id: string
  /** What fills the main area while it's shown. */
  readonly content: ReactNode
  /** The caller shows it (its route says so): the view is on it whatever tab was picked before. */
  readonly shown: boolean
  /** A tab was picked: the caller's own (`true`) or another. */
  readonly onPick: (own: boolean) => void
}

/**
 * `aside`: what the column beside the thread shows in place of the key items, and a tab of its own where there's no room
 * for the column (a learning subject's objectives, on the subject's page: HE-130). `extra`: a tab of the caller's.
 */
export function TaskView({ taskId, mode = "page", aside, extra }: { taskId: string; mode?: Mode; aside?: ReactNode; extra?: ExtraTab }) {
  const boardTask = useHydratedTask(useBoard((s) => s.tasks[taskId]))
  const sought = useSoughtTask(taskId, !!boardTask)
  const task = boardTask ?? sought.task
  const loaded = useBoard((s) => s.loaded)
  const project = useProject(task?.project_id)
  // HE-163: the project a project's own assistant is for (it's in no project itself).
  const ownProject = useProject(task ? assistantProjectOf(task) : null)
  const host = useHost(task?.host_id)
  const profileName = useProfileName(task)
  const layoutMode = useAtomValue(layoutModeAtom)
  const threadsMode = layoutMode === "threads"
  const agents = canRunAgents(host)
  const [rootRef, wide, width] = useWide()
  // The controls beside the title, while they fit there; else in a row of their own.
  const [titleRowRef, controlsInRow] = useControlsFit(wide, width, taskId)
  const narrow = useNarrow()
  const canMark = useCanMark(task)
  const [markErr, setMarkErr] = useState<string | null>(null)
  // 6.1: the host's terminal tools, and which of them this board has open for the task.
  const tools = useBoard((s) => (task ? s.hostSettings[task.host_id]?.terminal_tools : undefined)) ?? NO_TOOLS
  const { open: allOpen, openTool, closeTool } = useOpenTools()
  // Ending tools, stopping and starting the agent: their errors show under the header, with the marks'.
  const [, act] = useAction()
  const openIds = useMemo(() => allOpen.filter((o) => o.taskId === taskId && o.hostId === task?.host_id).map((o) => o.toolId), [allOpen, taskId, task?.host_id])
  // 6.10: the desktop view (HA-273), beside the main area, on a host whose agents may use its desktop.
  const [desktop, setDesktop] = useState(false)
  const desktopOn = useDesktopOn(task?.host_id)
  // HE-62: the task's browser beside the main area, mounted from when it's first opened, so closing it keeps the desktop
  // app's page; one of it and the desktop view at a time.
  const [browser, setBrowser] = useState(false)
  // The task whose pane stays mounted while closed: only one the user opened it on, never one viewed after.
  const [keptFor, setKeptFor] = useState<string | null>(null)
  const [share, splitter] = useBrowserShare()
  // 6.6: the task's workflow runs.
  const workflows = useWorkflowRuns(task)
  // The opening tab is picked when the task opens (or once it's loaded), not again as its status moves on.
  const found = !!task
  const [picked, setTab] = useState<Tab>(() => openingTab(task))
  // The caller's tab while its route shows it; else the tab picked here.
  const tab = extra?.shown === true ? extra.id : picked
  // Terminals are mounted from their first visit on, so switching tabs keeps the connection.
  const [mounted, setMounted] = useState<Tab[]>([])
  const [shownFor, setShownFor] = useState({ taskId, found })
  if (shownFor.taskId !== taskId || shownFor.found !== found) {
    setShownFor({ taskId, found })
    setTab(openingTab(board.get().tasks[taskId] ?? sought.task))
    setMounted([])
    if (shownFor.taskId !== taskId) setMarkErr(null)
  } else if (isTerminalTab(tab) && !mounted.includes(tab)) setMounted([...mounted, tab])
  // A tool taken out of the host's settings: end what's left of it. Only against the host's own current list, which the
  // board has while the host is connected (a disconnected host's tools aren't gone).
  const connected = host?.connected
  const hostTools = connected ? tools : undefined
  useEffect(() => {
    if (!task || !hostTools) return
    for (const id of openIds)
      if (!hostTools.some((t) => t.id === id)) {
        void act(mutate("terminal.kill", task.host_id, { task_id: task.id, tool: id }))
        closeTool({ hostId: task.host_id, taskId: task.id, toolId: id })
      }
  }, [task, hostTools, openIds, act, closeTool])
  // A subagent's thread stays shown while the task is open: closing it (or opening another) goes back to the main thread.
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
  // A reviewer's, summarizer's or workflow step's thread has a view of its own, beside the review it's working on.
  if (task.kind === "review") return <ReviewThreadView thread={task} mode={mode} />
  // A group or scratch task works in no repository, so it has no changes of its own; nor does one
  // that makes only its documents. Each of a task's labels has a tab for its document, first, on a task that has one:
  // they're published with the docs server now (HE-122), so only older tasks have them, to read.
  const group = isGroupTask(task) ? (task.group_name ?? undefined) : undefined
  const scratch = isScratch(task)
  // The profile's assistant: no repository either, and it opens on a page of its own. Its routines' threads work in
  // its workspace, with no repository.
  const assistant = isAssistant(task)
  const routine = isRoutine(task)
  // The profile's pens thread, and each pen's own: conversations in no repository, like the assistant. HE-105: a stack's
  // own thread is a conversation too, with no changes of its own.
  const pensThread = isPenThreads(task) || isStackThread(task)
  // HE-130: a learning subject's thread is a conversation too, in its own folder, reached from its project's Learn page,
  // or (HE-135: a subject of no project) its profile's.
  const learning = isLearningThread(task)
  // One in no project is on its profile's board (a scratch task can be in a project).
  const profileScratch = scratch && !task.project_id
  const labels = task.document_at ? taskLabels(task) : []
  const docsOnly = documentsOnly(task)
  const tabs: Tab[] = [
    ...(extra === undefined ? [] : [extra.id]),
    ...labels,
    ...(group !== undefined || scratch || assistant || routine || pensThread || learning || docsOnly ? ["thread"] : ["thread", "changes", "code"]),
  ]
  // The aside's own tab, where there's no room for its column.
  if (aside !== undefined && !wide) tabs.push("objectives")
  // 6.7: the assistant's morning brief, its memory files and routines; a project's (HE-163) has its memory, the brief and
  // the routines being the profile's assistant's.
  const projectAssistant = task.kind === "task" ? assistantProjectOf(task) : null
  if (assistant) tabs.push(...(projectAssistant === null ? (["brief", "memory", "routines"] as const) : (["memory"] as const)))
  // A project that uses workflows has no reviews of the board's (HA-277): a workflow's steps add their own tabs (a
  // Review one, say). Unless one of the board's is still running, from before it switched.
  const boardReviews = !project?.use_workflows || task.review?.state === "running"
  const reviews = task.kind === "task" && group === undefined && !docsOnly && !scratch && !assistant && !routine && !pensThread && !learning && boardReviews
  if (reviews) tabs.push("review")
  // HE-55: once there's a summary, or a review that passed to summarise, it shows folded at the bottom of the thread.
  const summaries = reviews && (task.summaries.length > 0 || task.review?.state === "passed")
  // A tab for each the task's workflow steps show their output in.
  if (task.kind === "task") tabs.push(...workflowTabs(workflows).map(workflowTab))
  // 6.7: the assistant's action log: what its approval rules asked about or blocked.
  if (assistant) tabs.push("actions")
  // HE-31: the task's title, description and everything set by hand, last as it's the least used. The column beside the
  // other tabs has only the key items (view/details/KeyItems.tsx).
  tabs.push("terminal", "details")
  // A label taken off shows the thread instead; so does a tab this task hasn't got (review, a workflow's). A
  // terminal tool's tab is the tools' own.
  const shown = (isLabel(tab) && !labels.includes(tab)) || (!tabs.includes(tab) && !tab.startsWith("tool:")) ? "thread" : tab
  const docShown = labels.find((l) => l === shown)
  const key = `${keyPrefix(task, project)}-${task.number}`
  // A terminal needs the room: from the side panel it expands into the dialog.
  const selectTab = (t: Tab) => {
    if (isTerminalTab(t) && mode === "panel") setPanelExpanded(true)
    if (extra !== undefined) extra.onPick(t === extra.id)
    if (t !== extra?.id) setTab(t)
  }
  const showTool = (t: TerminalTool) => {
    openTool({ hostId: task.host_id, taskId: task.id, toolId: t.id })
    selectTab(toolTab(t.id))
  }
  const endTool = (t: TerminalTool) => {
    void act(mutate("terminal.kill", task.host_id, { task_id: task.id, tool: t.id }))
    closeTool({ hostId: task.host_id, taskId: task.id, toolId: t.id })
    setMounted((m) => m.filter((x) => x !== toolTab(t.id)))
    if (tab === toolTab(t.id)) setTab("thread")
  }
  // From another board (a group's or profile's), its own board opens with this task still beside it.
  // In thread-first mode, clicking a task's project filters the thread inbox to that project.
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

  const paneKey = task ? `${task.host_id}:${task.id}` : null
  const browserMounted = browser || (keptFor !== null && keptFor === paneKey)
  const closeBrowser = () => {
    setBrowser(false)
    setKeptFor(paneKey)
  }

  // 6.10: it needs the room.
  const toggleDesktop = () => {
    if (!desktop && mode === "panel") setPanelExpanded(true)
    // Only a browser that was open stays mounted (closed) for the task: opening the desktop view mounts none.
    if (!desktop && browser) closeBrowser()
    setDesktop(!desktop)
  }
  const toggleBrowser = () => {
    if (!browser && mode === "panel") setPanelExpanded(true)
    if (!browser) setDesktop(false)
    setBrowser(!browser)
    setKeptFor(paneKey)
  }

  // Errors show under the header, with the marks'.
  const runShowing = <A, E>(what: string, effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => {
    setMarkErr(null)
    void act(effect).then((exit) => {
      const err = exitError(exit)
      if (err !== null) setMarkErr(`${what}: ${err}`)
    })
  }
  const stop = () => runShowing("Couldn't stop the agent", mutate("tasks.stop", task.host_id, { id: task.id }))

  // Starts or stops the agent: last of the controls, or on a phone in the title row, where it isn't scrolled off with them.
  // Stopping the task also stops its review, summaries and workflows, so it can be stopped while only those run.
  const reviewing = task.review?.state === "running" || task.summaries.some((s) => s.state === "running") || workflowRunning(workflows)
  const run =
    task.running || reviewing ? (
      <Button
        size="sm"
        onClick={stop}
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
    ) : (
      !task.session_id &&
      agents &&
      !assistant &&
      !routine &&
      !pensThread &&
      !learning && (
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
      )
    )

  // The column beside the main area. A document, the changes' panels, the code and the terminals get the room; so do the
  // desktop, the browser, the memory and the brief.
  const side =
    wide &&
    !desktop &&
    !browser &&
    !docShown &&
    shown !== "changes" &&
    shown !== "code" &&
    shown !== "memory" &&
    shown !== "brief" &&
    shown !== extra?.id &&
    !isTerminalTab(tab)
  const keyItems = side && shown !== "details" && !pensThread

  const canSettle = canMark && task.kind === "task" && !assistant && !routine && !pensThread && !learning && !task.parent_id
  const onSettledChange = (settled: boolean) => {
    if (!settled || !threadsMode || mode !== "page") return
    const state = board.get()
    const profileIds = new Set(
      profileName ? state.profiles.filter((p) => p.name === profileName).map((p) => `${p.host_id}:${p.id}`) : [`${task.host_id}:${task.profile_id}`],
    )
    const scoped = profileInboxTasks(Object.values(state.tasks), profileIds)
    const projectFilter = registry.get(inboxProjectAtom(profileName ?? ""))
    const sort = registry.get(inboxSortAtom)
    const buckets = partitionInbox(scoped, {
      now: nowMillis(),
      sort,
      projectFilter,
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
      {/* HE-112: the subagents are in the key items' column where it's shown. */}
      {!keyItems && <AgentsPill task={task} onReveal={() => setTab("thread")} />}
      <ContextPill task={task} />
      {/* On a phone, tighter, so every tab (Code too, HE-79) fits its width. */}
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
              onClick={() => showTool(t)}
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
        {/* A phone's row scrolls sideways, with the tabs first (and Start or Stop in the row above), fading out at the edge. */}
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
        {/* Too narrow for both: the desktop or the browser takes the main area's place. */}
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
            <DesktopPane key={`${task.host_id}:${task.id}`} task={task} onClose={() => setDesktop(false)} />
          </div>
        )}
        {browserMounted && (
          <>
            {browser && wide && splitter}
            {/* Closed, the desktop app's page is kept off-screen at a page's size rather than with display: none, so it
                still draws for the agent (Electron's advice for a <webview>). */}
            <div
              className={clsx("min-w-0", browser ? (wide ? "shrink-0" : "flex-1") : "pointer-events-none fixed top-0 -left-[300vw] h-[800px] w-[1280px]")}
              aria-hidden={!browser}
              style={browser && wide ? { width: `${share * 100}%` } : undefined}
            >
              <BrowserPane key={`${task.host_id}:${task.id}`} task={task} visible={browser} onClose={closeBrowser} />
            </div>
          </>
        )}
        {/* Beside the Details tab, the rest of the details; beside the others, the key items (a pens thread has none). */}
        {side &&
          (shown === "details" ? (
            <DetailsSide key={task.id} task={task} mode={mode} className={SIDE} />
          ) : (
            keyItems &&
            (aside !== undefined ? (
              // The agent's todo list and subagents first, as the key items have them (the header leaves its Agents pill to the column).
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
