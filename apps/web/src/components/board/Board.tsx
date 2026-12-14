import { useAtom } from "@effect/atom-react"
import { clsx } from "clsx"
import { Effect } from "effect"
import { Bot, Folder, FolderGit2, Images, Settings2 } from "lucide-react"
import { useCallback, useMemo, useState, type ReactNode } from "react"
import { hostHas, isArchived, isAssistants, isLearningThread, isPenThreads, needsWorktreeSetup, type HostTask as Task } from "@huntaway/client"
import { Capability } from "@huntaway/contracts"
import { groupProjects, groupTasks } from "../../projectGroups"
import { useBoard } from "../../state/board"
import { penCollapsedAtom, penTabAtom } from "../../state/prefs"
import { navigate } from "../../state/route"
import { scratchHost, useHost, useShallow } from "../boardHelpers"
import { WindowControlsSpace } from "../layout/WindowControls"
import { WorktreeSetup } from "../task/WorktreeSetup"
import { IconButton, MenuButton, useClock } from "../ui"
import { ACTIVE_VIEW, canPen, inTab, isPenView, moveToPen, PenRefused, viewTabs, type PenLanes } from "./penModel"
import { PenTabs, tabCounts, usePenTabs } from "./Pens"
import { NewTaskButton, TaskBoard } from "./TaskBoard"

function BoardHeader({
  icon,
  title,
  meta,
  metaMono,
  right,
}: {
  icon: ReactNode
  title: string
  meta: ReactNode
  metaMono?: boolean | undefined
  right: ReactNode
}) {
  return (
    <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:gap-2 narrow:px-3">
      <MenuButton />
      {icon}
      <div className="flex min-w-0 items-baseline gap-2">
        <h1 className="shrink-0 text-[14px] font-semibold narrow:min-w-0 narrow:truncate">{title}</h1>
        <span className={clsx("min-w-0 truncate text-[11.5px] text-faint narrow:hidden", metaMono && "font-mono")}>{meta}</span>
      </div>
      <div className="no-drag ml-auto flex items-center gap-1.5">{right}</div>
      <WindowControlsSpace side="right" className="-mr-5" />
    </header>
  )
}

export function Board({ projectId }: { projectId: string }) {
  const project = useBoard((s) => s.projects.find((p) => p.id === projectId))
  const hostCount = useBoard((s) => s.hosts.length)
  const host = useBoard((s) => s.hosts.find((h) => h.id === project?.host_id))
  const archived = useBoard((s) => (project ? undefined : s.archived.find((p) => p.id === projectId)))
  const projects = useMemo(() => (project ? [project] : []), [project])
  if (archived)
    return (
      <div className="p-8 text-muted">
        {archived.name} is archived.{" "}
        <button className="text-accent hover:underline" onClick={() => navigate({ name: "settings", tab: "archived" })}>
          Unarchive it in Settings
        </button>{" "}
        to see its board.
      </div>
    )
  if (!project) return <div className="p-8 text-muted">Project not found.</div>
  if (needsWorktreeSetup(project)) return <WorktreeSetup project={project} hostName={hostCount > 1 ? host?.name : undefined} />
  const boardKey = `project:${project.host_id}:${project.id}`
  return (
    <TaskBoard
      key={boardKey}
      boardKey={boardKey}
      hostId={project.host_id}
      projects={projects}
      renderHeader={({ controls, newTask }) => (
        <BoardHeader
          icon={<FolderGit2 size={16} className="shrink-0 text-muted narrow:hidden" />}
          title={project.name}
          metaMono
          meta={
            <>
              {hostCount > 1 && <span className="mr-1.5 font-sans text-muted">{host?.name} ·</span>}
              {project.repo_path}
            </>
          }
          right={
            <>
              {controls}
              {hostHas(host, Capability.projectAssistants) && (
                <IconButton
                  title={`${project.name}'s assistant: a lasting conversation about this project, its tasks and its open work`}
                  onClick={() => navigate({ name: "projectAssistant", projectId })}
                >
                  <Bot size={15} />
                </IconButton>
              )}
              {hostHas(host, Capability.images) && (
                <IconButton title="Generated images" onClick={() => navigate({ name: "images", projectId })}>
                  <Images size={15} />
                </IconButton>
              )}
              <IconButton title="Project settings" onClick={() => navigate({ name: "projectSettings", projectId })}>
                <Settings2 size={15} />
              </IconButton>
              <NewTaskButton onClick={newTask} />
            </>
          }
        />
      )}
    />
  )
}

export function GroupBoard({ hostId, group }: { hostId: string; group: string }) {
  const all = useBoard((s) => s.projects)
  const hostCount = useBoard((s) => s.hosts.length)
  const host = useHost(hostId)
  const projects = useMemo(() => groupProjects(all, hostId, group), [all, hostId, group])
  const hasTasks = useBoard((s) => groupTasks(Object.values(s.tasks), hostId, group).length > 0)
  if (!projects.length && !hasTasks) return <div className="p-8 text-muted">Group not found.</div>
  return (
    <TaskBoard
      key={`group:${hostId}:${group}`}
      boardKey={`group:${hostId}:${group}`}
      hostId={hostId}
      projects={projects}
      group={group}
      notice={
        !projects.length &&
        `${group} has no projects any more, so only its group tasks are left. Their agents can still run, and you can delete them; put a project back in the group to plan in it again.`
      }
      renderHeader={({ controls, newTask }) => (
        <BoardHeader
          icon={<Folder size={16} className="shrink-0 text-muted narrow:hidden" />}
          title={group}
          meta={
            <>
              {hostCount > 1 && <span className="mr-1.5 text-muted">{host?.name} ·</span>}
              {projects.map((p, i) => (
                <span key={p.id}>
                  {i > 0 && ", "}
                  <button className="no-drag hover:text-fg" title={`Open the ${p.name} board`} onClick={() => navigate({ name: "board", projectId: p.id })}>
                    {p.name}
                  </button>
                </span>
              ))}
            </>
          }
          right={
            <>
              {controls}
              {projects.length > 0 && <NewTaskButton onClick={newTask} />}
            </>
          }
        />
      )}
    />
  )
}

export function ProfileBoard({ profile }: { profile: string }) {
  const all = useBoard((s) => s.projects)
  const profiles = useBoard((s) => s.profiles)
  const hosts = useBoard((s) => s.hosts)
  const loaded = useBoard((s) => s.loaded)
  const hostSettings = useBoard((s) => s.hostSettings)
  const ids = useMemo(() => new Set(profiles.filter((p) => p.name === profile).map((p) => `${p.host_id}:${p.id}`)), [profiles, profile])
  const projects = useMemo(() => all.filter((p) => ids.has(`${p.host_id}:${p.profile_id}`)), [all, ids])
  const targets = useMemo(() => projects.filter((p) => hosts.some((h) => h.id === p.host_id && h.connected)), [projects, hosts])
  const scratch = useMemo(() => scratchHost(profile, { profiles, hosts, hostSettings }), [profile, profiles, hosts, hostSettings])
  const tabs = usePenTabs(ids)
  const [kept, setKept] = useAtom(penTabAtom(profile))
  const picked = kept ?? ""
  const tab = tabs.find((t) => t.key === picked)
  const pickTab = (key: string) => setKept(key || null)
  const view = !tab && isPenView(picked) && tabs.length ? picked : undefined
  const [collapsedKeys, setCollapsedKeys] = useAtom(penCollapsedAtom(profile))
  const collapsed = useMemo(() => new Set(collapsedKeys), [collapsedKeys])
  const lanes = useMemo((): PenLanes | undefined => {
    if (!view) return undefined
    const onToggle = (key: string) =>
      setCollapsedKeys((c) => {
        const next = new Set(c)
        if (!next.delete(key)) next.add(key)
        return [...next]
      })
    return {
      tabs: viewTabs(tabs, view),
      collapsed,
      onToggle,
      empty:
        view === ACTIVE_VIEW
          ? "No pen is active: pick one from the inactive pens to mark it active"
          : "No pen is inactive: a pen's tab's menu marks it inactive",
    }
  }, [view, tabs, collapsed, setCollapsedKeys])
  const laneKeys = lanes?.tabs.map((t) => t.pens.map((p) => `${p.host_id}:${p.id}`).join(",")).join(" ")
  const [laneTabs, setLaneTabs] = useState(() => ({ keys: laneKeys, tabs: lanes?.tabs }))
  if (laneTabs.keys !== laneKeys) setLaneTabs({ keys: laneKeys, tabs: lanes?.tabs })
  const only = useMemo(
    () => (tab ? (t: Task) => inTab(tab, t) : laneTabs.tabs ? (t: Task) => (laneTabs.tabs ?? []).some((l) => inTab(l, t)) : undefined),
    [tab, laneTabs],
  )
  const onCreated = useCallback(
    (made: ReadonlyArray<Task>) =>
      tab
        ? moveToPen(made, tab.name).pipe(
            Effect.andThen(() => {
              const left = made.filter((t) => !canPen(t))
              return left.length
                ? Effect.fail(new PenRefused({ reason: `${left.map((t) => t.title).join(", ")} isn't on this tab: its host has no pens` }))
                : Effect.void
            }),
          )
        : Effect.void,
    [tab],
  )
  const now = useClock(60_000)
  const boardTasks = useBoard(
    useShallow((s) =>
      Object.values(s.tasks).filter(
        (t) =>
          t.kind === "task" &&
          !isAssistants(t) &&
          !isPenThreads(t) &&
          !isLearningThread(t) &&
          !t.parent_id &&
          ids.has(`${t.host_id}:${t.profile_id}`) &&
          !isArchived(t, now),
      ),
    ),
  )
  const counts = useMemo(() => tabCounts(tabs, boardTasks), [tabs, boardTasks])
  if (!ids.size) return <div className="p-8 text-muted">{loaded ? "Profile not found." : "Loading…"}</div>
  const on = hosts.filter((h) => profiles.some((p) => p.host_id === h.id && p.name === profile))
  return (
    <TaskBoard
      key={`profile:${profile}`}
      boardKey={`profile:${profile}`}
      projects={projects}
      profiles={ids}
      targets={targets}
      scratch={scratch}
      ready={loaded}
      only={only}
      penLabels={!tab && !lanes}
      lanes={lanes}
      onOpenPen={pickTab}
      onCreated={onCreated}
      pen={tab?.name}
      autoOpenProject
      renderHeader={({ controls, newTask }) => (
        <>
          <BoardHeader
            icon={<ProfileAvatar name={profile} />}
            title={profile}
            meta={
              <>
                {hosts.length > 1 && <span className="mr-1.5 text-muted">{on.map((h) => h.name).join(", ")} ·</span>}
                {projects.length ? `${projects.length} project${projects.length === 1 ? "" : "s"}` : "No projects yet"}
              </>
            }
            right={
              <>
                {controls}
                {(targets.length > 0 || scratch) && <NewTaskButton onClick={newTask} />}
              </>
            }
          />
          <PenTabs profile={profile} profiles={ids} tabs={tabs} selected={tab ? tab.key : (view ?? "")} onSelect={pickTab} counts={counts} />
        </>
      )}
    />
  )
}

export function ProfileAvatar({ name, className, muted }: { name: string; className?: string | undefined; muted?: boolean | undefined }) {
  return (
    <span
      className={clsx(
        "flex h-4.5 w-4.5 shrink-0 items-center justify-center rounded text-[10px] font-bold uppercase",
        muted ? "bg-white/[0.06] text-muted" : "bg-accent/20 text-accent",
        className,
      )}
    >
      {name[0] ?? "?"}
    </span>
  )
}
