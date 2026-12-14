import { Effect } from "effect"
import type { Branch, Project, StartFrom, Task } from "@huntaway/contracts"
import { isMerged } from "../../tasks/checks.ts"
import type { GitShape } from "../Git.ts"
import type { GitHubAccessShape } from "../GitHubAccess.ts"
import { lines } from "../paths.ts"
import { fail, WorktreeFailed } from "./failed.ts"
import { github, pushRemote } from "./remote.ts"
import type { SshHostname } from "./remote.ts"
import { taskBase } from "./stacks.ts"
import type { Lookup } from "./stacks.ts"
import { fetchCommit, fetchUpstream, remoteBranch, upstream } from "./upstream.ts"

export interface Picked {
  readonly base: string | null
  readonly commit: readonly [string, string] | null
  readonly notes: ReadonlyArray<readonly ["info" | "warn", string]>
}

export interface PickDeps {
  readonly git: GitShape
  readonly gh: GitHubAccessShape
  readonly get: Lookup
  readonly ssh: SshHostname
  readonly account: string | null
  readonly note: (text: string) => Effect.Effect<void>
  readonly setUp: (other: Task) => Effect.Effect<Task, WorktreeFailed>
}

export const projectBase = (g: GitShape, repo: string, project: Pick<Project, "base_branch">) =>
  project.base_branch !== null && project.base_branch !== "" ? Effect.succeed(project.base_branch) : g.currentBranch(repo)

const picked = (base: string, note: string): Picked => ({ base, commit: null, notes: [["info", note]] })

export const pickStart = Effect.fnUntraced(function* (
  deps: PickDeps,
  task: Task,
  project: Project,
  repo: string,
  sf: StartFrom,
): Effect.fn.Return<Picked, WorktreeFailed> {
  const g = deps.git
  switch (sf.type) {
    case "branch": {
      const branch = sf.branch
      const rb = yield* remoteBranch(g, repo, branch)
      if (rb === null || (yield* g.commit(repo, `refs/heads/${branch}`)) !== null) return picked(branch, `Starting from branch ${branch}`)
      const [remote, name] = rb
      const follows = yield* upstream(g, repo, name)
      if (follows !== null && follows.remote === remote && follows.merge === `refs/heads/${name}`) return picked(name, `Starting from branch ${name}`)
      const up = yield* upstream(g, repo, branch)
      if (up === null) return yield* fail(`couldn't tell where ${branch} is fetched from`)
      yield* fetchUpstream(g, deps.gh, repo, up, deps.account).pipe(Effect.catch((e) => Effect.logWarning(`task ${task.id}: fetching ${branch}: ${e.reason}`)))
      const tip = yield* g.commit(repo, up.tracking)
      if (tip === null) return yield* fail(`branch ${branch} isn't in the repository (fetching it failed)`)
      return {
        base: null,
        commit: [tip, branch],
        notes: [
          [
            "info",
            `${branch} is on ${remote}, which this task's pull request doesn't go to, so starting from its latest commit ${tip.slice(0, 12)}: this task's pull request targets the base branch, with its commits too`,
          ],
        ],
      }
    }
    case "task": {
      const other = yield* deps.get(sf.task_id)
      if (other === null) return yield* fail("the task this one starts from was deleted")
      const key = other.key
      if (isMerged(other)) {
        const base = yield* taskBase(deps.get, other, project)
        return { base, commit: null, notes: [["info", `${key} is merged already, so starting from ${base ?? "the base branch"}`]] }
      }
      let branch: string
      if (other.branch !== null) branch = other.branch
      else if (other.use_worktree) {
        yield* deps.note(`Setting up ${key}'s worktree first, to start from its branch…`)
        const setUp = yield* deps.setUp(other).pipe(Effect.mapError((e) => new WorktreeFailed({ reason: `setting up ${key}'s worktree: ${e.reason}` })))
        if (setUp.branch === null) return yield* fail(`${key} has no branch to start from`)
        branch = setUp.branch
      } else return yield* fail(`${key} has no branch to start from: it doesn't use a worktree`)
      return picked(branch, `Lands after ${key}: starting from its branch ${branch}, which this task's pull request targets`)
    }
    case "pull_request": {
      const number = sf.number
      const named = sf.repo ?? null
      const gh = yield* github(g, deps.ssh, repo, yield* projectBase(g, repo, project))
      if (gh === null) return yield* fail(`${project.repo_path} isn't on GitHub, so it has no pull request #${number}`)
      if (named !== null && named.toLowerCase() !== gh.repo.toLowerCase()) {
        return yield* fail(`pull request #${number} is in ${named}, not in the project's repository ${gh.repo}`)
      }
      const pr = yield* deps.gh
        .pullRequest(repo, deps.account, String(number), gh.repo)
        .pipe(Effect.mapError((e) => new WorktreeFailed({ reason: `couldn't read pull request #${number} of ${gh.repo} with gh: ${e.reason}` })))
      if (pr === null) return yield* fail(`couldn't read pull request #${number} of ${gh.repo} with gh`)
      const { headRefName: head, baseRefName: base, headRefOid: oid } = pr
      if (head === "" || base === "" || oid === "") return yield* fail(`gh didn't say where pull request #${number} of ${gh.repo} is`)
      if (pr.state === "MERGED") return picked(base, `Pull request #${number} is merged already, so starting from its base ${base}`)
      const up = yield* upstream(g, repo, head)
      if (pr.state === "OPEN" && !pr.isCrossRepository && up !== null && up.remote === gh.remote && up.merge === `refs/heads/${head}`) {
        return picked(head, `Starting from pull request #${number}'s branch ${head}, which this task's pull request targets`)
      }
      yield* fetchCommit(g, deps.gh, repo, gh.remote, oid, deps.account).pipe(
        Effect.mapError((e) => new WorktreeFailed({ reason: `fetching pull request #${number}'s head ${oid}: ${e.reason}` })),
      )
      const why =
        pr.state === "OPEN"
          ? !pr.isCrossRepository
            ? `has its branch on ${gh.remote}, which ${head} alone doesn't follow here`
            : "is from a fork"
          : "is closed"
      return {
        base,
        commit: [oid, `pull request #${number}`],
        notes: [
          [
            "info",
            `Pull request #${number} ${why}, so starting from its head commit ${oid.slice(0, 12)} on top of ${base}: this task's pull request targets ${base}, with its commits too`,
          ],
        ],
      }
    }
    case "commit": {
      const sha = sf.commit
      let found = yield* g.commit(repo, sha)
      if (found === null) {
        const remote = (yield* pushRemote(g, repo, yield* projectBase(g, repo, project)))?.[0] ?? null
        if (remote === null || sha.length !== 40) return yield* fail(`commit ${sha} isn't in the repository (give its full SHA to fetch it)`)
        yield* fetchCommit(g, deps.gh, repo, remote, sha, deps.account).pipe(
          Effect.mapError((e) => new WorktreeFailed({ reason: `fetching commit ${sha}: ${e.reason}` })),
        )
        found = yield* g.commit(repo, sha)
        if (found === null) return yield* fail(`commit ${sha} isn't in the repository`)
      }
      const short = found.slice(0, 12)
      return { base: null, commit: [found, short], notes: [["info", `Starting from commit ${short}`]] }
    }
  }
  return yield* fail("unknown start_from")
})

export const branches = Effect.fnUntraced(function* (g: GitShape, repo: string) {
  const list = yield* g
    .ok(repo, ["for-each-ref", "--sort=-committerdate", "--count=400", "--format=%(refname)", "refs/heads", "refs/remotes"])
    .pipe(Effect.orElseSucceed(() => null))
  if (list === null) return []
  const refs = lines(list).map((r) => r.trim())
  const local = new Set(refs.filter((r) => r.startsWith("refs/heads/")).map((r) => r.slice("refs/heads/".length)))
  const out: Array<Branch> = []
  for (const r of refs) {
    if (out.length >= 200) break
    if (r.startsWith("refs/heads/")) out.push({ name: r.slice("refs/heads/".length), remote: false })
    else if (r.startsWith("refs/remotes/")) {
      const name = r.slice("refs/remotes/".length)
      const i = name.indexOf("/")
      if (i >= 0 && name.slice(i + 1) !== "HEAD" && !local.has(name.slice(i + 1))) out.push({ name, remote: true })
    }
  }
  return out
})

export const setMergeBase = (g: GitShape, repo: string, branch: string, base: string | null, mainBase: string | null) => {
  const key = `branch.${branch}.gh-merge-base`
  return (base !== null && base !== mainBase ? g.run(repo, ["config", key, base]) : g.run(repo, ["config", "--unset", key])).pipe(Effect.ignore)
}
