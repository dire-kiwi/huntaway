import type { HostProject as Project } from "@huntaway/client"

export const byName = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base", numeric: true })

export const sortProjects = (projects: ReadonlyArray<Project>): Project[] =>
  projects.toSorted((a, b) => byName(a.name, b.name) || a.name.localeCompare(b.name) || `${a.host_id}:${a.id}`.localeCompare(`${b.host_id}:${b.id}`))
