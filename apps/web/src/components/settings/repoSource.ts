import type { GithubRepo } from "@huntaway/contracts"

export function defaultCloneDir(name: string) {
  const n = name.trim().replaceAll("/", "-")
  return !n || n === "." || n === ".." ? "~" : `~/${n}`
}

export const clonePath = (dir: string, name: string) => `${dir.trim().replace(/\/+$/, "")}/${name}`

export function repoFromInput(text: string): string | null {
  let t = text.trim()
  const url = t.match(/^(?:https?:\/\/(?:www\.)?github\.com\/|(?:ssh:\/\/)?git@(?:ssh\.)?github\.com(?::\d+)?[:/])(.*)$/i)
  if (url) t = (url[1] ?? "").split(/[?#]/)[0]?.split("/").slice(0, 2).join("/") ?? ""
  const m = t.match(/^([A-Za-z0-9][A-Za-z0-9_.-]{0,99})\/([A-Za-z0-9_.-]{1,100})$/)
  const name = m?.[2]?.replace(/\.git$/, "")
  return m && name && name !== "." && name !== ".." ? `${m[1] ?? ""}/${name}` : null
}

export function filterRepos(repos: ReadonlyArray<GithubRepo>, query: string) {
  const words = query
    .toLowerCase()
    .split(/[\s/]+/)
    .filter(Boolean)
  return repos.filter((r) => words.every((w) => r.full_name.toLowerCase().includes(w)))
}

export function mergeRepos(listed: ReadonlyArray<GithubRepo>, found: ReadonlyArray<GithubRepo>) {
  const seen = new Set(listed.map((r) => r.full_name.toLowerCase()))
  return [...listed, ...found.filter((r) => !seen.has(r.full_name.toLowerCase()))]
}

const SOURCE_KEY = "ia.newProjectSource"
export type ProjectSource = "folder" | "github"

export function loadProjectSource(): ProjectSource {
  try {
    return localStorage.getItem(SOURCE_KEY) === "github" ? "github" : "folder"
  } catch {
    return "folder"
  }
}

export function saveProjectSource(source: ProjectSource) {
  try {
    localStorage.setItem(SOURCE_KEY, source)
  } catch {}
}
