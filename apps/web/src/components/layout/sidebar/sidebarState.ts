import { useAtom } from "@effect/atom-react"
import { Effect, Exit } from "effect"
import { type AtomRegistry } from "effect/reactivity"
import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent } from "react"
import {
  isAssistants,
  isLearningThread,
  isPenThreads,
  mutate,
  readyToCheck,
  type CallError,
  type HostProfile as Profile,
  type HostProject as Project,
  type HostTask as Task,
} from "@huntaway/client"
import type { Host, Status } from "@huntaway/contracts"
import { activeProfile, loadActiveProfile, profilePlace, saveActiveProfile, saveProfilePlace } from "../../../activeProfile"
import {
  groupKey,
  groupProjects,
  groupsWithTasks,
  groupTasks,
  hiddenKey,
  orphanGroupNames,
  profileGroupNames,
  profileProjects,
  sidebarEntries,
  visibleEntries,
  type SidebarEntry,
} from "../../../projectGroups"
import { href, parse, withoutModal, type Route } from "../../../router"
import { useBoard } from "../../../state/board"
import { exitError, useAction } from "../../../state/mutation"
import { collapsedGroupsAtom, favoriteProjectsAtom, hiddenProjectsAtom, pinnedProjectsAtom } from "../../../state/prefs"
import { navigate, onNavigate } from "../../../state/route"
import { profileTint, showProfileTint } from "../../../theme"
import type { MenuItem } from "../../ui"
import { setTitleProfile } from "../notifier"
import type { Stats } from "./Chrome"

export type ProfileOf = (x: { host_id: string; profile_id: string }) => string | undefined

export function useProfileOf(profiles: ReadonlyArray<Profile>): ProfileOf {
  return useMemo(() => {
    const names = new Map(profiles.map((p) => [`${p.host_id}:${p.id}`, p.name]))
    return (x) => names.get(`${x.host_id}:${x.profile_id}`)
  }, [profiles])
}

export function newWindowItems(to: Route, divider = false): MenuItem[] {
  const bridge: unknown = Reflect.get(window, "huntawayDesktop")
  const open: unknown = typeof bridge === "object" && bridge !== null ? Reflect.get(bridge, "openWindow") : undefined
  return typeof open === "function" ? [{ label: "Open in new window", divider, onSelect: () => void Reflect.apply(open, bridge, [href(to)]) }] : []
}

const here = (): string => withoutModal(window.location.pathname + window.location.search)

export function useActiveProfile({
  route,
  routeTask,
  names,
  profiles,
  projects,
  taskList,
  tasksById,
  profileOf,
  isPinned,
  threadsMode = false,
}: {
  route: Route
  routeTask: Task | undefined
  names: string[]
  profiles: ReadonlyArray<Profile>
  projects: ReadonlyArray<Project>
  taskList: ReadonlyArray<Task>
  tasksById?: Readonly<Record<string, Task>> | undefined
  profileOf: ProfileOf
  isPinned: (p: Project) => boolean
  threadsMode?: boolean | undefined
}) {
  const [savedProfile, setSavedProfile] = useState(loadActiveProfile)
  const openProjectsAt = (r: Route, task: Task | undefined) =>
    r.name === "board" || r.name === "projectSettings" || r.name === "learn" || r.name === "images" || r.name === "projectAssistant"
      ? projects.filter((p) => p.id === r.projectId)
      : task?.project_id
        ? projects.filter((p) => p.host_id === task.host_id && p.id === task.project_id)
        : r.name === "group"
          ? groupProjects(projects, r.hostId, r.group)
          : []
  const needsAt = (r: Route, task: Task | undefined) => (current: string) => {
    if (r.name === "profile" || r.name === "assistant" || r.name === "profileLearn") return r.profile
    if (r.name === "task" && task !== undefined) {
      const owner = profileOf(task)
      if (threadsMode || !task.project_id) return owner !== current ? owner : undefined
    }
    const open = openProjectsAt(r, task)
    const listed = open.some((p) => profileOf(p) === current || (!threadsMode && isPinned(p)))
    if (r.name === "group") {
      const owners = groupTasks(taskList, r.hostId, r.group).map(profileOf)
      if (listed || owners.includes(current)) return undefined
      return open[0] ? profileOf(open[0]) : owners[0]
    }
    return open[0] && !listed ? profileOf(open[0]) : undefined
  }
  const openProjects = openProjectsAt(route, routeTask)
  const active = activeProfile(names, savedProfile, needsAt(route, routeTask))
  if (active !== undefined && active !== savedProfile) setSavedProfile(active)
  useEffect(() => {
    if (active !== undefined) saveActiveProfile(active)
  }, [active])

  const [url, setUrl] = useState(here)
  useEffect(() => onNavigate(() => setUrl(here())), [])
  const loaded = useBoard((s) => s.loaded)
  const known =
    route.name === "profile" || route.name === "assistant" || route.name === "profileLearn"
      ? route.profile === active
      : route.name === "task"
        ? threadsMode && routeTask !== undefined && profileOf(routeTask) === active
        : route.name === "board" || route.name === "projectSettings" || route.name === "learn" || route.name === "images" || route.name === "projectAssistant"
          ? openProjects.length > 0
          : route.name === "group"
            ? loaded
            : route.name === "plugin"
  useEffect(() => {
    if (active !== undefined && known) saveProfilePlace(active, url)
  }, [active, known, url])

  const keeps = (name: string, place: string): boolean => {
    const r = parse(place.split("?")[0] ?? "")
    if (r.name === "task") {
      if (!threadsMode) return false
      const keptTask = tasksById?.[r.taskId]
      return keptTask !== undefined && profileOf(keptTask) === name
    }
    if ((r.name === "board" || r.name === "projectSettings") && !projects.some((p) => p.id === r.projectId)) return false
    return activeProfile(names, name, needsAt(r, undefined)) === name
  }
  const latest = useRef({ active, keeps })
  useEffect(() => {
    latest.current = { active, keeps }
  })
  const switchTo = useCallback((name: string) => {
    const { active: on, keeps: stays } = latest.current
    const kept = name === on ? undefined : profilePlace(name)
    setSavedProfile(name)
    navigate(kept !== undefined && stays(name, kept) ? kept : href({ name: "profile", profile: name }))
  }, [])

  const localHostId = useBoard((s) => s.localHostId)
  const tint = profileTint(profiles, active, localHostId)
  useEffect(() => {
    if (tint !== undefined) showProfileTint(tint)
  }, [tint])
  const titled = names.length > 1 ? active : undefined
  useEffect(() => {
    setTitleProfile(titled)
  }, [titled])

  return { active, switchTo }
}

const toggleKeys = (keys: ReadonlyArray<string>, list: ReadonlyArray<Project>, on: boolean): ReadonlyArray<string> => {
  const next = new Set(keys)
  for (const p of list) {
    if (on) next.add(hiddenKey(p))
    else next.delete(hiddenKey(p))
  }
  return [...next]
}

export function useProjectMarks() {
  const [hiddenKeys, setHidden] = useAtom(hiddenProjectsAtom)
  const [pinnedKeys, setPinned] = useAtom(pinnedProjectsAtom)
  const [favoriteKeys, setFavorites] = useAtom(favoriteProjectsAtom)
  const hidden = useMemo(() => new Set(hiddenKeys), [hiddenKeys])
  const pinned = useMemo(() => new Set(pinnedKeys), [pinnedKeys])
  const favorites = useMemo(() => new Set(favoriteKeys), [favoriteKeys])
  const [showHidden, setShowHidden] = useState<Set<string>>(new Set())
  const isPinned = (p: Project) => pinned.has(hiddenKey(p))
  const isFavorite = (p: Project) => favorites.has(hiddenKey(p)) && !hidden.has(hiddenKey(p))
  const setProjectsHidden = (list: ReadonlyArray<Project>, on: boolean) => setHidden((old) => toggleKeys(old, list, on))
  const setProjectsPinned = (list: ReadonlyArray<Project>, on: boolean) => setPinned((old) => toggleKeys(old, list, on))
  const setProjectsFavorite = (list: ReadonlyArray<Project>, on: boolean) => {
    setFavorites((old) => toggleKeys(old, list, on))
    if (on) setProjectsHidden(list, false)
  }
  return { hidden, pinned, favorites, showHidden, setShowHidden, isPinned, isFavorite, setProjectsHidden, setProjectsPinned, setProjectsFavorite }
}

export type ProjectMarks = ReturnType<typeof useProjectMarks>

export function useSidebarStats(tasks: Record<string, Task>, profileOf: ProfileOf) {
  return useMemo(() => {
    const by: Record<string, Stats> = {}
    const byProfile: Record<string, Partial<Record<Status, number>>> = {}
    for (const t of Object.values(tasks)) {
      if (t.kind !== "task" || isAssistants(t) || isPenThreads(t) || isLearningThread(t)) continue
      const name = profileOf(t)
      if (name) {
        const counts = (byProfile[name] ??= {})
        counts[t.status] = (counts[t.status] ?? 0) + 1
      }
      const id = t.project_id ?? (t.group_name ? `g:${groupKey(t.host_id, t.group_name)}` : null)
      if (!id) continue
      const s = (by[id] ??= { attention: 0, running: 0, ready: 0 })
      if (t.status === "needs_attention") s.attention++
      if (readyToCheck(t)) s.ready++
      if (t.running) s.running++
    }
    return { by, byProfile }
  }, [tasks, profileOf])
}

export type HostGroup = {
  host: Host
  projects: ReadonlyArray<Project>
  all: ReadonlyArray<Project>
  entries: SidebarEntry[]
  orphans: string[]
}

export function useProjectLists({
  hosts,
  projects,
  taskList,
  active,
  profileOf,
  marks: { hidden, pinned, favorites, isFavorite },
}: {
  hosts: ReadonlyArray<Host>
  projects: ReadonlyArray<Project>
  taskList: ReadonlyArray<Task>
  active: string | undefined
  profileOf: ProfileOf
  marks: ProjectMarks
}) {
  const shown = profileProjects(projects, active, profileOf, pinned)
  const favoriteList = shown.filter(isFavorite)
  const profileTasks = useMemo(() => taskList.filter((t) => profileOf(t) === active), [taskList, profileOf, active])
  const withTasks = useMemo(() => groupsWithTasks(taskList), [taskList])
  const groups: HostGroup[] = hosts
    .map((host) => {
      const list = shown.filter((p) => p.host_id === host.id)
      return {
        host,
        projects: list,
        all: projects.filter((p) => p.host_id === host.id),
        entries: visibleEntries(sidebarEntries(list), hidden, favorites, withTasks),
        orphans: orphanGroupNames(profileTasks, shown, host.id),
      }
    })
    .filter((g) => g.entries.length > 0 || g.projects.some((p) => hidden.has(hiddenKey(p))) || g.orphans.length > 0 || !g.host.connected)
  return { shown, favoriteList, groups, grouped: hosts.length > 1 }
}

type GroupChange = Effect.Effect<void, CallError<"projects.update">, AtomRegistry.AtomRegistry>

export function useSidebarActions({ route, projects, names, marks }: { route: Route; projects: ReadonlyArray<Project>; names: string[]; marks: ProjectMarks }) {
  const [collapsedKeys, setCollapsedKeys] = useAtom(collapsedGroupsAtom)
  const collapsed = useMemo(() => new Set(collapsedKeys), [collapsedKeys])
  const setCollapsedGroup = (key: string, on: boolean) =>
    setCollapsedKeys((old) => {
      const next = new Set(old)
      if (on) next.add(key)
      else next.delete(key)
      return [...next]
    })

  const [naming, setNaming] = useState<{ title: string; initial: string; projects: ReadonlyArray<Project> } | null>(null)
  const [groupErr, setGroupErr] = useState<string | null>(null)
  const [menu, setMenu] = useState<{ x: number; y: number; title: string; items: MenuItem[] } | null>(null)
  const [archiving, setArchiving] = useState<Project | null>(null)
  const [, run] = useAction()

  const setGroup = (list: ReadonlyArray<Project>, name: string | null): GroupChange =>
    Effect.sync(() => setGroupErr(null)).pipe(
      Effect.andThen(
        Effect.forEach(list, (p) => mutate("projects.update", p.host_id, { id: p.id, patch: { group_name: name } }), {
          concurrency: "unbounded",
          discard: true,
        }),
      ),
    )
  const leaveGroup = (hostId: string, name: string, to: Route) => {
    if (route.name === "group" && route.hostId === hostId && route.group === name) navigate(to, true)
  }
  const trySetGroup = (list: ReadonlyArray<Project>, name: string | null): Promise<boolean> =>
    run(setGroup(list, name)).then((exit) => {
      if (Exit.isSuccess(exit)) return true
      setGroupErr(exitError(exit))
      return false
    })
  const saveName = (name: string): GroupChange => {
    const hostId = naming?.projects[0]?.host_id
    if (!naming || !hostId) return Effect.void
    const old = naming.initial && groupKey(hostId, naming.initial)
    return setGroup(naming.projects, name).pipe(
      Effect.andThen(
        Effect.sync(() => {
          if (naming.initial) leaveGroup(hostId, naming.initial, { name: "group", hostId, group: name })
          if (old && collapsed.has(old)) {
            setCollapsedGroup(old, false)
            setCollapsedGroup(groupKey(hostId, name), true)
          }
        }),
      ),
    )
  }

  const { hidden, favorites, isPinned, setProjectsHidden, setProjectsPinned, setProjectsFavorite } = marks
  const projectMenu = (e: MouseEvent, p: Project) => {
    e.preventDefault()
    const isHidden = hidden.has(hiddenKey(p))
    const favorite = favorites.has(hiddenKey(p))
    setMenu({
      x: e.clientX,
      y: e.clientY,
      title: `Group ${p.name} in`,
      items: [
        ...profileGroupNames(projects, p).map((name) => ({ label: name, checked: p.group_name === name, onSelect: () => void trySetGroup([p], name) })),
        { label: "New group…", onSelect: () => setNaming({ title: `New group for ${p.name}`, initial: "", projects: [p] }) },
        { label: "No group", checked: !p.group_name, onSelect: () => void trySetGroup([p], null) },
        { label: favorite ? "Remove from favorites" : "Add to favorites", divider: true, onSelect: () => setProjectsFavorite([p], !favorite) },
        ...(names.length > 1 || isPinned(p)
          ? [{ label: isPinned(p) ? "Unpin" : "Pin to every profile", onSelect: () => setProjectsPinned([p], !isPinned(p)) }]
          : []),
        { label: isHidden ? "Show in sidebar" : "Hide from sidebar", onSelect: () => setProjectsHidden([p], !isHidden) },
        { label: "Archive…", onSelect: () => setArchiving(p) },
        ...newWindowItems({ name: "board", projectId: p.id }, true),
      ],
    })
  }
  const groupMenu = (e: MouseEvent, name: string, list: ReadonlyArray<Project>, listed: ReadonlyArray<Project>) => {
    e.preventDefault()
    const allPinned = listed.every(isPinned)
    setMenu({
      x: e.clientX,
      y: e.clientY,
      title: name,
      items: [
        { label: "Rename group…", onSelect: () => setNaming({ title: `Rename ${name}`, initial: name, projects: list }) },
        {
          label: "Ungroup",
          onSelect: () =>
            void trySetGroup(list, null).then((ok) => {
              if (ok && list[0]) leaveGroup(list[0].host_id, name, { name: "board", projectId: list[0].id })
            }),
        },
        ...(names.length > 1 || listed.some(isPinned)
          ? [{ label: allPinned ? "Unpin" : "Pin to every profile", divider: true, onSelect: () => setProjectsPinned(listed, !allPinned) }]
          : []),
        { label: "Hide from sidebar", divider: names.length < 2 && !listed.some(isPinned), onSelect: () => setProjectsHidden(listed, true) },
      ],
    })
  }

  return { collapsed, setCollapsedGroup, naming, setNaming, groupErr, setGroupErr, saveName, menu, setMenu, archiving, setArchiving, projectMenu, groupMenu }
}
