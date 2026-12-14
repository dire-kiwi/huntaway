import { Context, Effect, FiberSet, FileSystem, Layer, Option, Ref } from "effect"
import { ChildProcessSpawner } from "effect/process"
import type { Project, Status, Task, TaskId } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { expandHome, truncate } from "./paths.ts"
import { runScript, scriptEnv } from "./worktree/scripts.ts"

const LIMIT = "5 minutes"

interface Change {
  readonly task: Task
  readonly old: Status
}

const LABELS: Readonly<Record<string, string>> = {
  backlog: "Backlog",
  todo: "To do",
  in_progress: "In progress",
  needs_attention: "Needs attention",
  in_review: "In review",
  ready_for_merge: "Ready for merge",
  done: "Done",
}
const label = (status: string) => LABELS[status] ?? status

export const statusScripts = (project: Pick<Project, "status_script" | "status_scripts">, status: Status): ReadonlyArray<readonly [string, string]> => {
  const out: Array<readonly [string, string]> = [["Status script", project.status_script]]
  const column = project.status_scripts[status]
  if (column !== undefined) out.push([`${label(status)} script`, column])
  return out.filter(([, s]) => s.trim() !== "")
}

export class StatusScripts extends Context.Service<StatusScripts>()("huntaway-server/git/StatusScripts", {
  make: Effect.gen(function* () {
    const projects = yield* ProjectRepo
    const threads = yield* Threads
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const scripts = { spawner, agentEnv: config.agentEnv }
    const queues = yield* Ref.make<ReadonlyMap<TaskId, ReadonlyArray<Change>>>(new Map())
    const runners = yield* FiberSet.make()

    const isDir = (path: string) =>
      fs.stat(path).pipe(
        Effect.map((i) => i.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )

    const run = Effect.fnUntraced(function* ({ task, old }: Change) {
      const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
      if (project === null) return
      const list = statusScripts(project, task.status)
      if (list.length === 0) return
      const wt = task.worktree_path !== null && task.worktree_state === "ready" && (yield* isDir(task.worktree_path)) ? task.worktree_path : null
      const dir = wt ?? expandHome(project.repo_path, config.home)
      const env: ReadonlyArray<readonly [string, string]> = [
        ...scriptEnv(project, task, wt ?? "", task.branch ?? ""),
        ["IA_TASK_KEY", `${project.key}-${task.number}`],
        ["IA_TASK_TITLE", task.title],
        ["IA_OLD_STATUS", old],
        ["IA_NEW_STATUS", task.status],
        ["IA_RESOLUTION", task.resolution ?? ""],
        ["IA_PR_URL", task.pr_url ?? ""],
      ]
      const change = `${label(old)} → ${label(task.status)}`
      for (const [name, script] of list) {
        const ran = yield* Effect.result(runScript(scripts, script, dir, env, LIMIT))
        if (ran._tag === "Success") {
          const log = ran.success.trim()
          yield* threads.notice(task.id, "info", `${name} ran (${change})`, log === "" ? undefined : truncate(log, 20000)).pipe(Effect.ignore)
        } else yield* threads.notice(task.id, "warning", `${name} failed (${change})`, ran.failure.reason).pipe(Effect.ignore)
      }
    })

    const drain = (id: TaskId): Effect.Effect<void> =>
      Effect.gen(function* () {
        const next = yield* Ref.modify(queues, (all): readonly [Change | null, ReadonlyMap<TaskId, ReadonlyArray<Change>>] => {
          const [head, ...rest] = all.get(id) ?? []
          const map = new Map(all)
          if (head === undefined) map.delete(id)
          else map.set(id, rest)
          return [head ?? null, map]
        })
        if (next === null) return
        yield* run(next).pipe(Effect.catchCause((cause) => Effect.logError(`status script of ${id}`, cause)))
        yield* drain(id)
      })

    const changed = Effect.fn("StatusScripts.changed")(function* (task: Task, old: Status) {
      if (task.kind !== "task" || task.status === old || task.project_id === null) return
      const project = Option.getOrNull(yield* projects.get(task.project_id))
      if (project === null || statusScripts(project, task.status).length === 0) return
      const start = yield* Ref.modify(queues, (all): readonly [boolean, ReadonlyMap<TaskId, ReadonlyArray<Change>>] => {
        const queued = all.get(task.id)
        const map = new Map(all)
        map.set(task.id, [...(queued ?? []), { task, old }])
        return [queued === undefined, map]
      })
      if (start) yield* FiberSet.run(runners, drain(task.id))
    })

    return { changed, idle: FiberSet.awaitEmpty(runners) }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
