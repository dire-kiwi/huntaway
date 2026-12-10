import { useAtom, useAtomValue } from "@effect/atom-react"
import type { HostProject as Project, HostTask as Task } from "@huntaway/client"
import { CheckCircle2, Inbox, Kanban, Plus } from "lucide-react"
import { useCallback, useEffect, useMemo, useState } from "react"
import { activeProfile, loadActiveProfile } from "../../activeProfile"
import { deletedTasksAtom, useBoard } from "../../state/board"
import { inboxProjectAtom, inboxSortAtom, layoutModeAtom } from "../../state/prefs"
import { navigate } from "../../state/route"
import { profileNames, scratchHost } from "../boardHelpers"
import { useReminderClock } from "../task/Reminders"
import { Button, MenuButton } from "../ui"
import { NewTaskModal } from "./NewTaskModal"
import { PROJECT_KEY } from "./newTask/draft"
import { NO_PROJECT_FILTER, partitionInbox, profileInboxTasks } from "./sidebar/inboxModel"
import { WindowControlsSpace } from "./WindowControls"

/**
 * Main pane for board routes (`profile`, `board`, `group`) when the workspace is in thread-first mode (HE-160).
 * Auto-opens the top active thread when one exists; otherwise shows a calm Inbox Zero empty state.
 */
export function ThreadWorkspace({ profile, projectId }: { profile?: string | undefined; projectId?: string | undefined }) {
  const profiles = useBoard((s) => s.profiles)
  const hosts = useBoard((s) => s.hosts)
  const projects = useBoard((s) => s.projects)
  const hostSettings = useBoard((s) => s.hostSettings)
  const tasks = useBoard((s) => s.tasks)
  const loaded = useBoard((s) => s.loaded)
  const [, setMode] = useAtom(layoutModeAtom)
  const sort = useAtomValue(inboxSortAtom)
  const deletedTasks = useAtomValue(deletedTasksAtom)
  const [adding, setAdding] = useState(false)

  const resolvedProfile = useMemo(() => {
    if (profile !== undefined) return profile
    if (projectId !== undefined) {
      const p = projects.find((x) => x.id === projectId)
      if (p) return profiles.find((pr) => pr.host_id === p.host_id && pr.id === p.profile_id)?.name
    }
    return activeProfile(profileNames(profiles), loadActiveProfile())
  }, [profile, projectId, projects, profiles])

  const projectFilter = useAtomValue(inboxProjectAtom(resolvedProfile ?? ""))
  const profileIds = useMemo(
    () => new Set(resolvedProfile ? profiles.filter((p) => p.name === resolvedProfile).map((p) => `${p.host_id}:${p.id}`) : []),
    [profiles, resolvedProfile],
  )
  const profileProjects = useMemo(() => projects.filter((p) => profileIds.has(`${p.host_id}:${p.profile_id}`)), [projects, profileIds])
  const targets = useMemo(() => profileProjects.filter((p) => hosts.some((h) => h.id === p.host_id && h.connected)), [profileProjects, hosts])
  const scratch = useMemo(
    () => (resolvedProfile ? scratchHost(resolvedProfile, { profiles, hosts, hostSettings }) : null),
    [resolvedProfile, profiles, hosts, hostSettings],
  )

  const projectByKey = useMemo(() => {
    const map = new Map<string, Project>()
    for (const p of projects) map.set(`${p.host_id}:${p.id}`, p)
    return map
  }, [projects])
  const projectOf = useCallback((t: Task) => (t.project_id ? projectByKey.get(`${t.host_id}:${t.project_id}`) : undefined), [projectByKey])

  const allTasks = useMemo(() => Object.values(tasks).filter((t) => !deletedTasks.includes(t.id)), [tasks, deletedTasks])
  const scoped = useMemo(() => profileInboxTasks(allTasks, profileIds), [allTasks, profileIds])
  const now = useReminderClock(scoped)

  const validFilter =
    projectFilter === null ||
    projectFilter === NO_PROJECT_FILTER ||
    profileProjects.some((p) => `${p.host_id}:${p.id}` === projectFilter || p.id === projectFilter)
      ? projectFilter
      : null

  const buckets = useMemo(
    () => partitionInbox(scoped, { now, sort, projectFilter: validFilter, search: "", projectOf }),
    [scoped, now, sort, validFilter, projectOf],
  )

  // Thread-first: open the top active thread automatically as soon as the board has loaded.
  const firstActiveId = buckets.active[0]?.id
  useEffect(() => {
    if (loaded && firstActiveId !== undefined) {
      navigate({ name: "task", taskId: firstActiveId }, { replace: true })
    }
  }, [loaded, firstActiveId])

  const filteredProject =
    validFilter && validFilter !== NO_PROJECT_FILTER ? targets.find((p) => `${p.host_id}:${p.id}` === validFilter || p.id === validFilter) : undefined
  const defaultProject = filteredProject ?? (targets.length > 1 ? targets.find((p) => p.id === localStorage.getItem(PROJECT_KEY)) : undefined) ?? targets[0]
  const canAdd = targets.length > 0 || scratch !== null

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-2 border-b border-line px-4">
        <MenuButton />
        <span className="text-[13px] font-medium text-muted">{resolvedProfile ? `${resolvedProfile} · Inbox` : "Inbox"}</span>
        <div className="no-drag ml-auto flex items-center gap-1.5">
          <Button size="sm" onClick={() => setMode("kanban")}>
            <Kanban size={13} /> Kanban view
          </Button>
        </div>
        <WindowControlsSpace side="right" className="-mr-4" />
      </header>
      <div className="flex min-h-0 flex-1 items-center justify-center p-8">
        <div className="max-w-sm text-center">
          <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-xl border border-line bg-panel-2">
            {buckets.settled.length > 0 ? <CheckCircle2 size={22} className="text-st-done" /> : <Inbox size={22} className="text-muted" />}
          </div>
          <h1 className="text-[16px] font-semibold text-fg">{buckets.settled.length > 0 ? "Inbox zero" : "No active threads"}</h1>
          <p className="mt-1.5 text-[13px] leading-relaxed text-muted">
            {buckets.settled.length > 0
              ? `All ${buckets.settled.length} settled thread${buckets.settled.length === 1 ? "" : "s"} are tucked away in the sidebar. Start a new thread or switch back to the kanban board anytime.`
              : "Start a new thread to launch an agent, or switch to the kanban view to browse boards and columns."}
          </p>
          <div className="mt-5 flex flex-wrap items-center justify-center gap-2">
            {canAdd && (
              <Button variant="primary" onClick={() => setAdding(true)}>
                <Plus size={14} /> New thread
              </Button>
            )}
            <Button onClick={() => setMode("kanban")}>
              <Kanban size={14} /> Switch to Kanban
            </Button>
          </div>
        </div>
      </div>
      {adding && canAdd && (
        <NewTaskModal
          project={defaultProject}
          projects={targets.length > 1 || scratch ? targets : undefined}
          scratch={scratch}
          preferInitial={filteredProject !== undefined}
          autoOpenProject
          status="todo"
          onClose={() => setAdding(false)}
          onCreated={(made) => {
            if (made[0]) navigate({ name: "task", taskId: made[0].id })
          }}
        />
      )}
    </div>
  )
}
