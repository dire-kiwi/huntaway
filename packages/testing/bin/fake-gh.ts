// Stand-in `gh` CLI backed by $HUNTAWAY_FAKE_GH_STATE JSON file (see src/fakeGitHub.ts).
import { execFileSync } from "node:child_process"
import { mkdirSync, readFileSync, renameSync, rmdirSync, statSync, writeFileSync } from "node:fs"
import { contributedQuery, gitProtocol, repoClone, repoCreate, reposApi } from "./fake-gh-repos.ts"
import type { FakeAccount, FakeCheck, FakeGitHubState, FakeIssue, FakePull, FakeRemark, FakeRepo, Json } from "./fake-gh-state.ts"
import { parse } from "./lib.ts"

const NOW = "2026-11-12T00:00:00Z"
const ZERO_OID = "0000000000000000000000000000000000000000"
const BAD_CREDS = "HTTP 401: Bad credentials (https://api.github.com/graphql)\nTry authenticating with:  gh auth login"
const HTTP_404 = "gh: Not Found (HTTP 404)"
const env = process.env
const argv = process.argv.slice(2)
const statePath = env["HUNTAWAY_FAKE_GH_STATE"]

class Failure extends Error {
  readonly code: number
  readonly stdout: string
  constructor(message: string, code = 1, stdout = "") {
    super(message)
    this.code = code
    this.stdout = stdout
  }
}
const fail = (message: string, code = 1): never => {
  throw new Failure(message, code)
}
const graphqlFail = (message: string): never => {
  throw new Failure(`gh: ${message}`, 1, `${JSON.stringify({ errors: [{ message }] })}\n`)
}
const sleepSync = (ms: number) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms)

const withState = <A>(f: (state: FakeGitHubState) => A): A => {
  if (statePath === undefined) return fail("fake gh: HUNTAWAY_FAKE_GH_STATE isn't set")
  const lock = `${statePath}.lock`
  let held = false
  for (let i = 0; i < 1000 && !held; i++) {
    try {
      mkdirSync(lock)
      held = true
    } catch {
      sleepSync(5)
    }
  }
  if (!held) return fail(`fake gh: ${lock} is held`)
  try {
    const state: FakeGitHubState = JSON.parse(readFileSync(statePath, "utf8"))
    try {
      return f(state)
    } finally {
      const tmp = `${statePath}.${process.pid}.tmp`
      writeFileSync(tmp, `${JSON.stringify(state, null, 2)}\n`)
      renameSync(tmp, statePath)
    }
  } finally {
    rmdirSync(lock)
  }
}

const BOOLEAN = new Set(
  "draft fill comments name-only merge squash rebase auto delete-branch paginate log-failed web include help version admin force silent private public internal push".split(
    " ",
  ),
)
const SHORT: Record<string, string> = { R: "repo", X: "method", f: "raw-field", F: "field", q: "jq", b: "body", t: "title", B: "base", s: "state", L: "limit" }

interface Parsed {
  positional: Array<string>
  flags: Map<string, Array<string>>
}

const parseArgs = (args: Array<string>, api: boolean): Parsed => {
  const positional: Array<string> = []
  const flags = new Map<string, Array<string>>()
  const add = (k: string, v: string) => flags.set(k, [...(flags.get(k) ?? []), v])
  for (let i = 0; i < args.length; i++) {
    const a = args[i] ?? ""
    if (a === "--") {
      positional.push(...args.slice(i + 1))
      break
    }
    if (a.startsWith("--")) {
      const eq = a.indexOf("=")
      const name = eq >= 0 ? a.slice(2, eq) : a.slice(2)
      add(name, eq >= 0 ? a.slice(eq + 1) : BOOLEAN.has(name) ? "true" : (args[++i] ?? ""))
    } else if (a.startsWith("-") && a.length > 1) {
      const letter = a[1] ?? ""
      const name = api && letter === "H" ? "header" : (SHORT[letter] ?? letter)
      const rest = a.slice(2)
      add(name, BOOLEAN.has(name) ? "true" : rest !== "" ? (rest.startsWith("=") ? rest.slice(1) : rest) : (args[++i] ?? ""))
    } else positional.push(a)
  }
  return { positional, flags }
}

const one = (p: Parsed, k: string): string | null => p.flags.get(k)?.[0] ?? null
const yes = (p: Parsed, k: string) => p.flags.has(k)
const scalarStr = (v: unknown): string => (typeof v === "string" ? v : typeof v === "number" || typeof v === "boolean" ? String(v) : "")
const inStack = (pr: FakePull) => pr.stack !== null && pr.stack !== undefined
const pullsOf = (repo: FakeRepo) => repo.pulls ?? []

const actingAs = (state: FakeGitHubState): FakeAccount | null => {
  const accounts = state.accounts ?? []
  const dir = env["GH_CONFIG_DIR"]
  if (dir) {
    let hosts = ""
    try {
      hosts = readFileSync(`${dir}/hosts.yml`, "utf8")
    } catch {
      return fail(BAD_CREDS)
    }
    return accounts.find((a) => a.token === /oauth_token: "([^"]*)"/.exec(hosts)?.[1]) ?? fail(BAD_CREDS)
  }
  const host = env["GH_HOST"] ?? "github.com"
  return accounts.find((a) => a.host === host && a.active === true) ?? accounts.find((a) => a.host === host) ?? null
}

const git = (args: Array<string>): string | null => {
  try {
    return execFileSync("git", args, { cwd: process.cwd(), encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim()
  } catch {
    return null
  }
}

const hostKey = (host: string | null | undefined, owner: string, name: string) =>
  !host || host === "github.com" ? `${owner}/${name}` : `${host}/${owner}/${name}`

const repoKey = (given: string): string | null => {
  let s = given.trim().replace(/\.git$/, "")
  const m = /^[a-z+]+:\/\/(?:[^@/]*@)?([^/:]+)(?::\d+)?\/([^/]+)\/([^/]+)\/?$/i.exec(s) ?? /^(?:[^@]*@)?([^:/]+):([^/]+)\/([^/]+)$/.exec(s)
  if (m !== null) return hostKey((m[1] ?? "").toLowerCase(), m[2] ?? "", m[3] ?? "")
  if (s.startsWith("github.com/")) s = s.slice(11)
  return /^[^/]+\/[^/]+(\/[^/]+)?$/.test(s) ? s : null
}

const repoOf = (state: FakeGitHubState, p: Parsed): string => {
  const given = one(p, "repo") ?? (env["GH_REPO"] || null)
  if (given !== null) return repoKey(given) ?? fail(`expected the "[HOST/]OWNER/REPO" format, got "${given}"`)
  const origin = git(["remote", "get-url", "origin"])
  return (origin === null ? null : repoKey(origin)) ?? state.defaultRepo ?? fail("could not determine base repo: no git remotes found")
}

const repoIn = (state: FakeGitHubState, key: string): FakeRepo => {
  state.repos ??= {}
  return state.repos[key] ?? fail(`GraphQL: Could not resolve to a Repository with the name '${key}'. (repository)`)
}

const webHost = (key: string) => (key.split("/").length === 3 ? key.split("/")[0] : "github.com")
const ownerName = (key: string) => key.split("/").slice(-2).join("/")
const prUrl = (key: string, n: number) => `https://${webHost(key)}/${ownerName(key)}/pull/${n}`
const json = (v: unknown) => `${JSON.stringify(v, null, 2)}\n`

const pickFields = (v: unknown, fields: Array<string>): unknown => {
  if (Array.isArray(v)) return v.map((x) => pickFields(x, fields))
  const o: object = typeof v === "object" && v !== null ? v : {}
  return Object.fromEntries(fields.map((f): [string, unknown] => [f, (Reflect.get(o, f) as unknown) ?? null]))
}

const shown = (p: Parsed, value: unknown): string => {
  const fields = one(p, "json")
  let out = fields === null ? value : pickFields(value, fields.split(",").filter(Boolean))
  const jq = one(p, "jq")
  if (jq !== null) {
    for (const k of jq.split(".").filter(Boolean)) out = typeof out === "object" && out !== null ? (Reflect.get(out, k) as unknown) : undefined
    return typeof out === "string" ? `${out}\n` : json(out ?? null)
  }
  return json(out)
}

const bucketConclusion = (b: string, fallback: string | null) => (b === "pass" ? "SUCCESS" : b === "fail" ? "FAILURE" : b === "skipping" ? "SKIPPED" : fallback)

const checkRun = (c: FakeCheck) => ({
  __typename: "CheckRun",
  name: c.name,
  status: c.bucket === "pending" ? "IN_PROGRESS" : "COMPLETED",
  conclusion: bucketConclusion(c.bucket, ""),
  workflowName: c.workflow ?? "",
  detailsUrl: c.link ?? "",
  startedAt: c.startedAt ?? NOW,
  completedAt: c.completedAt ?? (c.bucket === "pending" ? null : NOW),
})

const prView = (key: string, pr: FakePull) => ({
  number: pr.number,
  title: pr.title,
  body: pr.body,
  state: pr.state,
  isDraft: pr.isDraft ?? false,
  url: prUrl(key, pr.number),
  author: { login: pr.author ?? "" },
  headRefName: pr.head,
  baseRefName: pr.base,
  headRefOid: pr.headOid ?? ZERO_OID,
  isCrossRepository: pr.isCrossRepository ?? false,
  mergeable: pr.mergeable ?? "MERGEABLE",
  mergeStateStatus: pr.mergeStateStatus ?? (pr.mergeable === "CONFLICTING" ? "DIRTY" : "CLEAN"),
  reviewDecision: pr.reviewDecision ?? "",
  statusCheckRollup: (pr.checks ?? []).map(checkRun),
  comments: (pr.comments ?? []).map((c) => ({
    author: { login: c.author },
    body: c.body,
    createdAt: c.createdAt ?? NOW,
    authorAssociation: c.authorAssociation ?? "NONE",
  })),
  reviews: (pr.reviews ?? []).map((r) => ({
    author: { login: r.author },
    state: r.state,
    body: r.body ?? "",
    submittedAt: r.submittedAt ?? NOW,
    authorAssociation: r.authorAssociation ?? "NONE",
  })),
  updatedAt: NOW,
  mergedAt: pr.merged_at ?? null,
  closed: pr.state !== "OPEN",
})

const stackPlace = (repo: FakeRepo | undefined, pr: FakePull) => {
  if (!inStack(pr)) return null
  const list = repo?.stacks?.[String(pr.stack)] ?? []
  return { number: pr.stack, position: list.indexOf(pr.number) + 1, size: list.length }
}

const prRest = (key: string, pr: FakePull, repo?: FakeRepo) => ({
  number: pr.number,
  title: pr.title,
  body: pr.body,
  state: pr.state === "OPEN" ? "open" : "closed",
  merged: pr.state === "MERGED",
  merged_at: pr.merged_at ?? null,
  html_url: prUrl(key, pr.number),
  head: { ref: pr.head, sha: pr.headOid ?? ZERO_OID },
  base: { ref: pr.base },
  draft: pr.isDraft ?? false,
  stack: stackPlace(repo, pr),
  mergeable_state: pr.mergeableState ?? (pr.mergeable === "CONFLICTING" ? "dirty" : "clean"),
})

const currentBranch = () => git(["symbolic-ref", "--short", "HEAD"])

const findPr = (state: FakeGitHubState, p: Parsed, target: string | undefined): { key: string; pr: FakePull } => {
  let ref = target
  const url = ref === undefined ? null : /^https?:\/\/([^/]+)\/([^/]+)\/([^/]+)\/pull\/(\d+)/.exec(ref)
  const key = url !== null ? hostKey(url[1], url[2] ?? "", url[3] ?? "") : repoOf(state, p)
  if (url !== null) ref = url[4]
  const repo = repoIn(state, key)
  if (ref !== undefined && /^\d+$/.test(ref)) {
    const n = Number(ref)
    const pr = pullsOf(repo).find((x) => x.number === n)
    return pr === undefined ? fail(`GraphQL: Could not resolve to a PullRequest with the number of ${n}. (repository.pullRequest)`) : { key, pr }
  }
  const branch = ref ?? currentBranch() ?? fail("could not determine the current branch")
  const all = pullsOf(repo).filter((x) => x.head === branch)
  const pr = all.find((x) => x.state === "OPEN") ?? all.at(-1)
  return pr === undefined ? fail(`no pull requests found for branch "${branch}"`) : { key, pr }
}

const prCommand = (state: FakeGitHubState, as: FakeAccount | null, sub: string | undefined, p: Parsed): string => {
  const target = p.positional[2]
  switch (sub ?? "") {
    case "create": {
      const key = repoOf(state, p)
      const repo = repoIn(state, key)
      const head = one(p, "head") ?? currentBranch() ?? fail("could not determine the current branch")
      const base = one(p, "base") ?? repo.default_branch ?? "main"
      const open = pullsOf(repo).find((x) => x.head === head && x.base === base && x.state === "OPEN")
      if (open !== undefined) fail(`a pull request for branch "${head}" into branch "${base}" already exists:\n${prUrl(key, open.number)}`)
      const title = one(p, "title") ?? (yes(p, "fill") ? head : fail("must provide `--title` and `--body` (or `--fill`) when not running interactively"))
      const number = Math.max(0, ...pullsOf(repo).map((x) => x.number), ...(repo.issues ?? []).map((x) => x.number)) + 1
      const headOid = git(["rev-parse", head]) ?? undefined
      const created: FakePull = {
        number,
        title,
        body: one(p, "body") ?? "",
        state: "OPEN",
        isDraft: yes(p, "draft"),
        head,
        base,
        ...(headOid === undefined ? {} : { headOid }),
        author: as?.login ?? "",
        checks: [],
        comments: [],
        reviews: [],
        stack: null,
        merged_at: null,
      }
      repo.pulls = [...pullsOf(repo), created]
      return `${prUrl(key, number)}\n`
    }
    case "view": {
      const { key, pr } = findPr(state, p, target)
      return shown(p, prView(key, pr))
    }
    case "list": {
      const key = repoOf(state, p)
      const [want, author] = [(one(p, "state") ?? "open").toUpperCase(), one(p, "author")]
      const list = pullsOf(repoIn(state, key))
        .filter((x) => (want === "ALL" || x.state === want) && (one(p, "head") ?? x.head) === x.head && (one(p, "base") ?? x.base) === x.base)
        .filter((x) => author === null || (author === "@me" ? x.author === as?.login : x.author === author))
        .toReversed()
        .slice(0, Number(one(p, "limit") ?? 30))
        .map((x) => prView(key, x))
      return shown(p, list)
    }
    case "checks": {
      const { pr } = findPr(state, p, target)
      const checks = pr.checks ?? []
      if (checks.length === 0) fail(`no checks reported on the '${pr.head}' branch`)
      const out = shown(p, checks)
      if (checks.some((c) => c.bucket === "pending")) throw new Failure(out, 8)
      return out
    }
    case "diff": {
      const diff = findPr(state, p, target).pr.diff ?? ""
      return yes(p, "name-only") ? [...diff.matchAll(/^diff --git a\/(\S+) b\//gm)].map((m) => `${m[1]}\n`).join("") : diff
    }
    case "comment": {
      const { key, pr } = findPr(state, p, target)
      const body = one(p, "body") ?? fail("--body required when not running interactively")
      pr.comments = [...(pr.comments ?? []), { author: as?.login ?? "", body, createdAt: NOW }]
      return `${prUrl(key, pr.number)}#issuecomment-${pr.comments.length}\n`
    }
    case "edit": {
      const { key, pr } = findPr(state, p, target)
      pr.title = one(p, "title") ?? pr.title
      pr.body = one(p, "body") ?? pr.body
      const base = one(p, "base")
      if (base !== null && base !== pr.base && inStack(pr)) fail(`GraphQL: Cannot change the base branch of a pull request in a stack (updatePullRequest)`)
      pr.base = base ?? pr.base
      return `${prUrl(key, pr.number)}\n`
    }
    case "merge": {
      const { pr } = findPr(state, p, target)
      if (pr.state !== "OPEN") fail(`Pull request #${pr.number} (${pr.title}) can't be merged: it is ${pr.state.toLowerCase()}`)
      if (inStack(pr)) fail(`GraphQL: Pull request #${pr.number} is in a stack: merge it with the merge-async API (mergePullRequest)`)
      if (pr.mergeable === "CONFLICTING") fail(`Pull request #${pr.number} is not mergeable: the merge commit cannot be cleanly created.`)
      pr.mergeMethod = yes(p, "squash") ? "squash" : yes(p, "rebase") ? "rebase" : "merge"
      if (yes(p, "auto")) {
        pr.autoMerge = true
        return `✓ Pull request #${pr.number} will be automatically merged via ${pr.mergeMethod} when all requirements are met\n`
      }
      pr.state = "MERGED"
      pr.merged_at = NOW
      if (yes(p, "delete-branch")) pr.deletedBranch = true
      return `✓ Merged pull request #${pr.number} (${pr.title})\n`
    }
    case "close": {
      const { pr } = findPr(state, p, target)
      pr.state = "CLOSED"
      return `✓ Closed pull request #${pr.number} (${pr.title})\n`
    }
    default:
      return fail(`unknown command "${sub ?? ""}" for "gh pr"`)
  }
}

const issueCommand = (state: FakeGitHubState, as: FakeAccount | null, sub: string | undefined, p: Parsed): string => {
  const key = repoOf(state, p)
  const repo = repoIn(state, key)
  const issues = repo.issues ?? []
  const issueUrl = (n: number) => `https://${webHost(key)}/${ownerName(key)}/issues/${n}`
  const find = (ref: string | undefined) =>
    issues.find((x) => x.number === Number(/(\d+)$/.exec(ref ?? "")?.[1] ?? Number.NaN)) ??
    fail(`GraphQL: Could not resolve to an issue or pull request with the number of ${ref ?? ""}. (repository.issue)`)
  const view = (x: FakeIssue) => ({
    number: x.number,
    title: x.title,
    body: x.body,
    state: x.state,
    url: issueUrl(x.number),
    author: { login: x.author ?? "" },
    assignees: [],
    labels: (x.labels ?? []).map((name) => ({ name })),
    comments: (x.comments ?? []).map((c) => ({ author: { login: c.author }, body: c.body })),
    createdAt: NOW,
    updatedAt: NOW,
  })
  switch (sub ?? "") {
    case "view":
      return shown(p, view(find(p.positional[2])))
    case "list": {
      const want = (one(p, "state") ?? "open").toUpperCase()
      return shown(p, issues.filter((x) => want === "ALL" || x.state === want).map(view))
    }
    case "create": {
      const number = Math.max(0, ...issues.map((x) => x.number), ...pullsOf(repo).map((x) => x.number)) + 1
      const title = one(p, "title") ?? fail("must provide `--title`")
      repo.issues = [...issues, { number, title, body: one(p, "body") ?? "", state: "OPEN", author: as?.login ?? "", labels: p.flags.get("label") ?? [] }]
      return `${issueUrl(number)}\n`
    }
    case "comment": {
      const issue = find(p.positional[2])
      issue.comments = [...(issue.comments ?? []), { author: as?.login ?? "", body: one(p, "body") ?? fail("--body required") }]
      return `${issueUrl(issue.number)}#issuecomment-${issue.comments.length}\n`
    }
    default:
      return fail(`unknown command "${sub ?? ""}" for "gh issue"`)
  }
}

const runCommand = (state: FakeGitHubState, sub: string | undefined, p: Parsed): string => {
  const repo = repoIn(state, repoOf(state, p))
  const runs = repo.runs ?? []
  if (sub === "list")
    return shown(
      p,
      runs
        .filter((r) => (one(p, "branch") ?? r.headBranch) === r.headBranch && (one(p, "workflow") ?? r.workflowName) === r.workflowName)
        .slice(0, Number(one(p, "limit") ?? 20)),
    )
  if (sub === "view" && one(p, "job") !== null) {
    const job = one(p, "job") ?? ""
    return repo.jobs?.[job] ?? fail(`HTTP 404: Not Found (https://api.github.com/repos/jobs/${job})`)
  }
  if (sub === "view") {
    const id = Number(p.positional[2] ?? Number.NaN)
    const run = runs.find((r) => r.databaseId === id) ?? fail(`HTTP 404: Not Found (https://api.github.com/repos/run/${id})`)
    return yes(p, "log-failed") ? (run.log ?? "") : `${run.workflowName ?? ""} · ${run.databaseId}\n${run.status ?? ""} ${run.conclusion ?? ""}\n`
  }
  return fail(`unknown command "${sub ?? ""}" for "gh run"`)
}

const fieldsOf = (p: Parsed): Json => {
  const out: Json = {}
  for (const f of p.flags.get("raw-field") ?? []) out[f.slice(0, f.indexOf("="))] = f.slice(f.indexOf("=") + 1)
  for (const f of p.flags.get("field") ?? []) {
    const eq = f.indexOf("=")
    const raw = f.slice(eq + 1)
    const [val, name] = [parse(raw) ?? raw, f.slice(0, eq)]
    if (name.endsWith("[]")) {
      const k = name.slice(0, -2)
      out[k] = [...(Array.isArray(out[k]) ? out[k] : []), val]
    } else out[name] = val
  }
  return out
}

const merge = (pr: FakePull, method: string, repo?: FakeRepo) => {
  Object.assign(pr, { state: "MERGED", merged_at: NOW, mergeMethod: method, mergeAsyncPending: false })
  if (repo !== undefined && inStack(pr)) {
    const k = String(pr.stack)
    const list = repo.stacks?.[k] ?? []
    const above = pullsOf(repo).find((x) => x.number === list[list.indexOf(pr.number) + 1])
    if (repo.stacks !== undefined) repo.stacks = { ...repo.stacks, [k]: list.filter((n) => n !== pr.number) }
    if (above !== undefined) {
      above.base = pr.base
      if (above.rebasedTo !== undefined) above.headOid = above.rebasedTo
      else above.mergeableState = "dirty"
    }
  }
}

const contextNode = (c: FakeCheck, i: number) => {
  if (c.kind === "status")
    return {
      __typename: "StatusContext",
      context: c.name,
      state: c.bucket === "pass" ? "SUCCESS" : c.bucket === "fail" ? "FAILURE" : "PENDING",
      targetUrl: c.link ?? null,
      createdAt: c.startedAt ?? NOW,
      isRequired: c.required ?? false,
    }
  const pending = c.bucket === "pending"
  return {
    __typename: "CheckRun",
    databaseId: c.id ?? 1000 + i,
    name: c.name,
    status: pending ? "IN_PROGRESS" : "COMPLETED",
    conclusion: pending ? null : (c.conclusion ?? bucketConclusion(c.bucket, null)),
    detailsUrl: c.link ?? null,
    isRequired: c.required ?? false,
    checkSuite:
      c.workflow === undefined
        ? null
        : { databaseId: c.suite?.id ?? 1, status: c.suite?.status ?? (pending ? "IN_PROGRESS" : "COMPLETED"), workflowRun: { workflow: { name: c.workflow } } },
  }
}

const remarkNode = (r: FakeRemark, id: string, url: string, extra: Json) =>
  Object.assign(
    {
      id: r.id ?? id,
      author: { __typename: r.bot === true ? "Bot" : "User", login: r.author },
      authorAssociation: r.authorAssociation ?? "NONE",
      url: r.url ?? url,
    },
    extra,
  )

const threadsOf = (key: string, pr: FakePull, after: string | null) => {
  const all = pr.reviewThreads ?? []
  const [size, start] = [pr.threadsPage ?? 100, after === null ? 0 : Number(after)]
  const nodes = all.slice(start, start + size).map((t, i) => ({
    path: t.path,
    comments: {
      nodes: t.comments.map((c, j) =>
        remarkNode(c, `t${start + i}c${j}`, `${prUrl(key, pr.number)}#discussion_t${start + i}c${j}`, {
          body: c.body,
          createdAt: c.createdAt ?? NOW,
          path: t.path,
          line: c.line ?? null,
          originalLine: c.line ?? null,
        }),
      ),
    },
  }))
  const next = start + size
  return { pageInfo: { hasNextPage: next < all.length, endCursor: next < all.length ? String(next) : null }, nodes }
}

const prNode = (key: string, pr: FakePull, after: string | null) => {
  const v = prView(key, pr)
  return {
    url: v.url,
    number: pr.number,
    title: pr.title,
    state: pr.state,
    isDraft: v.isDraft,
    baseRefName: pr.base,
    headRefOid: v.headRefOid,
    mergeable: v.mergeable,
    mergeStateStatus: v.mergeStateStatus,
    reviewDecision: pr.reviewDecision ?? null,
    commits: { nodes: [{ commit: { oid: v.headRefOid, statusCheckRollup: { contexts: { nodes: (pr.checks ?? []).map(contextNode) } } } }] },
    comments: {
      nodes: (pr.comments ?? []).map((c, i) => remarkNode(c, `c${i}`, `${v.url}#issuecomment-${i + 1}`, { body: c.body, createdAt: c.createdAt ?? NOW })),
    },
    reviews: {
      nodes: (pr.reviews ?? []).map((r, i) =>
        remarkNode(r, `r${i}`, `${v.url}#pullrequestreview-${i + 1}`, { state: r.state, body: r.body ?? "", submittedAt: r.submittedAt ?? NOW }),
      ),
    },
    reviewThreads: threadsOf(key, pr, after),
  }
}

const graphql = (state: FakeGitHubState, as: FakeAccount | null, p: Parsed): unknown => {
  const vars = fieldsOf(p)
  const host = one(p, "hostname") ?? env["GH_HOST"] ?? "github.com"
  if (vars["o0"] !== undefined) {
    const data: Record<string, unknown> = {}
    const errors: Array<{ message: string }> = []
    for (let i = 0; vars[`o${i}`] !== undefined; i++) {
      const key = hostKey(host, scalarStr(vars[`o${i}`]), scalarStr(vars[`n${i}`]))
      const n = Number(vars[`p${i}`])
      const pr = state.repos?.[key]?.pulls?.find((x) => x.number === n)
      if (pr?.unreadable !== undefined) return graphqlFail(pr.unreadable)
      if (pr === undefined) {
        errors.push({ message: `Could not resolve to a PullRequest with the number of ${n}.` })
        data[`pr${i}`] = { pullRequest: null }
      } else {
        const node = prNode(key, pr, null)
        data[`pr${i}`] = { pullRequest: { state: node.state, headRefOid: node.headRefOid, commits: node.commits } }
      }
    }
    return errors.length === 0 ? { data } : { data, errors }
  }
  const [owner, name] = [scalarStr(vars["owner"]), scalarStr(vars["name"] ?? vars["repo"])]
  const key = hostKey(host, owner, name)
  const repo = state.repos?.[key] ?? graphqlFail(`Could not resolve to a Repository with the name '${owner}/${name}'.`)
  const n = Number(vars["number"])
  const pr = pullsOf(repo).find((x) => x.number === n) ?? graphqlFail(`Could not resolve to a PullRequest with the number of ${n}.`)
  if (pr.unreadable !== undefined) return graphqlFail(pr.unreadable)
  const after = vars["after"] === undefined ? null : scalarStr(vars["after"])
  return after !== null
    ? { data: { repository: { pullRequest: { reviewThreads: threadsOf(key, pr, after) } } } }
    : { data: { viewer: { login: as?.login ?? "" }, repository: { pullRequest: prNode(key, pr, null) } } }
}

const apiCommand = (state: FakeGitHubState, as: FakeAccount | null, p: Parsed): string => {
  const endpointGiven = p.positional[1] ?? fail("must pass an endpoint")
  const fields = fieldsOf(p)
  const method = (one(p, "method") ?? (Object.keys(fields).length > 0 ? "POST" : "GET")).toUpperCase()
  const out = (v: unknown) => shown({ positional: [], flags: new Map(p.flags.has("jq") ? [["jq", p.flags.get("jq") ?? []]] : []) }, v)
  if (endpointGiven === "graphql") return out(contributedQuery(state, as, scalarStr(fields["query"])) ?? graphql(state, as, p))
  let endpoint = endpointGiven.replace(/^\//, "")
  if (endpoint.includes("{owner}") || endpoint.includes("{repo}")) {
    const [owner, name] = ownerName(repoOf(state, p)).split("/")
    endpoint = endpoint.replaceAll("{owner}", owner ?? "").replaceAll("{repo}", name ?? "")
  }
  const host = one(p, "hostname")
  if (endpoint === "user") return out({ login: as?.login ?? "" })
  const listed = reposApi(state, as, endpoint, fields)
  if (listed !== undefined) return out(listed)
  const st = /^repos\/([^/]+)\/([^/]+)\/stacks(?:\/(\d+)\/(add|unstack))?$/.exec(endpoint)
  if (st !== null && method === "POST") {
    const repo = repoIn(state, hostKey(host, st[1] ?? "", st[2] ?? ""))
    const given = Array.isArray(fields["pull_requests"]) ? fields["pull_requests"].map(Number) : []
    const stacks: Record<string, ReadonlyArray<number>> = { ...repo.stacks }
    const prOf = (k: number) => pullsOf(repo).find((x) => x.number === k) ?? fail(`gh: Pull request #${k} not found (HTTP 422)`)
    if (st[4] === "unstack") {
      const list = stacks[st[3] ?? ""] ?? fail(HTTP_404)
      for (const k of list) prOf(k).stack = null
      delete stacks[st[3] ?? ""]
      repo.stacks = stacks
      return out({ number: Number(st[3]), pull_requests: [] })
    }
    for (const k of given) {
      const pr = prOf(k)
      if (pr.state !== "OPEN") fail(`gh: Pull request #${k} isn't open (HTTP 422)`)
      if (inStack(pr) && st[4] !== "add") fail(`gh: Pull request #${k} is in a stack already (HTTP 422)`)
    }
    const n = st[3] !== undefined ? Number(st[3]) : Math.max(0, ...Object.keys(stacks).map(Number)) + 1
    const list = st[3] !== undefined ? [...(stacks[st[3]] ?? fail(HTTP_404))] : []
    for (const k of given) {
      const below = list.length > 0 ? prOf(list[list.length - 1] ?? 0) : null
      if (below !== null && prOf(k).base !== below.head) fail(`gh: Pull request #${k} isn't based on #${below.number}'s branch (HTTP 422)`)
      prOf(k).stack = n
      list.push(k)
    }
    repo.stacks = { ...stacks, [String(n)]: list }
    return out({ number: n, pull_requests: list.map((k) => ({ number: k })) })
  }
  const m = /^repos\/([^/]+)\/([^/]+)(?:\/(pulls|stacks)\/(\d+)(?:\/(merge|merge-async)(?:\/([^/]+))?)?)?$/.exec(endpoint)
  if (m === null) return fail(HTTP_404)
  const key = hostKey(host, m[1] ?? "", m[2] ?? "")
  const repo = repoIn(state, key)
  if (m[3] === undefined) return out({ full_name: ownerName(key), default_branch: repo.default_branch ?? "main" })
  const n = Number(m[4])
  if (m[3] === "stacks") {
    const list = repo.stacks?.[String(n)] ?? fail(HTTP_404)
    return out({
      number: n,
      pull_requests: list.map((k) => {
        const pr = pullsOf(repo).find((x) => x.number === k)
        return { number: k, state: pr?.state === "OPEN" ? "open" : "closed", merged_at: pr?.merged_at ?? null }
      }),
    })
  }
  const pr = pullsOf(repo).find((x) => x.number === n) ?? fail(HTTP_404)
  if (m[5] === undefined) {
    if (method === "PATCH") {
      if (typeof fields["title"] === "string") pr.title = fields["title"]
      if (typeof fields["body"] === "string") pr.body = fields["body"]
      if (typeof fields["base"] === "string") {
        if (inStack(pr)) fail("gh: Cannot change the base branch of a pull request in a stack (HTTP 422)")
        pr.base = fields["base"]
      }
      if (fields["state"] === "closed") pr.state = "CLOSED"
    }
    return out(prRest(key, pr, repo))
  }
  if (m[5] === "merge") {
    if (method !== "PUT") return fail(HTTP_404)
    if (pr.state !== "OPEN") return fail("gh: Pull Request is not mergeable (HTTP 405)")
    merge(pr, scalarStr(fields["merge_method"]) || "merge", repo)
    return out({ merged: true, message: "Pull Request successfully merged" })
  }
  if (m[6] !== undefined) {
    if (pr.mergeAsyncPending === true) merge(pr, pr.mergeMethod ?? "merge", repo)
    return out({ status: pr.state === "MERGED" ? "merged" : "failed", details: pr.state === "MERGED" ? { sha: pr.headOid ?? "" } : { message: "not merged" } })
  }
  if (method !== "PUT") return fail(HTTP_404)
  const [how, mergeMethod] = [pr.mergeAsync ?? "merged", scalarStr(fields["merge_method"]) || "merge"]
  if (how === "failed") return out({ status: "failed", details: { message: "Merge conflict" } })
  if (how === "pending") {
    Object.assign(pr, { mergeAsyncPending: true, mergeMethod })
    return out({ status: "pending", details: { uuid: `u${pr.number}` } })
  }
  merge(pr, mergeMethod, repo)
  return out({ status: "merged", details: { sha: pr.headOid ?? "" } })
}

const authCommand = (state: FakeGitHubState, sub: string | undefined, p: Parsed): string => {
  const accounts = state.accounts ?? []
  if (sub === "token") {
    const [host, user] = [one(p, "hostname") ?? "github.com", one(p, "user")]
    const found = accounts.find((a) => a.host === host && (user === null ? a.active === true : a.login === user))
    return found === undefined ? fail(`no oauth token found for ${host}${user === null ? "" : ` account ${user}`}`) : `${found.token}\n`
  }
  if (sub === "status") {
    const hosts: Record<string, Array<Json>> = {}
    for (const a of accounts) (hosts[a.host] ??= []).push({ login: a.login, active: a.active === true, state: "success", host: a.host })
    return json({ hosts })
  }
  return fail(`unknown command "${sub ?? ""}" for "gh auth"`)
}

const repoCommand = (state: FakeGitHubState, sub: string | undefined, p: Parsed): string => {
  if (sub === "clone") return repoClone(state, { fail, repoKey }, p.positional)
  if (sub === "create") return repoCreate(state, { fail, repoKey }, actingAs(state), p.positional, p.flags)
  if (sub !== "view") return fail(`unknown command "${sub ?? ""}" for "gh repo"`)
  const key = p.positional[2] === undefined ? repoOf(state, p) : (repoKey(p.positional[2]) ?? fail("bad repository"))
  const repo = repoIn(state, key)
  return shown(p, {
    nameWithOwner: ownerName(key),
    defaultBranchRef: { name: repo.default_branch ?? "main" },
    url: `https://${webHost(key)}/${ownerName(key)}`,
  })
}

const answer = (state: FakeGitHubState): string => {
  const route = state.routes?.[argv.join(" ")]
  if (route !== undefined) {
    const stdout = route.json === undefined ? (route.stdout ?? "") : json(route.json)
    if (route.code !== undefined && route.code !== 0) {
      process.stdout.write(stdout)
      throw new Failure(route.stderr ?? "", route.code)
    }
    if (route.stderr !== undefined) process.stderr.write(route.stderr)
    return stdout
  }
  if (argv[0] === "--version") return "gh version 2.0.0 (fake)\n"
  if (argv.includes("--help") || argv.includes("-h")) {
    const words = argv.filter((a) => !a.startsWith("-"))
    return state.help?.[`${words[0] ?? ""} ${words[1] ?? ""}`] ?? state.help?.[words[0] ?? ""] ?? fail(`unknown command "${words.join(" ")}" for "gh"`)
  }
  const [command, sub] = argv
  const p = parseArgs(argv, command === "api")
  if (command === "auth") return authCommand(state, sub, p)
  if (command === "config" && sub === "get" && p.positional[2] === "git_protocol") return gitProtocol(state, one(p, "host"))
  const as = actingAs(state)
  const commands: Record<string, () => string> = {
    pr: () => prCommand(state, as, sub, p),
    issue: () => issueCommand(state, as, sub, p),
    run: () => runCommand(state, sub, p),
    api: () => apiCommand(state, as, p),
    repo: () => repoCommand(state, sub, p),
  }
  return commands[command ?? ""]?.() ?? fail(`unknown command "${command ?? ""}" for "gh"`)
}

const configModes = (): Array<string> | null => {
  const dir = env["GH_CONFIG_DIR"]
  if (!dir) return null
  try {
    return [dir, `${dir}/hosts.yml`].map((path) => (statSync(path).mode & 0o777).toString(8))
  } catch {
    return null
  }
}

const main = (): number => {
  try {
    const out = withState((state) => {
      let as: string | null = null
      try {
        as = argv[0] === "auth" ? null : (actingAs(state)?.login ?? null)
      } catch {
        as = null
      }
      state.calls = [
        ...(state.calls ?? []),
        {
          args: argv,
          cwd: process.cwd(),
          as,
          host: env["GH_HOST"] ?? null,
          repo: env["GH_REPO"] ?? null,
          envToken: ["GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"].some((v) => (env[v] ?? "") !== ""),
          configDir: env["GH_CONFIG_DIR"] ?? null,
          configModes: configModes(),
          dbus: env["DBUS_SESSION_BUS_ADDRESS"] ?? null,
        },
      ]
      return answer(state)
    })
    process.stdout.write(out)
    return 0
  } catch (e) {
    if (e instanceof Failure) {
      process.stdout.write(e.stdout)
      if (e.code === 8) process.stdout.write(e.message)
      else process.stderr.write(e.message.endsWith("\n") || e.message === "" ? e.message : `${e.message}\n`)
      return e.code
    }
    process.stderr.write(`fake gh: ${e instanceof Error ? e.message : String(e)}\n`)
    return 1
  }
}

process.on("SIGTERM", () => process.exit(143))
process.exitCode = main()
