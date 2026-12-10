import type { HostProject as Project } from "@huntaway/client"
import { searchWords } from "../board/boardQuery"

export type SearchableProject = Pick<Project, "id" | "host_id" | "profile_id" | "name" | "key" | "group_name" | "repo_path">

export interface ProjectSearchHit<P extends SearchableProject = Project> {
  project: P
  profile: string | undefined
  host: string | undefined
  /** Whether the project belongs to the active profile or is pinned to every profile. */
  inActive: boolean
  favorite: boolean
  pinned: boolean
  hidden: boolean
}

export interface ProjectSearchOptions<P extends SearchableProject = Project> {
  activeProfile: string | undefined
  profileOf: (p: P) => string | undefined
  hostName: (hostId: P["host_id"]) => string | undefined
  isFavorite: (p: P) => boolean
  isPinned: (p: P) => boolean
  isHidden: (p: P) => boolean
}

/**
 * Matches and ranks projects against `query` (by key, name, group, repo path, profile, and host).
 * With an empty query, returns all projects ordered with the active profile's visible favorites first.
 */
export function searchProjects<P extends SearchableProject>(projects: ReadonlyArray<P>, query: string, opts: ProjectSearchOptions<P>): ProjectSearchHit<P>[] {
  const words = searchWords(query)
  const whole = words.join(" ")
  const ranked: { hit: ProjectSearchHit<P>; score: number }[] = []

  for (const project of projects) {
    const profile = opts.profileOf(project)
    const host = opts.hostName(project.host_id)
    const pinned = opts.isPinned(project)
    const inActive = opts.activeProfile === undefined || profile === opts.activeProfile || pinned
    const favorite = opts.isFavorite(project)
    const hidden = opts.isHidden(project)

    const keyLower = project.key.toLowerCase()
    const nameLower = project.name.toLowerCase()
    const groupLower = (project.group_name ?? "").toLowerCase()
    const hay = [keyLower, nameLower, groupLower, project.repo_path.toLowerCase(), (profile ?? "").toLowerCase(), (host ?? "").toLowerCase()].join("\n")

    if (words.length > 0 && !words.every((w) => hay.includes(w))) continue

    let score = 6
    if (words.length === 0) {
      score = 0
    } else if (keyLower === whole) {
      score = 0
    } else if (nameLower === whole) {
      score = 1
    } else if (keyLower.startsWith(whole)) {
      score = 2
    } else if (nameLower.startsWith(whole)) {
      score = 3
    } else if (nameLower.split(/[\s._/-]+/).some((part) => part.startsWith(whole))) {
      score = 4
    } else if (words.every((w) => keyLower.includes(w) || nameLower.includes(w))) {
      score = 5
    }

    ranked.push({
      hit: { project, profile, host, inActive, favorite, pinned, hidden },
      score,
    })
  }

  return ranked
    .toSorted(
      (a, b) =>
        a.score - b.score ||
        (a.hit.inActive === b.hit.inActive ? 0 : a.hit.inActive ? -1 : 1) ||
        (a.hit.hidden === b.hit.hidden ? 0 : a.hit.hidden ? 1 : -1) ||
        (a.hit.favorite === b.hit.favorite ? 0 : a.hit.favorite ? -1 : 1) ||
        a.hit.project.name.localeCompare(b.hit.project.name, undefined, { sensitivity: "base" }),
    )
    .map((r) => r.hit)
}
