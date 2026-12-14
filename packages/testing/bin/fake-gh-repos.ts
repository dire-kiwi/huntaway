import { execFileSync } from "node:child_process"
import type { FakeAccount, FakeRepo, FakeGitHubState, Json } from "./fake-gh-state.ts"

export interface Helpers {
  readonly fail: (message: string, code?: number) => never
  readonly repoKey: (given: string) => string | null
}

const ownerOf = (key: string) => key.split("/").at(-2) ?? ""
const nameOf = (key: string) => key.split("/").at(-1) ?? ""
const hostOf = (key: string) => (key.split("/").length === 3 ? (key.split("/")[0] ?? "github.com") : "github.com")

const rest = (key: string, r: FakeRepo) => ({
  full_name: `${ownerOf(key)}/${nameOf(key)}`,
  name: nameOf(key),
  description: r.description ?? null,
  private: r.private ?? false,
  fork: r.fork ?? false,
  archived: r.archived ?? false,
  pushed_at: r.pushed_at ?? null,
  html_url: `https://${hostOf(key)}/${ownerOf(key)}/${nameOf(key)}`,
})

const gitPlain = (args: Array<string>, cwd?: string) => {
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("GIT_CONFIG_")))
  return execFileSync("git", args, { cwd, env, stdio: ["ignore", "pipe", "pipe"], encoding: "utf8" })
}

export const reposApi = (state: FakeGitHubState, as: FakeAccount | null, endpoint: string, fields: Json): unknown => {
  const login = as?.login ?? ""
  const all = Object.entries(state.repos ?? {})
  if (endpoint.startsWith("user/repos")) {
    const page = Number(new URLSearchParams(endpoint.slice(endpoint.indexOf("?") + 1)).get("page") ?? "1")
    return all
      .filter(([k, r]) => ownerOf(k) === login || (r.collaborators ?? []).includes(login))
      .map(([k, r]) => rest(k, r))
      .toSorted((a, b) => (b.pushed_at ?? "").localeCompare(a.pushed_at ?? ""))
      .slice((page - 1) * 100, page * 100)
  }
  if (endpoint.startsWith("user/orgs")) return (state.orgs?.[login] ?? []).map((o) => ({ login: o }))
  if (endpoint.startsWith("search/repositories")) {
    const q = typeof fields["q"] === "string" ? fields["q"] : ""
    const tokens = q.split(/\s+/).filter(Boolean)
    const words = tokens.filter((w) => !w.includes(":")).map((w) => w.toLowerCase())
    const users = new Set(tokens.filter((w) => w.startsWith("user:")).map((w) => w.slice(5).toLowerCase()))
    const items = all
      .filter(([k]) => users.has(ownerOf(k).toLowerCase()) && words.every((w) => nameOf(k).toLowerCase().includes(w)))
      .map(([k, r]) => rest(k, r))
    return { total_count: items.length, items }
  }
  return undefined
}

export const contributedQuery = (state: FakeGitHubState, as: FakeAccount | null, query: string): unknown => {
  if (!query.includes("repositoriesContributedTo")) return undefined
  const login = as?.login ?? ""
  const nodes = Object.entries(state.repos ?? {})
    .filter(([k, r]) => ownerOf(k) !== login && (r.contributors ?? []).includes(login))
    .map(([k, r]) => {
      const x = rest(k, r)
      return {
        nameWithOwner: x.full_name,
        name: x.name,
        description: x.description,
        isPrivate: x.private,
        isFork: x.fork,
        isArchived: x.archived,
        pushedAt: x.pushed_at,
        url: x.html_url,
      }
    })
  return { data: { viewer: { repositoriesContributedTo: { nodes } } } }
}

export const repoClone = (state: FakeGitHubState, h: Helpers, positional: Array<string>): string => {
  const given = positional[2] ?? h.fail("repo clone: a repository is required")
  const dest = positional[3] ?? nameOf(given)
  const key = h.repoKey(given) ?? h.fail(`expected the "[HOST/]OWNER/REPO" format, got "${given}"`)
  const repo = state.repos?.[key] ?? h.fail(`GraphQL: Could not resolve to a Repository with the name '${ownerOf(key)}/${nameOf(key)}'. (repository)`)
  if (repo.cloneFails !== undefined) h.fail(repo.cloneFails)
  const source = repo.source ?? h.fail(`fake gh: ${key} has no source folder to clone`)
  try {
    gitPlain(["clone", "-q", ...(repo.cloneBreaks === "checkout" ? ["--no-checkout"] : []), source, dest])
  } catch (e) {
    h.fail(`git clone failed: ${e instanceof Error ? e.message : String(e)}`)
  }
  const url = given.includes("@") ? given : `https://${hostOf(key)}/${ownerOf(key)}/${nameOf(key)}.git`
  gitPlain(["-C", dest, "remote", "set-url", "origin", url])
  if (repo.cloneBreaks === "checkout")
    h.fail("error: external filter 'false' failed\nfatal: README: smudge filter broken failed\nwarning: Clone succeeded, but checkout failed.")
  if (repo.cloneBreaks === "after") h.fail("failed to run git: couldn't fetch upstream")
  return ""
}

export const repoCreate = (
  state: FakeGitHubState,
  h: Helpers,
  as: FakeAccount | null,
  positional: Array<string>,
  flags: Map<string, Array<string>>,
): string => {
  const given = positional[2] ?? h.fail("repo create: a name is required")
  const parts = given.split("/")
  const host = parts.length === 3 ? (parts[0] ?? "github.com") : "github.com"
  const owner = parts.length >= 2 ? (parts.at(-2) ?? "") : (as?.login ?? h.fail("fake gh: no account to own the repository"))
  const name = parts.at(-1) ?? ""
  const key = host === "github.com" ? `${owner}/${name}` : `${host}/${owner}/${name}`
  if (state.createFails !== undefined) h.fail(state.createFails)
  if (state.repos?.[key] !== undefined) h.fail("GraphQL: Name already exists on this account (createRepository)")
  const source = flags.get("source")?.[0] ?? h.fail("fake gh: --source is required")
  const repo: FakeRepo = { private: flags.has("private"), created: true, pushed: false, pushed_at: null }
  state.repos = { ...state.repos, [key]: repo }
  gitPlain(["-C", source, "remote", "add", flags.get("remote")?.[0] ?? "origin", `https://${host}/${owner}/${name}.git`])
  if (flags.has("push")) {
    if (state.pushFails !== undefined) h.fail(state.pushFails)
    repo.pushed = true
  }
  return `https://${host}/${owner}/${name}\n`
}

export const gitProtocol = (state: FakeGitHubState, host: string | null): string => `${state.gitProtocol?.[host ?? "github.com"] ?? "https"}\n`
