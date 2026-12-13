import { useAtom } from "@effect/atom-react"
import { clsx } from "clsx"
import { Plus, Search, Settings, Star, X } from "lucide-react"
import { useCallback, useMemo, useState } from "react"
import { createPortal } from "react-dom"
import type { HostProject as Project } from "@huntaway/client"
import { useDrawer } from "../../narrow"
import { taskCompareUrl, type Route } from "../../router"
import { PROJECT_SEARCH_CHORD, useShortcutKeys } from "../../shortcuts"
import { useBoard } from "../../state/board"
import { inboxProjectAtom, layoutModeAtom, type LayoutMode } from "../../state/prefs"
import { registry } from "../../state/registry"
import { navigate, usePanel } from "../../state/route"
import { profileNames, scratchHost } from "../boardHelpers"
import { ArchiveProjectModal } from "../settings/ArchivedProjects"
import { NewProjectModal } from "../settings/NewProjectModal"
import { ReloadButton, UpdateButton } from "../settings/Server"
import { UsagePanel } from "../settings/Usage"
import { useReminderClock } from "../task/Reminders"
import { ContextMenu, IconButton } from "../ui"
import { NewTaskModal } from "./NewTaskModal"
import { PROJECT_KEY } from "./newTask/useNewTask"
import { ProjectSearchModal } from "./ProjectSearchModal"
import { AssistantEntry, LayoutModeToggle, LearnEntry, NavItem, PluginEntries, ProfileNav, SidebarHeader } from "./sidebar/Chrome"
import { NO_PROJECT_FILTER, partitionInbox, profileInboxTasks } from "./sidebar/inboxModel"
import { MarkedTasks } from "./sidebar/MarkedTasks"
import { HostProjects, ProjectRow, type RowProps } from "./sidebar/ProjectTree"
import { useActiveProfile, useProfileOf, useProjectLists, useProjectMarks, useSidebarActions, useSidebarStats } from "./sidebar/sidebarState"
import { ThreadSidebar } from "./sidebar/ThreadSidebar"
import { PromptModal } from "./TitleModal"
import { usePageShortcuts } from "./usePageShortcuts"

export function Sidebar({ route, drawer }: { route: Route; drawer?: boolean | undefined }) {
  const profiles = useBoard((s) => s.profiles)
  const hosts = useBoard((s) => s.hosts)
  const projects = useBoard((s) => s.projects)
  const hostSettings = useBoard((s) => s.hostSettings)
  const tasks = useBoard((s) => s.tasks)
  const connected = useBoard((s) => s.connected)
  const loaded = useBoard((s) => s.loaded)
  const panel = usePanel()
  const keys = useShortcutKeys()
  const [mode, setMode] = useAtom(layoutModeAtom)
  const [searchingProjects, setSearchingProjects] = useState(false)
  const [creatingTask, setCreatingTask] = useState<null | "shortcut" | "threadsButton">(null)
  const [adding, setAdding] = useState(false)
  const marks = useProjectMarks()
  const { hidden, showHidden, setShowHidden, isPinned, isFavorite } = marks
  const profileOf = useProfileOf(profiles)
  const stats = useSidebarStats(tasks, profileOf)

  const routeTask = route.name === "task" ? tasks[route.taskId] : undefined
  const activeProject = "projectId" in route ? route.projectId : routeTask?.project_id
  const names = profileNames(profiles)
  const taskList = useMemo(() => Object.values(tasks), [tasks])
  const { active, switchTo } = useActiveProfile({
    route,
    routeTask,
    names,
    profiles,
    projects,
    taskList,
    tasksById: tasks,
    profileOf,
    isPinned,
    threadsMode: mode === "threads",
  })
  const activeProfileIds = useMemo(
    () => new Set(active ? profiles.filter((p) => p.name === active).map((p) => `${p.host_id}:${p.id}`) : []),
    [profiles, active],
  )
  const globalTargets = useMemo(() => {
    const connectedIds = new Set(hosts.filter((h) => h.connected).map((h) => h.id))
    const list = projects.filter((p) => activeProfileIds.has(`${p.host_id}:${p.profile_id}`) && connectedIds.has(p.host_id))
    if (activeProject && !list.some((p) => p.id === activeProject)) {
      const current = projects.find((p) => p.id === activeProject && connectedIds.has(p.host_id))
      if (current) return [current, ...list]
    }
    return list
  }, [projects, hosts, activeProfileIds, activeProject])
  const globalScratch = useMemo(() => (active ? scratchHost(active, { profiles, hosts, hostSettings }) : null), [active, profiles, hosts, hostSettings])
  const canGlobalAdd = loaded && (globalTargets.length > 0 || globalScratch !== null)

  const openProjectSearch = useCallback(() => setSearchingProjects(true), [])
  const openGlobalNewTask = useCallback(() => {
    if (canGlobalAdd) setCreatingTask("shortcut")
  }, [canGlobalAdd])
  const openThreadsNewTask = useCallback(() => {
    if (canGlobalAdd) setCreatingTask("threadsButton")
  }, [canGlobalAdd])

  usePageShortcuts(active, switchTo, { onProjectSearch: openProjectSearch, onNewTask: openGlobalNewTask })
  const [inboxProject, setInboxProject] = useAtom(inboxProjectAtom(active ?? ""))
  const inboxScoped = useMemo(() => profileInboxTasks(taskList, activeProfileIds), [taskList, activeProfileIds])
  const inboxNow = useReminderClock(inboxScoped)
  const inboxStats = useMemo(() => {
    const b = partitionInbox(inboxScoped, { now: inboxNow, sort: "priority", projectFilter: null, search: "", projectOf: () => undefined })
    return { count: b.active.length, attention: b.active.filter((t) => t.status === "needs_attention").length }
  }, [inboxScoped, inboxNow])

  const onSwitchMode = useCallback(
    (next: LayoutMode) => {
      if (next === mode) return
      setMode(next)
      if (next === "threads") {
        if (panel?.taskId) navigate(panel.compare === true ? taskCompareUrl(panel.taskId) : { name: "task", taskId: panel.taskId })
        else if (route.name === "board") {
          const p = projects.find((x) => x.id === route.projectId)
          if (p) setInboxProject(`${p.host_id}:${p.id}`)
        }
      } else if (route.name === "task") {
        const filtered = inboxProject ? projects.find((p) => `${p.host_id}:${p.id}` === inboxProject || p.id === inboxProject) : undefined
        if (filtered) navigate({ name: "board", projectId: filtered.id })
        else if (active !== undefined) navigate({ name: "profile", profile: active })
        else if (routeTask?.project_id) navigate({ name: "board", projectId: routeTask.project_id })
      }
    },
    [mode, setMode, panel, route, projects, setInboxProject, inboxProject, active, routeTask],
  )

  const { shown, favoriteList, groups, grouped } = useProjectLists({ hosts, projects, taskList, active, profileOf, marks })
  const { collapsed, setCollapsedGroup, naming, setNaming, groupErr, setGroupErr, saveName, menu, setMenu, archiving, setArchiving, projectMenu, groupMenu } =
    useSidebarActions({ route, projects, names, marks })
  const learnProject = route.name === "learn" ? route.projectId : null
  const assistantProject = route.name === "projectAssistant" ? route.projectId : null
  const row: RowProps = { stats: stats.by, hosts, grouped, active, activeProject, learnProject, assistantProject, profileOf, isPinned, isFavorite, projectMenu }

  const onPickProject = useCallback(
    (project: Project, opts?: { openBoard?: boolean }) => {
      useDrawer.getState().setOpen(false)
      if (mode === "threads" && !opts?.openBoard) {
        const owner = profileOf(project) ?? active
        if (owner !== undefined) registry.set(inboxProjectAtom(owner), `${project.host_id}:${project.id}`)
        navigate({ name: "board", projectId: project.id })
        return
      }
      if (mode === "threads" && opts?.openBoard) onSwitchMode("kanban")
      navigate({ name: "board", projectId: project.id })
    },
    [mode, profileOf, active, onSwitchMode],
  )

  const routeProjectTarget = activeProject ? globalTargets.find((p) => p.id === activeProject) : undefined
  const filteredInboxTarget =
    mode === "threads" && inboxProject && inboxProject !== NO_PROJECT_FILTER
      ? globalTargets.find((p) => `${p.host_id}:${p.id}` === inboxProject || p.id === inboxProject)
      : undefined
  const lastUsedTarget = globalTargets.length > 1 ? globalTargets.find((p) => p.id === localStorage.getItem(PROJECT_KEY)) : undefined
  const modalInitialProject =
    creatingTask === "threadsButton"
      ? (filteredInboxTarget ?? lastUsedTarget ?? globalTargets[0])
      : (routeProjectTarget ?? filteredInboxTarget ?? lastUsedTarget ?? globalTargets[0])
  const modalPreferInitial =
    creatingTask === "threadsButton" ? filteredInboxTarget !== undefined : routeProjectTarget !== undefined || filteredInboxTarget !== undefined

  const globalModals = (
    <>
      {searchingProjects && (
        <ProjectSearchModal
          projects={projects}
          hosts={hosts}
          activeProfile={active}
          activeProject={activeProject}
          profileCount={names.length}
          mode={mode}
          stats={stats.by}
          profileOf={profileOf}
          marks={marks}
          onPick={onPickProject}
          onClose={() => setSearchingProjects(false)}
        />
      )}
      {adding && <NewProjectModal profile={active} onClose={() => setAdding(false)} />}
      {creatingTask !== null &&
        canGlobalAdd &&
        createPortal(
          <NewTaskModal
            project={modalInitialProject}
            projects={globalTargets.length > 1 || globalScratch ? globalTargets : undefined}
            scratch={globalScratch}
            preferInitial={modalPreferInitial}
            autoOpenProject
            status="todo"
            onClose={() => setCreatingTask(null)}
            onCreated={(made) => {
              if (mode === "threads" && made[0]) navigate({ name: "task", taskId: made[0].id })
            }}
          />,
          document.body,
        )}
    </>
  )

  if (mode === "threads") {
    return (
      <>
        <ThreadSidebar
          route={route}
          drawer={drawer}
          names={names}
          active={active}
          switchTo={switchTo}
          profileOf={profileOf}
          mode={mode}
          onSwitchMode={onSwitchMode}
          onOpenProjectSearch={openProjectSearch}
          canAddTask={canGlobalAdd}
          onNewTask={openThreadsNewTask}
          onAddProject={() => setAdding(true)}
        />
        {globalModals}
      </>
    )
  }

  return (
    <aside className={clsx("flex h-full shrink-0 flex-col border-r border-line bg-panel", drawer ? "w-full" : "w-60")}>
      <SidebarHeader connected={connected} drawer={drawer} />
      <div className="px-2 pb-2.5">
        <LayoutModeToggle mode={mode} onChange={onSwitchMode} inboxCount={inboxStats.count} attentionCount={inboxStats.attention} />
      </div>
      {active && (
        <div className="px-2 pb-3 empty:hidden">
          <AssistantEntry route={route} profile={active} />
        </div>
      )}
      <ProfileNav route={route} names={names} active={active} switchTo={switchTo} byProfile={stats.byProfile} setMenu={setMenu} />

      <div className="mt-4 min-h-0 flex-1 overflow-y-auto px-2">
        <div className="space-y-0.5 pb-3 empty:hidden">
          <PluginEntries route={route} />
          <LearnEntry route={route} profile={active} />
        </div>
        <MarkedTasks route={route} />
        {favoriteList.length > 0 && (
          <div className="pb-3">
            <div className="flex h-6 items-center gap-1.5 px-2 pb-1 text-[11px] font-semibold tracking-wide text-faint uppercase">
              <Star size={11} className="shrink-0" />
              Favorites
            </div>
            <div role="group" aria-label="Favorites" className="space-y-0.5">
              {favoriteList.map((p) => (
                <div key={`${p.host_id}:${p.id}`} className="flex">
                  <ProjectRow p={p} {...row} />
                </div>
              ))}
            </div>
          </div>
        )}
        <div className="flex items-center gap-0.5 px-2 pb-1">
          <span className="min-w-0 truncate text-[11px] font-semibold tracking-wide text-faint uppercase">
            Projects
            {names.length > 1 && active && (
              <span className="font-normal tracking-normal normal-case" title={`${active}'s projects, and the pinned ones`}>
                {" · "}
                <span className="text-accent">{active}</span>
              </span>
            )}
          </span>
          <IconButton
            className="ml-auto h-6 w-6"
            title={`Search projects (${keys["project.search"]} or ${PROJECT_SEARCH_CHORD})`}
            aria-label="Search projects"
            onClick={openProjectSearch}
          >
            <Search size={13} />
          </IconButton>
          <IconButton className="h-6 w-6" title="Add project" onClick={() => setAdding(true)}>
            <Plus size={14} />
          </IconButton>
        </div>
        <div className="space-y-0.5">
          {groups.map((group) => (
            <HostProjects
              key={group.host.id}
              group={group}
              route={route}
              hidden={hidden}
              showHidden={showHidden}
              setShowHidden={setShowHidden}
              collapsed={collapsed}
              setCollapsedGroup={setCollapsedGroup}
              groupMenu={groupMenu}
              row={row}
            />
          ))}
          {groupErr && (
            <div className="flex items-start gap-1 px-2.5 py-1 text-[11.5px] text-red-400">
              <span className="min-w-0 flex-1">{groupErr}</span>
              <IconButton className="h-5 w-5" title="Dismiss" onClick={() => setGroupErr(null)}>
                <X size={12} />
              </IconButton>
            </div>
          )}
          {shown.length === 0 && (
            <div className="w-full rounded-md border border-dashed border-line px-3 py-3 text-center text-[12px] text-faint">
              {projects.length === 0 ? "No projects yet" : `No projects in ${active ?? "this profile"} yet`}
            </div>
          )}
        </div>
      </div>

      <UsagePanel profile={active} />
      <div className="border-t border-line p-2">
        <UpdateButton />
        <ReloadButton />
        <NavItem active={route.name === "settings"} onClick={() => navigate({ name: "settings" })} icon={<Settings size={15} />}>
          Settings
        </NavItem>
      </div>
      {menu && <ContextMenu x={menu.x} y={menu.y} title={menu.title} items={menu.items} onClose={() => setMenu(null)} />}
      {archiving && <ArchiveProjectModal project={archiving} onClose={() => setArchiving(null)} />}
      {naming && (
        <PromptModal title={naming.title} initial={naming.initial} placeholder="Group name" maxLength={100} onClose={() => setNaming(null)} onSave={saveName} />
      )}
      {globalModals}
    </aside>
  )
}
