import { Context, Effect, FileSystem, Layer, Option, Ref } from "effect"
import type { DiffResult, MergeWork, Project, StartFrom, Task, TaskId } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { isMerged, isScratch } from "../tasks/checks.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound, Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { Git } from "./Git.ts"
import { GitHubAccess } from "./GitHubAccess.ts"
import { expandHome, lines } from "./paths.ts"
import { branchDiff, changesBase, dirDiff, forgetStart, keepStart, startRef, workScope } from "./worktree/changes.ts"
import type { WorktreeFailed } from "./worktree/failed.ts"
import { github, pushRemote, pushRepo } from "./worktree/remote.ts"
import { uncommitted } from "./worktree/remove.ts"
import { branches, pickStart, setMergeBase } from "./worktree/start.ts"
import { stackedBase, taskBase } from "./worktree/stacks.ts"
import { compareRef, fetchBase, fetchUpstream, startPoint, upstream } from "./worktree/upstream.ts"
import type { Upstream } from "./worktree/upstream.ts"

export { startRef } from "./worktree/changes.ts"
export type { ChangesBase, WorkScope } from "./worktree/changes.ts"
export type { Github } from "./worktree/remote.ts"
export type { Picked } from "./worktree/start.ts"
export type { Start, Upstream } from "./worktree/upstream.ts"

const nonBlank = (s: string | null | undefined) => (s === null || s === undefined || s.trim() === "" ? null : s.trim())

export interface ChangesDir {
  readonly dir: string
  readonly task: Task
  readonly project: Project
}

export interface TaskBaseOptions {
  readonly sshConfig?: string
  readonly onDiffRead?: Effect.Effect<void>
}

export class TaskBase extends Context.Service<TaskBase>()("huntaway-server/git/TaskBase", {
  make: (options: TaskBaseOptions = {}) =>
    Effect.gen(function* () {
      const g = yield* Git
      const gh = yield* GitHubAccess
      const repo = yield* TaskRepo
      const projects = yield* ProjectRepo
      const profiles = yield* ProfileRepo
      const tasks = yield* Tasks
      const threads = yield* Threads
      const proc = yield* Proc
      const fs = yield* FileSystem.FileSystem
      const config = yield* ServerConfig
      const onDiffRead = yield* Ref.make(options.onDiffRead ?? null)

      const get = (id: string) => repo.get(id)
      const projectOf = (task: Task) => (task.project_id === null ? Effect.succeed(null) : Effect.map(projects.get(task.project_id), Option.getOrNull))
      const exists = (path: string) => fs.exists(path).pipe(Effect.orElseSucceed(() => false))
      const repoOf = (project: Project) => expandHome(project.repo_path, config.home)

      const sshConfig = options.sshConfig ?? config.sshConfig
      const ssh = (host: string) =>
        proc.run("ssh", [...(sshConfig === null ? [] : ["-F", sshConfig]), "-G", "--", host], { timeout: "5 seconds" }).pipe(
          Effect.map((o) => {
            if (o.code !== 0) return host
            const name = lines(o.stdout)
              .find((l) => l.startsWith("hostname "))
              ?.slice("hostname ".length)
              .trim()
              .toLowerCase()
            return name === undefined || name === "" ? host : name
          }),
          Effect.orElseSucceed(() => host),
        )

      const account = Effect.fnUntraced(function* (task: Task) {
        const own = nonBlank((yield* projectOf(task))?.github_account)
        return own ?? nonBlank(Option.getOrNull(yield* profiles.get(task.profile_id))?.github_account)
      })

      const remoteBase = Effect.fn("TaskBase.remoteBase")(function* (task: Task, project: Project) {
        const dir = repoOf(project)
        let t = task
        for (let i = 0; i < 16; i++) {
          const base = yield* taskBase(get, t, project)
          const on = yield* stackedBase(get, t)
          if (base === null || on === null) return base
          const own = yield* g.run(dir, ["config", `branch.${base}.remote`]).pipe(
            Effect.map((o) => o.stdout.trim() !== ""),
            Effect.orElseSucceed(() => false),
          )
          if (own) return base
          t = on
        }
        return null
      })

      const keepStarts = Effect.fn("TaskBase.keepStarts")(function* (id: TaskId) {
        const task = yield* get(id)
        if (task === null) return
        const stacked =
          task.project_id === null
            ? []
            : (yield* repo.projectTasks(task.project_id)).filter((t) => t.start_from?.type === "task" && t.start_from.task_id === id)
        for (const t of [...stacked, task]) {
          if (t.start_from === null || t.branch === null || t.branch === "") continue
          const project = yield* projectOf(t)
          if (project !== null) yield* keepStart(g, repoOf(project), t, `refs/heads/${t.branch}`)
        }
      })

      const unstack = Effect.fn("TaskBase.unstack")(function* (gone: Task) {
        if (!isMerged(gone)) return
        yield* keepStarts(gone.id)
        const stacked =
          gone.project_id === null
            ? []
            : (yield* repo.projectTasks(gone.project_id)).filter((t) => t.start_from?.type === "task" && t.start_from.task_id === gone.id)
        const heir = yield* stackedBase(get, gone)
        for (const t of stacked) {
          const project = yield* projectOf(t)
          const base = yield* taskBase(get, t, project)
          let text: string
          let columns: Partial<Pick<Task, "start_from" | "base_branch">>
          if (heir !== null) {
            columns = { start_from: { type: "task", task_id: heir.id }, base_branch: t.branch !== null ? base : null }
            text = `${gone.key}, which this task landed after, was deleted: it's merged into ${heir.key}, so this task lands after that now`
          } else {
            const kept = project !== null && t.branch !== null ? yield* g.commit(repoOf(project), startRef(t.id)) : null
            columns = { base_branch: base, start_from: t.branch !== null ? (kept !== null ? { type: "commit", commit: kept } : t.start_from) : null }
            text = `${gone.key}, which this task landed after, was deleted: it's merged, so this task goes to ${base ?? "the base branch"}`
          }
          const changed = yield* Effect.result(tasks.change(t.id, () => columns, Actor.board))
          if (changed._tag === "Failure") yield* Effect.logWarning(`task ${t.id}: keeping where it goes as ${gone.key} is deleted: it's gone`)
          else yield* threads.notice(t.id, "info", text).pipe(Effect.ignore)
        }
      })

      const start = Effect.fn("TaskBase.pickStart")(function* (
        task: Task,
        project: Project,
        sf: StartFrom,
        setUp: (other: Task) => Effect.Effect<Task, WorktreeFailed>,
      ) {
        return yield* pickStart(
          { git: g, gh, get, ssh, account: yield* account(task), note: (text) => threads.notice(task.id, "info", text).pipe(Effect.ignore), setUp },
          task,
          project,
          repoOf(project),
          sf,
        )
      })

      const changesDir = Effect.fn("TaskBase.changesDir")(function* (id: TaskId): Effect.fn.Return<ChangesDir, TaskNotFound> {
        const task = yield* get(id)
        const project = task === null ? null : yield* projectOf(task)
        if (task === null || project === null) return yield* new TaskNotFound({ id })
        const dir = task.worktree_path !== null && task.worktree_state === "ready" ? task.worktree_path : repoOf(project)
        return { dir, task, project }
      })

      const diff = Effect.fn("TaskBase.diff")(function* (id: TaskId): Effect.fn.Return<DiffResult, TaskNotFound> {
        const { dir, task, project } = yield* changesDir(id)
        const repoDir = repoOf(project)
        const gone = Effect.map(exists(dir), (there) => task.use_worktree && (task.worktree_state !== "ready" || !there))
        const from = (yield* gone) ? repoDir : dir
        if (!(yield* g.isRepo(from))) return { available: false, reason: "not a git repository" }
        if (yield* gone) return yield* branchDiff(g, get, repoDir, task, project).pipe(Effect.orDie)
        const hook = yield* Ref.getAndSet(onDiffRead, null)
        if (hook !== null) yield* hook
        return yield* dirDiff(g, get, dir, task, project).pipe(
          Effect.catch((e) => Effect.flatMap(gone, (now) => (now ? branchDiff(g, get, repoDir, task, project).pipe(Effect.orDie) : Effect.die(e)))),
        )
      })

      const ahead = Effect.fnUntraced(function* (dir: string, branch: string, base: string) {
        const bases = [`refs/heads/${base}`]
        const up = yield* upstream(g, dir, base)
        if (up !== null) bases.push(up.tracking)
        const args = ["rev-list", "--count", `refs/heads/${branch}`]
        for (const b of bases) if ((yield* g.commit(dir, b)) !== null) args.push(`^${b}`)
        if (args.length === 3) return null
        const o = yield* g.run(dir, args).pipe(Effect.orElseSucceed(() => null))
        const n = o?.ok === true ? o.stdout.trim() : ""
        return /^\d+$/.test(n) ? Number(n) : null
      })

      const hasWorkToMerge = Effect.fn("TaskBase.hasWorkToMerge")(function* (task: Task) {
        const project = yield* projectOf(task)
        if (project === null) return false
        const dir = repoOf(project)
        if (!(yield* g.isRepo(dir))) return false
        if ((yield* repo.projectTasks(project.id)).some((t) => t.merges_into === task.id && t.kind === "task" && !isScratch(t))) return true
        const base = yield* taskBase(get, task, project)
        const dirty = (d: string) =>
          uncommitted(g, fs, d).pipe(
            Effect.map((s) => s !== ""),
            Effect.orElseSucceed(() => true),
          )
        if (task.branch === null) {
          if (task.use_worktree && task.worktree_state === "none") return false
          return base === null || (yield* g.currentBranch(dir)) !== base || (yield* dirty(dir))
        }
        if (base === null || (yield* ahead(dir, task.branch, base)) !== 0) return true
        return task.worktree_path !== null && task.worktree_state === "ready" ? yield* dirty(task.worktree_path) : false
      })

      const mergeWork = Effect.fn("TaskBase.mergeWork")(function* (task: Task): Effect.fn.Return<MergeWork> {
        const project = yield* projectOf(task)
        const nothing: MergeWork = { base: null, branch: "none", worktree: "none", commits: null, uncommitted: null }
        if (project === null) return nothing
        const dir = repoOf(project)
        if (!(yield* g.isRepo(dir))) return nothing
        const base = yield* taskBase(get, task, project)
        const wt = task.worktree_path !== null && task.worktree_state === "ready" ? task.worktree_path : null
        const worktree: MergeWork["worktree"] = wt === null ? "none" : (yield* exists(wt)) ? "ok" : "gone"
        const uncommittedFiles =
          wt !== null && worktree === "ok"
            ? yield* uncommitted(g, fs, wt, { noLocks: true }).pipe(
                Effect.map((s) => lines(s).length),
                Effect.orElseSucceed(() => null),
              )
            : null
        const branch = task.branch
        if (branch === null) return { base, branch: "none", worktree, commits: null, uncommitted: uncommittedFiles }
        if ((yield* g.commit(dir, `refs/heads/${branch}`)) === null) return { base, branch: "gone", worktree, commits: null, uncommitted: uncommittedFiles }
        return { base, branch: "ok", worktree, commits: base === null ? null : yield* ahead(dir, branch, base), uncommitted: uncommittedFiles }
      })

      return {
        account,
        upstream: (dir: string, base: string) => upstream(g, dir, base),
        fetch: (dir: string, up: Upstream, acct: string | null) => fetchUpstream(g, gh, dir, up, acct),
        fetchBase: (dir: string, base: string, acct: string | null) => fetchBase(g, gh, dir, base, acct),
        startPoint: (dir: string, base: string, acct: string | null) => startPoint(g, gh, dir, base, acct),
        compareRef: (dir: string, base: string) => compareRef(g, dir, base),
        pickStart: start,
        branches: (dir: string) => branches(g, dir),
        github: (dir: string, base: string | null) => github(g, ssh, dir, base),
        pushRemote: (dir: string, base: string | null) => pushRemote(g, dir, base),
        pushRepo: (dir: string, base: string | null) => pushRepo(g, ssh, dir, base),
        taskBase: (task: Task, project: Pick<Project, "base_branch"> | null) => taskBase(get, task, project),
        stackedBase: (task: Task) => stackedBase(get, task),
        remoteBase,
        unstack,
        changesDir,
        changesBase: (dir: string, task: Task, project: Project | null) => changesBase(g, get, dir, task, project),
        workScope: (dir: string, task: Task, project: Project | null) => workScope(g, get, dir, task, project),
        keepStarts,
        diff,
        hasWorkToMerge,
        mergeWork,
        forgetStart: (dir: string, task: TaskId) => forgetStart(g, dir, task),
        followBase: Effect.fn("TaskBase.followBase")(function* (task: Task) {
          const project = yield* projectOf(task)
          if (project === null || task.branch === null) return
          yield* setMergeBase(g, repoOf(project), task.branch, yield* taskBase(get, task, project), project.base_branch === "" ? null : project.base_branch)
        }),
      }
    }),
}) {
  static readonly layerWith = (options: TaskBaseOptions = {}) => Layer.effect(this, this.make(options))
  static readonly layer = this.layerWith()
}

export type TaskBaseShape = (typeof TaskBase)["Service"]
