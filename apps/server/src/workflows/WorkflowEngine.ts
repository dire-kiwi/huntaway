import { Context, Effect, FiberSet, Layer, Ref } from "effect"
import { SecureRandom } from "effect/crypto"
import { NotFound } from "@huntaway/contracts"
import type { Task, TaskId, WorkflowId } from "@huntaway/contracts"
import { ContextMeter } from "../agents/ContextMeter.ts"
import { WorkflowFacts } from "../agents/WorkflowFacts.ts"
import { Git } from "../git/Git.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { Gh } from "../github/Gh.ts"
import { Changes } from "../platform/Changes.ts"
import type { Change } from "../platform/Changes.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import type { Submitted } from "../review/model.ts"
import { ReviewRepo } from "../review/ReviewRepo.ts"
import { Reviews } from "../review/Reviews.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import type { Outcome } from "../runs/Run.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { advance } from "./engine/advance.ts"
import { stepEnded, submit, WorkflowRefused } from "./engine/agentStep.ts"
import { notice, runJson } from "./engine/core.ts"
import type { Deps } from "./engine/core.ts"
import { factsReader } from "./engine/facts.ts"
import { inBackground, onFinished, onMergeFinished, onStatus, resume, start } from "./engine/start.ts"
import { release, stopAll, stopRun } from "./engine/stop.ts"
import { waitingColumn } from "./graph.ts"
import type { RunState } from "./graph.ts"
import { WorkflowStore } from "./WorkflowStore.ts"

export { WorkflowRefused } from "./engine/agentStep.ts"

const ran = (r: RunState, id: string) => {
  const st = r.nodes[id]?.state
  return st !== undefined && st !== "pending" && st !== "skipped"
}

export const latestRuns = (all: ReadonlyArray<RunState>, steps: boolean): ReadonlyArray<RunState> => {
  const out: Array<RunState> = []
  for (const latest of all) {
    if (out.some((r) => r.workflow_id === latest.workflow_id)) continue
    out.push(latest)
    if (!steps) continue
    for (const n of latest.graph.nodes) {
      if (n.kind !== "agent" || ran(latest, n.id)) continue
      const earlier = all.find((r) => r.workflow_id === latest.workflow_id && r.id !== latest.id && ran(r, n.id))
      if (earlier !== undefined && !out.includes(earlier)) out.push(earlier)
    }
  }
  return out.toSorted((a, b) => (a.created_at < b.created_at ? 1 : a.created_at > b.created_at ? -1 : all.indexOf(a) - all.indexOf(b)))
}

export class WorkflowEngine extends Context.Service<WorkflowEngine>()("huntaway-server/workflows/WorkflowEngine", {
  make: Effect.gen(function* () {
    const random = yield* SecureRandom.SecureRandom
    const store = yield* WorkflowStore
    const reviews = yield* Reviews
    const d: Deps = {
      db: yield* Db,
      locks: yield* KeyedLock,
      store,
      tasks: yield* Tasks,
      taskRepo: yield* TaskRepo,
      projects: yield* ProjectRepo,
      profiles: yield* ProfileRepo,
      configs: yield* AgentConfigRepo,
      runs: yield* Runs,
      reviewRepo: yield* ReviewRepo,
      threads: yield* Threads,
      readers: yield* ThreadReaders,
      events: yield* Events,
      changes: yield* Changes,
      git: yield* Git,
      taskBase: yield* TaskBase,
      gh: yield* Gh,
      meter: yield* ContextMeter,
      launchFacts: yield* LaunchFacts,
      config: yield* ServerConfig,
      newId: random.uuidV4(),
      chains: yield* Ref.make<ReadonlyMap<string, number>>(new Map()),
      background: yield* FiberSet.make(),
    }

    const named = Effect.fnUntraced(function* (run: RunState) {
      return runJson(run, (yield* store.get(run.workflow_id))?.name ?? null)
    })

    return {
      run: Effect.fn("WorkflowEngine.run")(function* (workflow: WorkflowId, task: TaskId) {
        const r = yield* start(d, workflow, task, { manual: true, on: "status" })
        return r === null ? yield* WorkflowRefused.conflict("the workflow didn't run") : yield* named(r)
      }),
      onStatus: (change: Change & { readonly _tag: "TaskChanged" }) => onStatus(d, change).pipe(Effect.withSpan("WorkflowEngine.onStatus")),
      workDone: Effect.fn("WorkflowEngine.workDone")(function* (change: Change & { readonly _tag: "WorkflowWorkDone" }) {
        if (change.due !== null) yield* onFinished(d, change.task, change.due)
        if (change.mergeFinished) yield* onMergeFinished(d, change.task)
      }),
      release: Effect.fn("WorkflowEngine.release")(function* (r: string, why: string | null) {
        yield* release(d, r, why)
      }),
      stepEnded: Effect.fn("WorkflowEngine.stepEnded")(function* (thread: TaskId, r: string, outcome: Outcome, attention: string | null) {
        const id = yield* stepEnded(d, thread, r, outcome, attention)
        if (id === null) return
        const t = yield* d.taskRepo.get(thread)
        yield* inBackground(d, t?.parent_id ?? thread, "Couldn't go on with the workflow", advance(d, id))
      }),
      submit: (thread: Task, r: string, args: Submitted) => submit(d, thread, r, args).pipe(Effect.withSpan("WorkflowEngine.submit")),
      supersede: Effect.fn("WorkflowEngine.supersede")(function* (task: TaskId) {
        yield* stopAll(d, task, "Stopped because the agent started working on the task again.", false, true)
      }),
      stopTask: Effect.fn("WorkflowEngine.stopTask")(function* (task: TaskId) {
        const stopped = yield* reviews.stopTask(task)
        const workflows = yield* stopAll(d, task, "Stopped by the user.", true, false)
        if (workflows) yield* notice(d, task, "warning", "Workflow stopped")
        return { stopped: stopped.stopped || workflows }
      }),
      stopRun: Effect.fn("WorkflowEngine.stopRun")(function* (r: string, why: string) {
        if ((yield* store.getRun(r)) === null) return yield* new NotFound({ what: "workflow run", id: r })
        return yield* stopRun(d, r, why)
      }),
      stopWaiting: Effect.fn("WorkflowEngine.stopWaiting")(function* (workflow: WorkflowId, why: string) {
        for (const r of yield* store.running(null)) if (r.workflow_id === workflow && waitingColumn(r) !== null) yield* stopRun(d, r.id, why)
      }),
      stopWorkflow: Effect.fn("WorkflowEngine.stopWorkflow")(function* (workflow: WorkflowId, why: string) {
        for (const r of yield* store.running(null)) if (r.workflow_id === workflow) yield* stopRun(d, r.id, why)
        return yield* store.tasksOf(workflow)
      }),
      runsOfTask: Effect.fn("WorkflowEngine.runsOfTask")(function* (task: TaskId) {
        const t = yield* d.taskRepo.get(task)
        if (t === null) return yield* new NotFound({ what: "task", id: task })
        const runs = yield* Effect.forEach(latestRuns(yield* store.runsOfTask(task), true), named, { concurrency: 1 })
        const workflows =
          t.project_id !== null && t.kind === "task" ? (yield* store.list(t.project_id)).map((w) => ({ id: w.id, name: w.name, enabled: w.enabled })) : []
        return { runs, workflows }
      }),
      latestRuns: (task: TaskId) => Effect.flatMap(store.runsOfTask(task), (all) => Effect.forEach(latestRuns(all, false), named, { concurrency: 1 })),
      resume: resume(d).pipe(Effect.withSpan("WorkflowEngine.resume")),
      idle: FiberSet.awaitEmpty(d.background),
      facts: factsReader(d),
    }
  }),
}) {
  static readonly layer = Layer.effect(WorkflowEngine, WorkflowEngine.make)

  static readonly registered = Layer.effectDiscard(
    Effect.gen(function* () {
      yield* (yield* WorkflowFacts).register((yield* WorkflowEngine).facts)
    }),
  )
}
