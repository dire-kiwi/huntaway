import type { Duration } from "effect"
import { Context, Effect, FiberSet, Layer, Option, Result, Schema } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import type { Project, Task, TaskId } from "@huntaway/contracts"
import { expandHome } from "../git/paths.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { Actor } from "../platform/Changes.ts"
import { decodeJson, isRecord } from "../platform/json.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { proxiedTo, socksClient } from "../platform/socks.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import type { PrApproval } from "../tasks/decide.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Gh } from "./Gh.ts"
import { previewFor } from "./prWatch/target.ts"

export interface PreviewStatus {
  readonly up: boolean
  readonly status: number | null
  readonly error?: string
}

const decodeReviews = Schema.decodeUnknownOption(
  Schema.Struct({ reviewDecision: Schema.optional(Schema.Unknown), reviews: Schema.optional(Schema.Array(Schema.Unknown)) }),
)
const decodeReview = Schema.decodeUnknownOption(
  Schema.Struct({
    author: Schema.optional(Schema.NullOr(Schema.Struct({ login: Schema.optional(Schema.Unknown) }))),
    state: Schema.optional(Schema.Unknown),
    authorAssociation: Schema.optional(Schema.Unknown),
  }),
)

export const approvedByReviews = (v: unknown): boolean => {
  const pr = Option.getOrNull(decodeReviews(v))
  const decision = pr?.reviewDecision
  if (decision === "APPROVED") return true
  if (decision === "CHANGES_REQUESTED" || decision === "REVIEW_REQUIRED") return false
  const verdicts = new Map<string, string>()
  for (const raw of pr?.reviews ?? []) {
    const r = Option.getOrNull(decodeReview(raw))
    const who = r?.author?.login
    const st = r?.state
    if (typeof who !== "string" || typeof st !== "string") continue
    const assoc = typeof r?.authorAssociation === "string" ? r.authorAssociation : ""
    if (st === "APPROVED" && !["OWNER", "MEMBER", "COLLABORATOR"].includes(assoc)) continue
    if (st === "APPROVED" || st === "CHANGES_REQUESTED") verdicts.set(who, st)
    else if (st === "DISMISSED") verdicts.delete(who)
  }
  const vs = new Set(verdicts.values())
  return vs.has("APPROVED") && !vs.has("CHANGES_REQUESTED")
}

export class PullRequests extends Context.Service<PullRequests>()("huntaway-server/github/PullRequests", {
  make: Effect.gen(function* () {
    const gh = yield* Gh
    const base = yield* TaskBase
    const repo = yield* TaskRepo
    const tasks = yield* Tasks
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const config = yield* ServerConfig
    const settings = yield* HostSettings
    const client = yield* HttpClient.HttpClient
    const background = yield* FiberSet.make()

    const projectOf = (task: Task) => (task.project_id === null ? Effect.succeed(null) : Effect.map(projects.get(task.project_id), Option.getOrNull))

    const ghJson = Effect.fnUntraced(function* (task: Task, cwd: string, args: ReadonlyArray<string>, timeout: Duration.Input) {
      const out = yield* Effect.result(gh.gh(args, { cwd, account: yield* base.account(task), timeout }))
      if (Result.isFailure(out)) {
        yield* Effect.logWarning(`task=${task.id}: couldn't ask GitHub about its pull request: ${out.failure.message}`)
        return null
      }
      return out.success.code === 0 ? Option.getOrNull(decodeJson(out.success.stdout)) : null
    })

    const find = Effect.fn("PullRequests.find")(function* (id: TaskId) {
      const task = yield* repo.get(id)
      if (task === null || task.branch === null || task.pr_url !== null || task.kind !== "task") return null
      const project = yield* projectOf(task)
      if (project === null) return null
      const repoPath = expandHome(project.repo_path, config.home)
      const dir = task.worktree_path !== null && task.worktree_state === "ready" ? task.worktree_path : repoPath
      const where = yield* base.github(repoPath, yield* base.remoteBase(task, project))
      const found = yield* ghJson(task, dir, ["pr", "view", task.branch, "--json", "url", ...(where === null ? [] : ["--repo", where.repo])], "30 seconds")
      const url = isRecord(found) ? found["url"] : undefined
      if (typeof url !== "string" || !url.startsWith("https://")) return null
      yield* tasks.change(id, (t) => (t.pr_url === null ? { pr_url: url } : null), Actor.board).pipe(Effect.ignore)
      return url
    })

    const unmerged = Effect.fn("PullRequests.unmerged")(function* (task: Task) {
      if (task.kind !== "task" || task.task_type !== null || !(yield* base.hasWorkToMerge(task))) return false
      if (task.pr_url === null) return true
      const project = yield* projectOf(task)
      if (project === null) return true
      const pr = yield* ghJson(task, expandHome(project.repo_path, config.home), ["pr", "view", task.pr_url, "--json", "state"], "5 seconds")
      return !(isRecord(pr) && pr["state"] === "MERGED")
    })

    const approval = Effect.fn("PullRequests.approval")(function* (task: Task, url: string | null): Effect.fn.Return<PrApproval> {
      const project = yield* projectOf(task)
      const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
      const required = project?.require_pr_approval ?? profile?.require_pr_approval ?? false
      if (project === null || !project.pull_requests || !required || task.branch === null) return { _tag: "NotRequired" }
      const repoPath = expandHome(project.repo_path, config.home)
      if ((yield* base.github(repoPath, yield* base.remoteBase(task, project))) === null) return { _tag: "NotRequired" }
      const answer = (approved: boolean, error: string | null): PrApproval => ({ _tag: "Required", url, approved, error })
      if (url === null) return answer(false, "the task has no pull request yet; open one and get it approved on GitHub first")
      const pr = yield* ghJson(task, repoPath, ["pr", "view", url, "--json", "reviewDecision,reviews"], "30 seconds")
      return pr === null ? answer(false, "couldn't read the pull request's reviews from GitHub") : answer(approvedByReviews(pr), null)
    })

    const previewStatus = Effect.fn("PullRequests.previewStatus")(function* (url: string): Effect.fn.Return<PreviewStatus> {
      const proxy = (yield* settings.get).socks_proxy
      const proxied = proxiedTo(proxy, url) ? proxy : null
      const via = proxied !== null ? socksClient(proxied) : Effect.succeed(client)
      const res = yield* Effect.flatMap(via, (c) => c.execute(HttpClientRequest.get(url))).pipe(Effect.scoped, Effect.timeout("5 seconds"), Effect.result)
      if (Result.isSuccess(res)) return { up: res.success.status === 200, status: res.success.status }
      const why = res.failure._tag === "TimeoutError" ? "timed out after 5 seconds" : res.failure.message
      return { up: false, status: null, error: proxied !== null ? `${why}, through the SOCKS proxy ${proxied}` : why }
    })

    const followPreviews = Effect.fn("PullRequests.followPreviews")(function* (before: Project, after: Project) {
      for (const t of yield* repo.projectTasks(after.id)) {
        if (t.kind !== "task") continue
        const ours = t.preview_url !== null ? t.preview_url === previewFor(before.pr_preview_url, t.pr_url) : t.status !== "done"
        const preview = previewFor(after.pr_preview_url, t.pr_url)
        if (!ours || preview === t.preview_url) continue
        yield* tasks
          .change(t.id, (now) => (now.preview_url === t.preview_url && now.pr_url === t.pr_url ? { preview_url: preview } : null), Actor.board)
          .pipe(Effect.ignore)
      }
    })

    return {
      followPreviews,
      find,
      findLater: (id: TaskId) =>
        FiberSet.run(background, find(id).pipe(Effect.catchCause((cause) => Effect.logWarning(`task=${id}: looking up its pull request`, cause)))).pipe(
          Effect.asVoid,
        ),
      unmerged,
      approval,
      previewStatus,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
