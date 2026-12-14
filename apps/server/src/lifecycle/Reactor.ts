import { Context, Effect, Layer } from "effect"
import { Titles } from "../agents/Titles.ts"
import { StackTitles } from "../agents/StackTitles.ts"
import { StatusScripts } from "../git/StatusScripts.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { PullRequests } from "../github/PullRequests.ts"
import { Merges } from "../merge/Merges.ts"
import { MergeTargets } from "../merge/MergeTargets.ts"
import { Restack } from "../git/Restack.ts"
import { GhStacks } from "../github/GhStacks.ts"
import { isMerged } from "../tasks/checks.ts"
import { Threads } from "../threads/Threads.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { Actor, Changes } from "../platform/Changes.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import type { Change } from "../platform/Changes.ts"
import { Reviews } from "../review/Reviews.ts"
import { RunEnds } from "../runs/RunEnds.ts"
import { Routines } from "../automations/Routines.ts"
import { Runs } from "../runs/Runs.ts"
import { DevServers } from "../runs/DevServers.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { StackThreads } from "../tasks/StackThreads.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { Terminals } from "../terminal/Terminals.ts"
import { WorkflowEngine } from "../workflows/WorkflowEngine.ts"
import { Workflows } from "../workflows/Workflows.ts"

export interface ReactorShape {
  readonly idle: Effect.Effect<void>
}

export class Reactor extends Context.Service<Reactor, ReactorShape>()("huntaway-server/lifecycle/Reactor") {
  static readonly layer = Layer.effect(
    Reactor,
    Effect.gen(function* () {
      const changes = yield* Changes
      const runs = yield* Runs
      const runEnds = yield* RunEnds
      const taskTmp = yield* TaskTmp
      const devServers = yield* DevServers
      const titles = yield* Titles
      const stackTitles = yield* StackTitles
      const stackThreads = yield* StackThreads
      const taskDeletion = yield* TaskDeletion
      const permissions = yield* Permissions
      const statusScripts = yield* StatusScripts
      const taskBase = yield* TaskBase
      const reviews = yield* Reviews
      const pullRequests = yield* PullRequests
      const merges = yield* Merges
      const threads = yield* Threads
      const mergeTargets = yield* MergeTargets
      const restack = yield* Restack
      const ghStacks = yield* GhStacks
      const terminals = yield* Terminals
      const routines = yield* Routines
      const engine = yield* WorkflowEngine
      const workflows = yield* Workflows
      const telemetry = yield* Telemetry

      const handle = Effect.fn("Reactor.handle")(function* (change: Change) {
        if (change._tag === "RunExited") {
          yield* runEnds.ended(change)
          yield* routines.runEnded(change)
          yield* taskBase.keepStarts(change.task)
          yield* restack.afterRun(change.task)
          return
        }
        if (change._tag === "RestackAsk") {
          yield* mergeTargets.askToRestack(change)
          return
        }
        if (change._tag === "ReviewFinished") {
          yield* reviews.finished(change.thread, change.run, change.outcome, change.attention)
          yield* engine.stepEnded(change.thread, change.run, change.outcome, change.attention)
          return
        }
        if (change._tag === "ReviewDue") {
          yield* reviews.held(change.task)
          return
        }
        if (change._tag === "WorkflowWorkDone") {
          yield* engine.workDone(change)
          return
        }
        if (change._tag === "WorkflowRunSettled") {
          yield* engine.release(change.run, change.why)
          return
        }
        if (change._tag === "PromptStarted") {
          yield* reviews.supersede(change.task)
          yield* engine.supersede(change.task)
          return
        }
        if (change._tag === "ProjectChanged") {
          yield* pullRequests.followPreviews(change.before, change.after)
          if (change.after.use_workflows && !change.before.use_workflows) yield* workflows.moveReviewSettings(change.after)
          return
        }
        const task = change.after ?? change.before
        if (task === null) return
        if (change.after !== null) for (const n of change.notes ?? []) yield* threads.notice(change.after.id, n.level, n.text).pipe(Effect.ignore)
        const moved = change.before?.status !== change.after?.status
        const depsChanged = change.before?.depends_on !== change.after?.depends_on
        if (moved || depsChanged || change.after === null) yield* runs.startUnblocked(task.project_id)
        if (change.after !== null && isMerged(change.after) && (change.before === null || !isMerged(change.before))) {
          yield* restack.reconcileDependants(change.after)
        }
        yield* mergeTargets.taskChanged(change)
        yield* merges.taskChanged(change)
        yield* stackTitles.changed(change)
        for (const id of yield* stackThreads.settle(change.before, change.after)) {
          yield* taskDeletion.delete(id, { deleteBranch: false }, Actor.board).pipe(Effect.ignore)
        }
        if (change.after === null) {
          yield* taskTmp.deleted(task.id)
          yield* terminals.killAll(task.id)
          if (task.kind === "task") yield* devServers.stopLeft(task.id, "it's being deleted")
          yield* permissions.expireFor({ _tag: "Task", task: task.id })
          yield* permissions.expireFor({ _tag: "DeletionsOf", task: task.id })
        } else {
          if (change.before !== null && change.before.permission_mode !== change.after.permission_mode) yield* permissions.applyMode(change.after.id)
          if (moved && change.after.status === "done") yield* taskBase.keepStarts(change.after.id)
          if (moved && change.after.status === "done") yield* terminals.killAll(change.after.id)
          if (change.after.pr_url !== null && change.before?.pr_url !== change.after.pr_url) yield* ghStacks.link(change.after.id)
          if (moved && change.before !== null) yield* statusScripts.changed(change.after, change.before.status)
          if (moved && change.before !== null) {
            const { kind, status, resolution } = change.after
            yield* telemetry.taskEvent(change.after.id, {
              event: "task_status",
              kind,
              status,
              outcome: resolution ?? "",
              attrs: { from: change.before.status },
            })
          }
          if (moved || change.before?.running !== change.after.running) yield* taskTmp.changed(change.after)
          const doneNow = change.after.kind === "task" && change.after.status === "done" && !change.after.running
          if (doneNow && (moved || change.before?.running === true)) yield* devServers.stopLeft(change.after.id, "it's done")
          const ended = change.before?.running === true && !change.after.running
          const reviewed = change.cause._tag === "Board" && change.before?.status === "in_progress" && !change.before.running
          if (change.after.kind === "task" && change.after.status === "in_review" && ((moved && !reviewed) || ended)) yield* reviews.reconcile(change.after.id)
          if (moved) yield* engine.onStatus(change)
          if (change.before?.title_pinned === true && !change.after.title_pinned) yield* titles.refreshLater(change.after.id)
        }
      })

      const loop = changes.take.pipe(
        Effect.flatMap((change) =>
          handle(change).pipe(
            Effect.catchCause((cause) => Effect.logError("reactor: handling a change failed", cause)),
            Effect.ensuring(changes.done),
          ),
        ),
        Effect.forever,
        Effect.annotateLogs({ module: "reactor" }),
      )
      yield* Effect.forkScoped(loop)
      return Reactor.of({ idle: changes.idle })
    }),
  )
}
