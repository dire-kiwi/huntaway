import { Clock, Context, Duration, Effect, FiberSet, Layer, Option, Ref, Schema, Semaphore } from "effect"
import type { Task, TaskId } from "@huntaway/contracts"
import type { GitHubRestack } from "../git/GitHubAccess.ts"
import { expandHome } from "../git/paths.ts"
import { taskBase } from "../git/worktree/stacks.ts"
import { Actor } from "../platform/Changes.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { stackedBelow, stackedLevels } from "../tasks/lanes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { Gh } from "./Gh.ts"
import { targetOfUrl, targetUrl } from "./prWatch/target.ts"
import type { Target } from "./prWatch/target.ts"

export const GhStackWait = Context.Reference<{ readonly wait: Duration.Input; readonly poll: Duration.Input }>("huntaway-server/github/GhStacks/GhStackWait", {
  defaultValue: () => ({ wait: "90 seconds", poll: "3 seconds" }),
})

const Pull = Schema.Struct({
  state: Schema.optional(Schema.String),
  head: Schema.optional(Schema.Struct({ ref: Schema.optional(Schema.String), sha: Schema.optional(Schema.String) })),
  base: Schema.optional(Schema.Struct({ ref: Schema.optional(Schema.String) })),
  mergeable_state: Schema.optional(Schema.NullOr(Schema.String)),
  stack: Schema.optional(
    Schema.NullOr(Schema.Struct({ number: Schema.optional(Schema.Finite), position: Schema.optional(Schema.Finite), size: Schema.optional(Schema.Finite) })),
  ),
})
type Pull = typeof Pull.Type
const decodePull = Schema.decodeOption(Schema.fromJsonString(Pull))
const decodeMade = Schema.decodeOption(Schema.fromJsonString(Schema.Struct({ number: Schema.optional(Schema.Finite) })))
const decodeBaseRef = Schema.decodeOption(Schema.fromJsonString(Schema.Struct({ baseRefName: Schema.optional(Schema.String) })))

export const stackUrl = (pr: Target, number: number): string => `https://${pr.host}/${pr.owner}/${pr.name}/stack/${number}`
const repoPath = (pr: Target) => `repos/${pr.owner}/${pr.name}`
const sameRepo = (a: Target, b: Target) => a.host === b.host && a.owner.toLowerCase() === b.owner.toLowerCase() && a.name.toLowerCase() === b.name.toLowerCase()

export class GhStacks extends Context.Service<GhStacks>()("huntaway-server/github/GhStacks", {
  make: Effect.gen(function* () {
    const gh = yield* Gh
    const repo = yield* TaskRepo
    const tasks = yield* Tasks
    const threads = yield* Threads
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const config = yield* ServerConfig
    const tried = yield* Ref.make<ReadonlyMap<string, string>>(new Map())
    const linking = yield* Semaphore.make(1)
    const links = yield* FiberSet.make()

    const say = (id: TaskId, text: string, detail?: string) => threads.notice(id, "info", text, detail).pipe(Effect.ignore)
    const get = (id: string) => repo.get(id)

    const account = Effect.fnUntraced(function* (t: Task) {
      const project = t.project_id === null ? null : Option.getOrNull(yield* projects.get(t.project_id))
      const own = project?.github_account?.trim() ?? ""
      if (own !== "") return own
      const p = Option.getOrNull(yield* profiles.get(t.profile_id))?.github_account?.trim() ?? ""
      return p === "" ? null : p
    })

    const dirOf = Effect.fnUntraced(function* (t: Task) {
      const project = t.project_id === null ? null : Option.getOrNull(yield* projects.get(t.project_id))
      return project === null ? null : expandHome(project.repo_path, config.home)
    })

    const api = Effect.fnUntraced(function* (t: Task, dir: string, pr: Target, args: ReadonlyArray<string>) {
      const full = ["api", ...(pr.host !== "github.com" ? ["--hostname", pr.host] : []), ...args]
      const out = yield* gh.gh(full, { cwd: dir, account: yield* account(t), timeout: "60 seconds" }).pipe(Effect.result)
      if (out._tag === "Failure") return { error: out.failure.message }
      if (out.success.code !== 0) return { error: out.success.code === null ? "gh timed out" : out.success.stderr.trim() || "gh api failed" }
      return { out: out.success.stdout }
    })

    const pullOf = Effect.fnUntraced(function* (t: Task, dir: string, pr: Target) {
      const r = yield* api(t, dir, pr, [`${repoPath(pr)}/pulls/${pr.number}`])
      return "error" in r ? null : Option.getOrNull(decodePull(r.out))
    })

    const stackOf = Effect.fnUntraced(function* (t: Task, dir: string) {
      const pr = targetOfUrl(t.pr_url)
      return pr === null ? null : ((yield* pullOf(t, dir, pr))?.stack?.number ?? null)
    })

    const unstack = Effect.fnUntraced(function* (t: Task, dir: string, n: number) {
      const pr = targetOfUrl(t.pr_url)
      if (pr === null || t.project_id === null) return null
      const r = yield* api(t, dir, pr, ["-X", "POST", `${repoPath(pr)}/stacks/${n}/unstack`])
      if ("error" in r && !/HTTP 404/.test(r.error)) return r.error
      for (const x of (yield* repo.projectTasks(t.project_id)).filter((s) => s.github_stack === n)) {
        yield* Ref.update(tried, (m) => new Map([...m].filter(([k]) => k !== x.id)))
        yield* tasks.change(x.id, (now) => (now.github_stack === null ? null : { github_stack: null }), Actor.board).pipe(Effect.ignore)
        if (x.id !== t.id && x.status !== "done") yield* say(x.id, `Its pull request was unstacked on GitHub, with ${t.key}'s`)
      }
      yield* say(t.id, "Unstacked its pull request on GitHub, so its base can be changed")
      return null
    })

    const linkOne = (id: string, depth: number): Effect.Effect<void> =>
      Effect.gen(function* () {
        const t = yield* get(id)
        if (t === null || t.status === "done" || t.github_stack !== null || t.project_id === null) return
        const projectId = t.project_id
        const rows = yield* repo.projectTasks(projectId)
        let below = stackedBelow(rows, t)?.task ?? null
        if (below === null || below.status === "done") return
        if (below.github_stack === null && stackedBelow(rows, below) !== null && depth < 16) {
          yield* linkOne(below.id, depth + 1)
          below = (yield* get(below.id)) ?? below
        }
        const up = targetOfUrl(t.pr_url)
        const low = targetOfUrl(below.pr_url)
        if (up === null || low === null || !sameRepo(up, low)) return
        const pair = `${targetUrl(up)} ${targetUrl(low)} ${below.github_stack ?? ""}`
        if ((yield* Ref.get(tried)).get(id) === pair) return
        const dir = yield* dirOf(t)
        if (dir === null) return
        const them = below.key
        const [mine, theirs] = yield* Effect.all([pullOf(t, dir, up), pullOf(t, dir, low)], { concurrency: 2 })
        if (mine === null || theirs === null || mine.state !== "open" || theirs.state !== "open") return
        yield* Ref.update(tried, (m) => new Map([...m, [id, pair]]))
        const beside = (text: string) => say(t.id, `${text}: it lands after ${them} all the same, and the board restacks it`)
        const done = Effect.fnUntraced(function* (number: number) {
          yield* tasks.change(t.id, () => ({ github_stack: number }), Actor.board).pipe(Effect.ignore)
          yield* say(t.id, `Its pull request is stacked on ${them}'s on GitHub: ${stackUrl(up, number)}`)
          for (const x of stackedLevels(yield* repo.projectTasks(projectId), t.id)) yield* linkOne(x.id, depth + 1)
        })
        const sm = mine.stack ?? null
        const st = theirs.stack ?? null
        if (sm?.number !== undefined && sm !== null) {
          if (st?.number === sm.number && st.position === (sm.position ?? 0) - 1) yield* done(sm.number)
          else yield* beside(`Its pull request is in a stack on GitHub that ${them}'s isn't just below it in`)
          return
        }
        if (mine.base?.ref !== theirs.head?.ref) {
          yield* beside(`Its pull request targets ${mine.base?.ref ?? "another branch"} rather than ${them}'s branch, so it isn't stacked on GitHub`)
          return
        }
        if (below.github_stack === null) {
          const moves =
            below.merges_into !== null
              ? "the task it merges into"
              : stackedBelow(rows, below) !== null
                ? "the task it lands after"
                : below.start_from?.type === "pull_request"
                  ? "the pull request it started from"
                  : null
          if (moves !== null) {
            yield* beside(
              `${them} isn't in a stack on GitHub itself, and its pull request's base changes once ${moves} lands, so this one isn't stacked on it there`,
            )
            return
          }
          const trunk = yield* taskBase(get, below, Option.getOrNull(yield* projects.get(projectId)))
          if (trunk === null || theirs.base?.ref !== trunk) {
            yield* beside(
              `${them}'s pull request targets ${theirs.base?.ref ?? "another branch"} rather than ${trunk ?? "its base branch"}, so this one isn't stacked on it on GitHub`,
            )
            return
          }
        }
        let made: { readonly out: string } | { readonly error: string }
        if (st?.number !== undefined && st !== null) {
          if (st.position !== st.size) {
            yield* beside(`${them}'s pull request has another stacked on it on GitHub already, so this one isn't`)
            return
          }
          made = yield* api(t, dir, up, ["-X", "POST", `${repoPath(up)}/stacks/${st.number}/add`, "-F", `pull_requests[]=${up.number}`])
        } else {
          made = yield* api(t, dir, up, ["-X", "POST", `${repoPath(up)}/stacks`, "-F", `pull_requests[]=${low.number}`, "-F", `pull_requests[]=${up.number}`])
        }
        const number = "error" in made ? undefined : Option.getOrNull(decodeMade(made.out))?.number
        if (number === undefined) {
          yield* say(
            t.id,
            `Couldn't stack its pull request on ${them}'s on GitHub: it lands after ${them} all the same, and the board restacks it`,
            "error" in made ? made.error : "GitHub didn't say which stack",
          )
          return
        }
        if ((yield* get(t.id))?.pr_url === t.pr_url) yield* done(number)
      })

    const queue = (id: string) =>
      FiberSet.run(
        links,
        Semaphore.withPermits(linking, 1)(linkOne(id, 0).pipe(Effect.catchCause((c) => Effect.logError(`task ${id}: linking its pull request on GitHub`, c)))),
      ).pipe(Effect.asVoid)

    const link = Effect.fn("GhStacks.link")(function* (id: TaskId) {
      const t = yield* get(id)
      if (t === null || t.project_id === null) return
      yield* queue(id)
      for (const x of stackedLevels(yield* repo.projectTasks(t.project_id), id)) yield* queue(x.id)
    })

    const scan = Effect.gen(function* () {
      for (const project of yield* repo.unstackedPrProjects) {
        const rows = yield* repo.projectTasks(project)
        for (const t of rows) {
          if (t.status !== "done" && t.github_stack === null && t.pr_url !== null && stackedBelow(rows, t) !== null) yield* queue(t.id)
        }
      }
    }).pipe(
      Effect.catchCause((c) => Effect.logError("finding the stack levels to link on GitHub", c)),
      Effect.withSpan("GhStacks.linkAll"),
    )

    const restacked = Effect.fn("GhStacks.restacked")(function* (t: Task, dir: string, pushed: string, base: string): Effect.fn.Return<GitHubRestack> {
      const pr = targetOfUrl(t.pr_url)
      if (pr === null) return "unknown"
      const { wait, poll } = yield* GhStackWait
      const deadline = (yield* Clock.currentTimeMillis) + Duration.toMillis(wait)
      for (;;) {
        const p: Pull | null = yield* pullOf(t, dir, pr)
        if (p !== null) {
          if (p.state !== "open") return "unknown"
          if (p.stack === null || p.stack === undefined) {
            yield* tasks.change(t.id, (now) => (now.github_stack === null ? null : { github_stack: null }), Actor.board).pipe(Effect.ignore)
            yield* say(t.id, "Its pull request isn't in a stack on GitHub any more, so the board restacks it")
            return "unstacked"
          }
          if (typeof p.head?.sha === "string" && p.head.sha !== pushed) return "rebased"
          if (p.base?.ref === base && p.mergeable_state === "dirty") return "conflict"
        }
        if ((yield* Clock.currentTimeMillis) >= deadline) return "unknown"
        yield* Effect.sleep(poll)
      }
    })

    const retarget = Effect.fn("GhStacks.retarget")(function* (
      t: Task,
      dir: string,
      url: string,
      to: string,
    ): Effect.fn.Return<{ readonly moved: boolean } | { readonly error: string }> {
      const account_ = yield* account(t)
      const viewed = yield* gh.gh(["pr", "view", url, "--json", "baseRefName"], { cwd: dir, account: account_, timeout: "60 seconds" }).pipe(Effect.option)
      const now = Option.isSome(viewed) && viewed.value.code === 0 ? (Option.getOrNull(decodeBaseRef(viewed.value.stdout))?.baseRefName ?? null) : null
      if (now === to) return { moved: false }
      const stack = t.github_stack ?? (yield* stackOf(t, dir))
      if (stack !== null) {
        const e = yield* unstack(t, dir, stack)
        if (e !== null) return { error: `it's in a stack on GitHub, which couldn't be unstacked: ${e}` }
      }
      const out = yield* gh.gh(["pr", "edit", url, "--base", to], { cwd: dir, account: account_, timeout: "60 seconds" }).pipe(Effect.result)
      if (out._tag === "Failure") return { error: out.failure.message }
      if (out.success.code === 0) return { moved: true }
      return { error: out.success.code === null ? "gh timed out" : out.success.stderr.trim() || "gh pr edit failed" }
    })

    return { link, linkAll: FiberSet.run(links, scan).pipe(Effect.asVoid), settled: FiberSet.awaitEmpty(links), restacked, retarget }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
