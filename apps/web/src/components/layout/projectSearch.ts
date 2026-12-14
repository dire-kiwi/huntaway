import type { HostProject as Project } from "@huntaway/client"
import { searchWords } from "../board/boardQuery"

export type SearchableProject = Pick<Project, "id" | "host_id" | "profile_id" | "name" | "key" | "group_name" | "repo_path">

export interface ProjectSearchHit<P extends SearchableProject = Project> {
  project: P
  profile: string | undefined
  host: string | undefined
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

export function searchProjects<P extends SearchableProject>(projects: ReadonlyArray<P>, query: string, opts: ProjectSearchOptions<P>): ProjectSearchHit<P>[] {
  const words = searchWords(query)
  const whole = words.join(" ")
  const ranked: { hit: ProjectSearchHit<P>; score: number }[] = []
  for (const project of projects) {
    const profile = opts.profileOf(project)
    const host = opts.hostName(project.host_id)
    const pinned = opts.isPinned(project)
    const inActive = opts.activeProfile === undefined || profile === opts.activeProfile || pinned
    const keyLower = project.key.toLowerCase()
    const nameLower = project.name.toLowerCase()
    const hay = [keyLower, nameLower, project.group_name ?? "", project.repo_path, profile ?? "", host ?? ""].join("\n").toLowerCase()
    if (words.length && !words.every((w) => hay.includes(w))) continue
    const score = !words.length
      ? 0
      : keyLower === whole
        ? 0
        : nameLower === whole
          ? 1
          : keyLower.startsWith(whole)
            ? 2
            : nameLower.startsWith(whole)
              ? 3
              : nameLower.split(/[\s._/-]+/).some((part) => part.startsWith(whole))
                ? 4
                : words.every((w) => keyLower.includes(w) || nameLower.includes(w))
                  ? 5
                  : 6
    ranked.push({ hit: { project, profile, host, inActive, favorite: opts.isFavorite(project), pinned, hidden: opts.isHidden(project) }, score })
  }
  return ranked
    .toSorted(
      (a, b) =>
        a.score - b.score ||
        Number(b.hit.inActive) - Number(a.hit.inActive) ||
        Number(a.hit.hidden) - Number(b.hit.hidden) ||
        Number(b.hit.favorite) - Number(a.hit.favorite) ||
        a.hit.project.name.localeCompare(b.hit.project.name, undefined, { sensitivity: "base" }),
    )
    .map((r) => r.hit)
}
