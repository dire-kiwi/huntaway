import { Option, Schema } from "effect"
import type { GithubAccount, GithubRepo } from "@huntaway/contracts"
import { accountName, parseAccount } from "@huntaway/shared"
import { field, str } from "../../platform/json.ts"

export const PAGES = 3
export const SEARCH_RESULTS = 50
export const CONTRIBUTED =
  "query=query { viewer { repositoriesContributedTo(first: 100, includeUserRepositories: false, " +
  "contributionTypes: [COMMIT, PULL_REQUEST, PULL_REQUEST_REVIEW, ISSUE, REPOSITORY]) { nodes { nameWithOwner name description isPrivate " +
  "isFork isArchived pushedAt url } } } }"
export const userReposPage = (n: number) => `user/repos?affiliation=owner,collaborator&sort=pushed&per_page=100&page=${n}`

export const restRepo = (r: unknown): GithubRepo | null => {
  const fullName = str(field(r, "full_name"))
  if (fullName === null) return null
  return {
    full_name: fullName,
    name: str(field(r, "name")) ?? fullName.split("/").pop() ?? fullName,
    description: str(field(r, "description")),
    private: field(r, "private") === true,
    fork: field(r, "fork") === true,
    archived: field(r, "archived") === true,
    pushed_at: str(field(r, "pushed_at")),
    url: str(field(r, "html_url")),
  }
}

export const graphqlRepo = (r: unknown): GithubRepo | null =>
  restRepo({
    full_name: field(r, "nameWithOwner"),
    name: field(r, "name"),
    description: field(r, "description"),
    private: field(r, "isPrivate"),
    fork: field(r, "isFork"),
    archived: field(r, "isArchived"),
    pushed_at: field(r, "pushedAt"),
    html_url: field(r, "url"),
  })

export const reposOf = (v: unknown, of: (r: unknown) => GithubRepo | null = restRepo): ReadonlyArray<GithubRepo> =>
  (Array.isArray(v) ? v : []).map(of).filter((r): r is GithubRepo => r !== null)

export const contributedOf = (v: unknown): ReadonlyArray<GithubRepo> =>
  reposOf(field(field(field(field(v, "data"), "viewer"), "repositoriesContributedTo"), "nodes"), graphqlRepo)

export const loginOf = (v: unknown): string | null => str(field(v, "login"))

export const orgsOf = (v: unknown): ReadonlyArray<string> =>
  (Array.isArray(v) ? v : []).map((o) => str(field(o, "login"))).filter((l): l is string => l !== null)

export const latestFirst = (repos: ReadonlyArray<GithubRepo>): ReadonlyArray<GithubRepo> => {
  const seen = new Set<string>()
  return repos
    .filter((r) => {
      const k = r.full_name.toLowerCase()
      if (seen.has(k)) return false
      seen.add(k)
      return true
    })
    .toSorted((a, b) => (a.pushed_at === b.pushed_at ? 0 : a.pushed_at === null ? 1 : b.pushed_at === null ? -1 : a.pushed_at < b.pushed_at ? 1 : -1))
}

const words = (s: string) => s.split(/[^A-Za-z0-9\-_.]/).filter((w) => w !== "")

export const searchQuery = (text: string, owners: ReadonlyArray<string>): string | null => {
  const slash = text.indexOf("/")
  const [os, name] =
    slash >= 0 ? [words(text.slice(0, slash)).length > 0 ? words(text.slice(0, slash)) : owners, words(text.slice(slash + 1))] : [owners, words(text)]
  if (os.length === 0 || (name.length === 0 && !text.includes("/"))) return null
  return `${name.join(" ")} in:name fork:true ${os.map((o) => `user:${o}`).join(" ")}`.trim()
}

const nameChars = (p: string) => p.length > 0 && p.length <= 100 && /^[A-Za-z0-9\-_.]+$/.test(p)

export const checkRepo = (given: string): string | null => {
  const s = given.trim()
  const base = s.endsWith(".git") ? s.slice(0, -4) : s
  const i = base.indexOf("/")
  if (i < 0) return null
  const [owner, name] = [base.slice(0, i), base.slice(i + 1)]
  return nameChars(owner) && !/^[-_.]/.test(owner) && nameChars(name) && name !== "." && name !== ".." ? `${owner}/${name}` : null
}

export const checkName = (given: string): string | null => {
  const s = given.trim()
  return nameChars(s) && s !== "." && s !== ".." ? s : null
}

export const ghError = (stderr: string): string => {
  const lines = stderr
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l !== "" && !l.startsWith("Cloning into"))
  return lines.length > 0 ? lines.slice(Math.max(0, lines.length - 6)).join(" ") : "gh failed"
}

const AuthStatus = Schema.Struct({
  hosts: Schema.Record(
    Schema.String,
    Schema.Array(Schema.Struct({ login: Schema.optional(Schema.Unknown), active: Schema.optional(Schema.Unknown), state: Schema.optional(Schema.Unknown) })),
  ),
})

export const accountsFromStatus = (v: unknown): ReadonlyArray<GithubAccount> =>
  Option.match(Schema.decodeUnknownOption(AuthStatus)(v), {
    onNone: () => [],
    onSome: ({ hosts }) =>
      Object.keys(hosts)
        .toSorted()
        .flatMap((host) =>
          (hosts[host] ?? []).flatMap((a) => {
            const account = typeof a.login === "string" ? parseAccount(`${host}/${a.login}`) : null
            return account === null
              ? []
              : [{ account: accountName(account), host: account.host, login: account.login, active: a.active === true, ok: a.state === "success" }]
          }),
        ),
  })

export const repoFolder = (repo: string): string => repo.slice(repo.indexOf("/") + 1)
