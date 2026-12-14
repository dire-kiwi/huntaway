import { Context, Effect, Option, Random, Ref } from "effect"
import type { FiberSet } from "effect"
import type { Project, ProjectId, Status, Task, TaskId, Timestamp, Workflow, WorkflowNodeRun, WorkflowRun } from "@huntaway/contracts"
import type { ContextMeterShape } from "../../agents/ContextMeter.ts"
import { projectMerge, projectReview, projectStart } from "../../agents/prompts/project.ts"
import type { WorkflowTask } from "../../agents/WorkflowFacts.ts"
import type { GitShape } from "../../git/Git.ts"
import type { TaskBaseShape } from "../../git/TaskBase.ts"
import type { GhShape } from "../../github/Gh.ts"
import type { ChangesShape } from "../../platform/Changes.ts"
import { nowTimestamp } from "../../platform/columns.ts"
import type { DbShape } from "../../platform/Db.ts"
import type { EventsShape } from "../../platform/Events.ts"
import type { KeyedLockShape } from "../../platform/KeyedLock.ts"
import type { ServerConfig } from "../../platform/ServerConfig.ts"
import type { AgentConfigRepoShape } from "../../profiles/AgentConfigRepo.ts"
import type { ProfileRepoShape } from "../../profiles/ProfileRepo.ts"
import type { ProjectRepoShape } from "../../projects/ProjectRepo.ts"
import type { ReviewRepoShape } from "../../review/ReviewRepo.ts"
import type { LaunchFactsShape } from "../../runs/LaunchFacts.ts"
import type { RunsShape } from "../../runs/Runs.ts"
import type { TaskRepoShape } from "../../tasks/TaskRepo.ts"
import type { TasksShape } from "../../tasks/Tasks.ts"
import type { ThreadReadersShape } from "../../threads/ThreadReaders.ts"
import type { ThreadsShape } from "../../threads/Threads.ts"
import { agentWorks, columnNode, doneNote, dropPort, dropText, graphNode, runNode, takesStartPrompt, withNode, withNote } from "../graph.ts"
import type { ColumnNode, RunState, ValueSource } from "../graph.ts"
import type { WorkflowStoreShape } from "../WorkflowStore.ts"

export const SplitRandom = Context.Reference<Effect.Effect<number>>("huntaway-server/workflows/engine/core/SplitRandom", { defaultValue: () => Random.next })
export const OpenPrTarget = Context.Reference<{ readonly remote: string; readonly repo: string } | null>("huntaway-server/workflows/engine/core/OpenPrTarget", {
  defaultValue: () => null,
})

export interface Deps {
  readonly db: DbShape
  readonly locks: KeyedLockShape
  readonly store: WorkflowStoreShape
  readonly tasks: TasksShape
  readonly taskRepo: TaskRepoShape
  readonly projects: ProjectRepoShape
  readonly profiles: ProfileRepoShape
  readonly configs: AgentConfigRepoShape
  readonly runs: RunsShape
  readonly reviewRepo: ReviewRepoShape
  readonly threads: ThreadsShape
  readonly readers: ThreadReadersShape
  readonly events: EventsShape
  readonly changes: ChangesShape
  readonly git: GitShape
  readonly taskBase: TaskBaseShape
  readonly gh: GhShape
  readonly meter: ContextMeterShape
  readonly launchFacts: LaunchFactsShape
  readonly config: ServerConfig["Service"]
  readonly newId: Effect.Effect<string>
  readonly chains: Ref.Ref<ReadonlyMap<string, number>>
  readonly background: FiberSet.FiberSet
}

export interface Done {
  readonly state: WorkflowNodeRun["state"]
  readonly port: string | null
  readonly text: string | null
}

export const donePort = (port: string, text: string | null = null): Done => ({ state: "done", port, text })
export const doneFailed = (why: string): Done => ({ state: "failed", port: "failed", text: why })
export const doneNone: Done = { state: "done", port: null, text: null }
export const notice = (d: Deps, task: TaskId, level: "info" | "warning" | "error", text: string, detail?: string | null) =>
  d.threads.notice(task, level, text, detail ?? undefined).pipe(Effect.ignore)
export const runsChanged = (d: Deps, task: TaskId) => d.events.emit({ type: "workflow_runs_changed", task_id: task })
export const workflowName = (d: Deps, id: string) => Effect.map(d.store.get(id), (w) => w?.name ?? "")

export const withRun = <A, E, R>(d: Deps, id: string, f: (run: RunState) => Effect.Effect<readonly [RunState, A], E, R>): Effect.Effect<A | null, E, R> =>
  d.locks.withLock(["workflowRun", id])(
    d.db.tx(
      Effect.gen(function* () {
        const run = yield* d.store.getRun(id)
        if (run === null) return null
        const [next, out] = yield* f(run)
        if (next !== run) {
          yield* d.store.saveRun(next)
          yield* runsChanged(d, next.task_id)
        }
        return out
      }),
    ),
  )

export const record = (d: Deps, runId: string, id: string, done: Done) =>
  withRun(d, runId, (run) =>
    Effect.gen(function* () {
      if (run.state !== "running" || runNode(run, id).state !== "running") return [run, null] as const
      const at = yield* nowTimestamp
      const next = withNode({ ...run, updated_at: at }, id, (r) => {
        const ported = done.port !== null ? { ...r, port: done.port } : dropPort(r)
        return { ...(done.text !== null ? { ...ported, text: done.text } : ported), state: done.state, finished_at: at }
      })
      return [next, next] as const
    }),
  )

export const textless = dropText
export const runJson = ({ task_run: _taskRun, ...rest }: RunState, name: string | null): WorkflowRun => ({ ...rest, workflow_name: name })
export const projectOf = (d: Deps, id: Task["project_id"]) => (id === null ? Effect.succeed(null) : Effect.map(d.projects.get(id), Option.getOrNull))

export const valueSource = Effect.fnUntraced(function* (
  d: Deps,
  w: { readonly id: RunState["workflow_id"]; readonly name: string; readonly graph: RunState["graph"] },
  task: Task,
  project: Pick<Project, "start_prompt" | "review_prompt" | "merge_prompt"> | null,
  run: RunState | null,
) {
  return {
    graph: run?.graph ?? w.graph,
    workflow: w.name,
    task,
    key: task.key,
    run,
    earlier: yield* d.store.earlierRuns(w.id, task.id, run?.id ?? ""),
    projectPrompts: { start: projectStart(project), review: projectReview(project), merge: projectMerge(project) },
  } satisfies ValueSource
})

export const nodeOf = (run: RunState, id: string) => graphNode(run.graph, id)
export const now: Effect.Effect<Timestamp> = nowTimestamp
export const chainOf = (d: Deps, run: string) => Effect.map(Ref.get(d.chains), (m) => m.get(run) ?? 0)
export const forgetChain = (d: Deps, run: string) =>
  Ref.update(d.chains, (m) => {
    if (!m.has(run)) return m
    const next = new Map(m)
    next.delete(run)
    return next
  })

export const columnsOf = Effect.fnUntraced(function* (d: Deps, project: ProjectId, status: Status) {
  const p = yield* projectOf(d, project)
  if (p === null || !p.use_workflows) return []
  const out: Array<readonly [Workflow, ColumnNode]> = []
  for (const w of yield* d.store.list(project)) {
    const n = w.enabled ? columnNode(w.graph, status) : undefined
    if (n !== undefined) out.push([w, n])
  }
  return out
})

export const workColumn = Effect.fnUntraced(function* (d: Deps, task: Pick<WorkflowTask, "kind" | "project_id">, status: Status) {
  if (task.kind !== "task" || task.project_id === null) return null
  return (yield* columnsOf(d, task.project_id, status)).find(([w, n]) => agentWorks(n, w.graph)) ?? null
})

export const withFinish = Effect.fnUntraced(function* (d: Deps, task: Task, text: string) {
  const found = yield* workColumn(d, task, "in_progress")
  return withNote(text, found === null || found[1].done_when !== "finish" || !takesStartPrompt(task) ? "" : doneNote(found[0].graph, found[1]))
})
