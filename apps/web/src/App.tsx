import { useAtomMount, useAtomValue } from "@effect/atom-react"
import { assistantProjectOf, isAssistant, isGroupTask, isLearningThread, isRoutine } from "@huntaway/client"
import { clsx } from "clsx"
import { Effect } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { Loader2 } from "lucide-react"
import { lazy, Suspense, useEffect, useRef } from "react"
import { activeProfile, loadActiveProfile } from "./activeProfile"
import { Board, GroupBoard, ProfileBoard } from "./components/board/Board"
import { profileNames, useProfileName } from "./components/boardHelpers"
import { ChunkBoundary, ChunkError } from "./components/layout/ChunkError"
import { RehearsalBanner } from "./components/layout/RehearsalBanner"
import { Sidebar } from "./components/layout/Sidebar"
import { ThreadWorkspace } from "./components/layout/ThreadWorkspace"
import { UnhandledErrors } from "./components/layout/UnhandledErrors"
import { DragStrip } from "./components/layout/WindowControls"
import { TokenScreen } from "./components/settings/TokenScreen"
import { startToolKeepalive } from "./components/task/terminalTools"
import { markdownViewAtom } from "./components/task/thread/Markdown"
import { useDrawer, useNarrow } from "./narrow"
import { boardTaskUrl, groupTaskUrl, hasPanel, href, profileTaskUrl, taskCompareUrl } from "./router"
import { deletedTasksAtom, useBoard } from "./state/board"
import { layoutModeAtom } from "./state/prefs"
import { navigate, useCompareFlag, usePanel, useRoute, useTaskModal } from "./state/route"

const CompareView = lazy(() => import("./components/changes/Compare").then((m) => ({ default: m.CompareView })))
const Settings = lazy(() => import("./components/settings/Settings").then((m) => ({ default: m.Settings })))
const ProjectSettings = lazy(() => import("./components/settings/project/ProjectSettings").then((m) => ({ default: m.ProjectSettings })))
const Analytics = lazy(() => import("./components/settings/Analytics").then((m) => ({ default: m.Analytics })))
const Guide = lazy(() => import("./components/settings/Guide").then((m) => ({ default: m.Guide })))
const HostPage = lazy(() => import("./components/settings/HostPage").then((m) => ({ default: m.HostPage })))
const Onboarding = lazy(() => import("./components/settings/Onboarding").then((m) => ({ default: m.Onboarding })))
const AssistantPage = lazy(() => import("./components/task/AssistantPage").then((m) => ({ default: m.AssistantPage })))
const ProjectAssistantPage = lazy(() => import("./components/task/ProjectAssistantPage").then((m) => ({ default: m.ProjectAssistantPage })))
const PluginPage = lazy(() => import("./components/plugins/PluginPage").then((m) => ({ default: m.PluginPage })))
const ProjectLearnPage = lazy(() => import("./components/learning/LearnPage").then((m) => ({ default: m.ProjectLearnPage })))
const ProfileLearnPage = lazy(() => import("./components/learning/LearnPage").then((m) => ({ default: m.ProfileLearnPage })))
const SubjectPage = lazy(() => import("./components/learning/SubjectPage").then((m) => ({ default: m.SubjectPage })))
const GalleryPage = lazy(() => import("./components/images/GalleryPage").then((m) => ({ default: m.GalleryPage })))
const taskViewsAtom = Atom.make(Effect.promise(() => import("./components/task/TaskView"))).pipe(Atom.keepAlive)

export function App() {
  const authed = useBoard((s) => s.authed)
  const profiles = useBoard((s) => s.profiles)
  const loaded = useBoard((s) => s.loaded)
  const route = useRoute()
  const panel = usePanel()
  const compareFlag = useCompareFlag()
  const modal = useTaskModal()
  const threadsMode = useAtomValue(layoutModeAtom) === "threads"
  const viewsResult = useAtomValue(taskViewsAtom)
  const views = AsyncResult.getOrElse(viewsResult, () => undefined)
  const viewsFailed = AsyncResult.isFailure(viewsResult)
  useAtomMount(markdownViewAtom)
  const routeTask = useBoard((s) => (route.name === "task" ? s.tasks[route.taskId] : undefined))
  const deletedTasks = useAtomValue(deletedTasksAtom)
  const narrow = useNarrow()
  const drawerOpen = useDrawer((d) => d.open)

  useEffect(() => {
    if (authed) startToolKeepalive()
  }, [authed])

  const homeProfile = activeProfile(profileNames(profiles), loadActiveProfile())
  useEffect(() => {
    if (route.name === "home" && homeProfile !== undefined && loaded) navigate(`/profile/${encodeURIComponent(homeProfile)}`, { replace: true })
  }, [route.name, homeProfile, loaded])

  const routeGroup = routeTask && isGroupTask(routeTask) ? (routeTask.group_name ?? undefined) : undefined
  const routeProfile = useProfileName(routeTask)

  useEffect(() => {
    if (!routeTask) return
    const assistantProject = assistantProjectOf(routeTask)
    if (assistantProject !== null) return navigate(href({ name: "projectAssistant", projectId: assistantProject }), { replace: true })
    if (isAssistant(routeTask)) {
      if (routeProfile !== undefined) navigate(`/assistant/${encodeURIComponent(routeProfile)}`, { replace: true })
      return
    }
    if (isRoutine(routeTask)) return
    if (isLearningThread(routeTask) && routeTask.learning_subject_id) {
      if (routeTask.project_id)
        return navigate(href({ name: "learn", projectId: routeTask.project_id, subject: routeTask.learning_subject_id }), { replace: true })
      if (routeProfile !== undefined)
        return navigate(href({ name: "profileLearn", profile: routeProfile, subject: routeTask.learning_subject_id }), { replace: true })
      return
    }
    if (threadsMode) return
    if (routeGroup !== undefined) return navigate(groupTaskUrl(routeTask.host_id, routeGroup, routeTask.id), { replace: true })
    if (routeTask.kind === "task" && !routeTask.project_id && routeProfile !== undefined)
      return navigate(profileTaskUrl(routeProfile, routeTask.id), { replace: true })
    if (routeTask.project_id) navigate(boardTaskUrl(routeTask.project_id, routeTask.id), { replace: true })
  }, [routeTask, routeGroup, routeProfile, threadsMode])

  const seenRouteTask = useRef<{ readonly id: string; readonly profile: string | undefined } | null>(null)
  const routeTaskId = route.name === "task" ? route.taskId : null
  const routeTaskGone = routeTaskId !== null && (routeTask === undefined || deletedTasks.includes(routeTaskId))
  useEffect(() => {
    if (routeTaskId === null) {
      seenRouteTask.current = null
      return
    }
    if (!routeTaskGone) {
      seenRouteTask.current = { id: routeTaskId, profile: routeProfile }
      return
    }
    if (!threadsMode || !loaded) return
    const wasThis = seenRouteTask.current?.id === routeTaskId
    if (wasThis || deletedTasks.includes(routeTaskId)) {
      const target = (wasThis ? seenRouteTask.current?.profile : undefined) ?? homeProfile
      if (target !== undefined) navigate({ name: "profile", profile: target }, { replace: true })
    }
  }, [threadsMode, loaded, routeTaskId, routeTaskGone, routeProfile, deletedTasks, homeProfile])

  const panelTask = panel?.taskId
  const panelCompare = panel?.compare === true
  const panelOnBoard = hasPanel(route)
  useEffect(() => {
    if (threadsMode && panelOnBoard && panelTask !== undefined)
      navigate(panelCompare ? taskCompareUrl(panelTask) : href({ name: "task", taskId: panelTask }), { replace: true })
  }, [threadsMode, panelOnBoard, panelTask, panelCompare])

  const page = `${route.name}:${"profile" in route ? route.profile : ""}:${"projectId" in route ? route.projectId : ""}:${"taskId" in route ? route.taskId : ""}`
  useEffect(() => useDrawer.getState().setOpen(false), [page, panelTask, narrow])
  useEffect(() => {
    if (!drawerOpen) return undefined
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector("[data-modal], [data-task-modal]")) useDrawer.getState().setOpen(false)
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [drawerOpen])

  if (authed === false || authed === null)
    return (
      <>
        <DragStrip />
        {authed === false ? <TokenScreen /> : <LoadingScreen text="Loading the board…" />}
      </>
    )
  if (profiles.length === 0)
    return (
      <>
        {route.name !== "settings" && <DragStrip />}
        {!loaded ? (
          <LoadingScreen text="Loading the board…" />
        ) : (
          <ChunkBoundary resetKey={route.name}>
            <Suspense fallback={<LoadingScreen />}>{route.name === "settings" ? <Settings tab={route.tab} /> : <Onboarding />}</Suspense>
          </ChunkBoundary>
        )}
      </>
    )

  return (
    <div className="flex h-full flex-col">
      <RehearsalBanner />
      <div className="relative flex min-h-0 flex-1">
        {narrow ? (
          <>
            {drawerOpen && <div className="absolute inset-0 z-40 bg-black/60" onClick={() => useDrawer.getState().setOpen(false)} />}
            <div
              inert={!drawerOpen}
              className={clsx(
                "absolute inset-y-0 left-0 z-40 w-[min(85%,300px)] shadow-2xl shadow-black/50 transition-[translate,visibility] duration-200",
                !drawerOpen && "invisible -translate-x-full",
              )}
            >
              <Sidebar route={route} drawer />
            </div>
          </>
        ) : (
          <Sidebar route={route} />
        )}
        <div className="relative min-w-0 flex-1">
          <div className="h-full min-w-0">
            <ChunkBoundary resetKey={page}>
              <Suspense fallback={<LoadingScreen />}>
                {route.name === "profile" &&
                  (threadsMode ? (
                    <ThreadWorkspace key={route.profile} profile={route.profile} />
                  ) : (
                    <ProfileBoard key={route.profile} profile={route.profile} />
                  ))}
                {route.name === "board" &&
                  (threadsMode ? <ThreadWorkspace key={route.projectId} projectId={route.projectId} /> : <Board projectId={route.projectId} />)}
                {route.name === "group" &&
                  (threadsMode ? <ThreadWorkspace key={`${route.hostId}:${route.group}`} /> : <GroupBoard hostId={route.hostId} group={route.group} />)}
                {route.name === "task" && (views ? <views.TaskView taskId={route.taskId} /> : viewsFailed ? <ChunkError /> : <LoadingScreen />)}
                {route.name === "assistant" && <AssistantPage key={route.profile} profile={route.profile} />}
                {route.name === "projectAssistant" && <ProjectAssistantPage key={route.projectId} projectId={route.projectId} />}
                {route.name === "projectSettings" && <ProjectSettings key={route.projectId} projectId={route.projectId} tab={route.tab} />}
                {route.name === "settings" && <Settings tab={route.tab} />}
                {route.name === "analytics" && <Analytics profile={route.profile ?? null} />}
                {route.name === "guide" && <Guide page={route.page} />}
                {route.name === "host" && <HostPage key={route.hostId} hostId={route.hostId} />}
                {route.name === "plugin" && <PluginPage key={route.plugin} route={route} />}
                {route.name === "images" && <GalleryPage key={route.projectId} projectId={route.projectId} />}
                {route.name === "learn" &&
                  (route.subject === undefined ? (
                    <ProjectLearnPage key={route.projectId} projectId={route.projectId} />
                  ) : (
                    <SubjectPage key={route.subject} projectId={route.projectId} subjectId={route.subject} guide={route.guide} />
                  ))}
                {route.name === "profileLearn" &&
                  (route.subject === undefined ? (
                    <ProfileLearnPage key={route.profile} profile={route.profile} />
                  ) : (
                    <SubjectPage key={route.subject} profile={route.profile} subjectId={route.subject} guide={route.guide} />
                  ))}
              </Suspense>
            </ChunkBoundary>
          </div>
          {!threadsMode && panel && hasPanel(route) && views && <views.TaskPanel panel={panel} />}
        </div>
        {((!threadsMode && panel?.compare === true && hasPanel(route)) || (route.name === "task" && compareFlag)) && (
          <ChunkBoundary resetKey={route.name === "task" ? route.taskId : (panel?.taskId ?? "")}>
            <Suspense fallback={null}>
              <CompareView taskId={route.name === "task" ? route.taskId : (panel?.taskId ?? "")} />
            </Suspense>
          </ChunkBoundary>
        )}
        {modal !== null && views && <views.TaskModal key={modal} taskId={modal} />}
        {viewsFailed && route.name !== "task" && ((panel && hasPanel(route)) || modal !== null) && <ChunkError floating />}
        <UnhandledErrors />
      </div>
    </div>
  )
}

function LoadingScreen({ text = "Loading…" }: { text?: string }) {
  return (
    <div className="animate-fade-in-late flex h-full items-center justify-center gap-2 text-[13px] text-muted" role="status">
      <Loader2 size={14} className="animate-spin text-accent" /> {text}
    </div>
  )
}
