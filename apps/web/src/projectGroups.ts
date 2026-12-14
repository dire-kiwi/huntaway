import type { HostProject as Project, HostTask as Task } from "@huntaway/client"
import { byName } from "./projectOrder.ts"

export type SidebarEntry =
  | { kind: "project"; key: string; project: Project }
  | { kind: "group"; key: string; name: string; hostId: string; projects: Project[] }

export const groupKey = (hostId: string, name: string) => `${hostId}:${name}`
export const groupProjects = (projects: ReadonlyArray<Project>, hostId: string, name: string) =>
  projects.filter((p) => p.host_id === hostId && p.group_name === name)
export const groupNames = (projects: ReadonlyArray<Project>, hostId: string) => [
  ...new Set(projects.flatMap((p) => (p.host_id === hostId && p.group_name ? [p.group_name] : []))),
]
export const profileGroupNames = (projects: ReadonlyArray<Project>, of: Pick<Project, "host_id" | "profile_id">) =>
  groupNames(
    projects.filter((p) => p.profile_id === of.profile_id),
    of.host_id,
  )

const inGroup = (t: Task, hostId: string, name?: string) =>
  t.host_id === hostId && t.kind === "task" && !t.project_id && !!t.group_name && (name === undefined || t.group_name === name)

export const groupTasks = (tasks: ReadonlyArray<Task>, hostId: string, name: string) => tasks.filter((t) => inGroup(t, hostId, name))
export const groupsWithTasks = (tasks: ReadonlyArray<Task>) =>
  new Set(tasks.flatMap((t) => (inGroup(t, t.host_id) && t.group_name ? [groupKey(t.host_id, t.group_name)] : [])))

export function orphanGroupNames(tasks: ReadonlyArray<Task>, projects: ReadonlyArray<Project>, hostId: string) {
  const live = new Set(groupNames(projects, hostId))
  return [...new Set(tasks.flatMap((t) => (inGroup(t, hostId) && t.group_name && !live.has(t.group_name) ? [t.group_name] : [])))].toSorted((a, b) =>
    a.localeCompare(b),
  )
}

export function sidebarEntries(projects: ReadonlyArray<Project>): SidebarEntry[] {
  const entries: SidebarEntry[] = []
  const groups = new Map<string, Extract<SidebarEntry, { kind: "group" }>>()
  for (const p of projects) {
    if (!p.group_name) {
      entries.push({ kind: "project", key: `p:${p.id}`, project: p })
      continue
    }
    const key = groupKey(p.host_id, p.group_name)
    const group = groups.get(key)
    if (group) group.projects.push(p)
    else {
      const entry = { kind: "group" as const, key: `g:${key}`, name: p.group_name, hostId: p.host_id, projects: [p] }
      groups.set(key, entry)
      entries.push(entry)
    }
  }
  const name = (e: SidebarEntry) => (e.kind === "project" ? e.project.name : e.name)
  return entries.toSorted((a, b) => byName(name(a), name(b)))
}

export const hiddenKey = (p: Pick<Project, "host_id" | "id">) => `${p.host_id}:${p.id}`

export const profileProjects = (
  projects: ReadonlyArray<Project>,
  profile: string | undefined,
  profileOf: (p: Project) => string | undefined,
  pinned: Set<string>,
) => projects.filter((p) => profileOf(p) === profile || pinned.has(hiddenKey(p)))

export function visibleEntries(entries: SidebarEntry[], hidden: Set<string>, favorites = new Set<string>(), withTasks = new Set<string>()): SidebarEntry[] {
  const shown = (p: Project) => !hidden.has(hiddenKey(p))
  const listed = (p: Project) => shown(p) && !favorites.has(hiddenKey(p))
  return entries.flatMap((e): SidebarEntry[] => {
    if (e.kind === "project") return listed(e.project) ? [e] : []
    const projects = e.projects.filter(listed)
    return projects.length || (e.projects.some(shown) && withTasks.has(groupKey(e.hostId, e.name))) ? [{ ...e, projects }] : []
  })
}

export const inGroupTaskGroup = (t: Task, groupTask: Task, projects: ReadonlyArray<Project>) =>
  !!t.project_id && projects.some((p) => p.id === t.project_id && p.host_id === groupTask.host_id && p.group_name === groupTask.group_name)
