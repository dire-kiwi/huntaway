import { Cause, Context, Effect, Exit, Layer, Option } from "effect"
import type { Task, TaskId, Timestamp } from "@huntaway/contracts"
import { Tokens } from "../agents/Tokens.ts"
import { WorkflowFacts } from "../agents/WorkflowFacts.ts"
import type { FinishDue } from "../agents/WorkflowFacts.ts"
import { Checkpoints } from "../git/Checkpoints.ts"
import { TaskBase } from "../git/TaskBase.ts"
import { PullRequests } from "../github/PullRequests.ts"
import { Changes } from "../platform/Changes.ts"
import type { Actor, Change } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { todoNudge } from "../prompts/todoNudge.ts"
import { deriveColumns } from "../tasks/decide.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { heldReasonOf } from "../tasks/lanes.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { AgentRequests } from "./AgentRequests.ts"
import { BackgroundWork } from "./BackgroundWork.ts"
import { DevServers } from "./DevServers.ts"
import { decideFinish, isAhead, nudged, nudgeNotice, outcomeOf, reviewDue, todoReason } from "./finish.ts"
import type { FinishDecision } from "./finish.ts"
import type { Run } from "./Run.ts"
import { RunRepo } from "./RunRepo.ts"
import { Runs } from "./Runs.ts"
import { RunWaits } from "./RunWaits.ts"
import { awaitsLead, decideFollowers, isLead, leadFinished, NO_CHANGES } from "./sets.ts"
import { TurnHooks } from "./TurnHooks.ts"

type RunExited = Extract<Change, { readonly _tag: "RunExited" }>

export class RunEnds extends Context.Service<RunEnds>()("huntaway-server/runs/RunEnds", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const locks = yield* KeyedLock
    const repo = yield* RunRepo
    const tasks = yield* TaskRepo
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const events = yield* Events
    const changes = yield* Changes
    const runs = yield* Runs
    const profiles = yield* ProfileRepo
    const configs = yield* AgentConfigRepo
    const tokens = yield* Tokens
    const devServers = yield* DevServers
    const requests = yield* AgentRequests
    const background = yield* BackgroundWork
    const waits = yield* RunWaits
    const turnHooks = yield* TurnHooks
    const checkpoints = yield* Checkpoints
    const pullRequests = yield* PullRequests
    const workflowFacts = yield* WorkflowFacts
    const projects = yield* ProjectRepo
    const config = yield* ServerConfig
    const taskService = yield* Tasks
    const taskBase = yield* TaskBase
    const board: Actor = { _tag: "Board" }

    const write = Effect.fnUntraced(function* (before: Task, columns: TaskColumns, at: Timestamp) {
      yield* tasks.write(before.id, deriveColumns(before, columns, at), at)
      const after = yield* tasks.get(before.id)
      if (after !== null) yield* events.emit({ type: "task", task: after })
      return after
    })

    const recordEnd = (change: RunExited, planOnly: boolean, detached: boolean) =>
      db.tx(
        Effect.gen(function* () {
          const found = yield* repo.get(change.run)
          if (Option.isNone(found)) return null
          const run = found.value
          const at = yield* nowTimestamp
          if (!(yield* repo.end(run.id, at))) return null
          const task = yield* tasks.get(run.task_id)
          if (task === null) return null
          const steers = yield* tasks.takeSteers(task.id, run.id)
          yield* tasks.queueAhead(
            task.id,
            steers.map((s) => ({ text: s.text, source: s.source, automation_run_id: s.automation_run_id, hops: s.hops })),
            at,
          )
          const later = yield* repo.laterThan(run)
          const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
          const due = task.kind === "task" && !task.merging ? yield* workflowFacts.finishDue(task) : null
          const mergesToDone = task.kind === "task" && task.merging ? (yield* workflowFacts.mergeFinish(task)) !== null : false
          const agentConfig = task.claude_config_id === null ? null : Option.getOrNull(yield* configs.get(task.claude_config_id))
          const project = task.kind === "task" && task.project_id !== null ? Option.getOrNull(yield* projects.get(task.project_id)) : null
          const decision = decideFinish({
            outcome: outcomeOf(run, change.exit, change.errorTail, detached),
            run,
            task,
            limitAhead: isAhead(task.limit_reset_at, at),
            limitWait: profile?.limit_wait ?? false,
            configName: agentConfig?.name ?? "Its config",
            mergeHeld: task.kind === "task" && task.project_id !== null ? heldReasonOf(yield* tasks.projectTasks(task.project_id), task) : null,
            mergesToDone,
            finishDue: due === null ? null : { status: due.status, asksFinish: due.asksFinish },
            planOnly,
            nudged: nudged(yield* readers.lastUserMessage(task.id)),
            endOfMergeQueue: yield* tasks.endPosition(task.project_id, "ready_for_merge"),
            reviewDue: reviewDue(task, project, config.noAgents),
          })
          for (const n of decision.notices) yield* threads.notice(task.id, n.level, n.text, n.detail).pipe(Effect.orDie)
          const queued = (yield* tasks.queued(task.id))
            .map((q) => q.text)
            .filter((t) => t.trim() !== "")
            .join("\n\n")
          return { run, decision, later, queued: queued === "" ? null : queued, due }
        }),
      )

    const writeColumn = (run: Run, columns: TaskColumns) =>
      db.tx(
        Effect.gen(function* () {
          if (yield* repo.laterThan(run)) return null
          const before = yield* tasks.get(run.task_id)
          if (before === null) return null
          const next =
            run.kind === "compact" && before.settled_at != null && !Object.hasOwn(columns, "settled_at")
              ? { ...columns, settled_at: before.settled_at }
              : columns
          const after = yield* write(before, next, yield* nowTimestamp)
          return after === null ? null : { before, after }
        }),
      )

    const nudge = Effect.fnUntraced(function* (task: TaskId, items: NonNullable<FinishDecision["nudge"]>, due: FinishDue | null, hops: number) {
      const notice = nudgeNotice(items)
      yield* threads.notice(task, notice.level, notice.text, notice.detail).pipe(Effect.ignore)
      const row = yield* tasks.get(task)
      const text = row === null ? todoNudge(items) : yield* workflowFacts.withDueFinish(row, due, todoNudge(items))
      if (Exit.isSuccess(yield* Effect.exit(runs.send(task, { text, source: "board", auto: true, hops })))) return
      yield* Effect.logWarning(`task=${task} asking its agent to finish its todo list failed`)
      const done = yield* locks.withLock(["task", task])(
        db.tx(
          Effect.gen(function* () {
            const before = yield* tasks.get(task)
            if (before === null || before.status !== "in_progress" || before.running) return null
            const after = yield* write(before, { status: "needs_attention", attention_reason: todoReason(items) }, yield* nowTimestamp)
            return after === null ? null : { before, after }
          }),
        ),
      )
      if (done !== null) yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: board })
    })

    const turnCheckpoints = Effect.fnUntraced(function* (change: RunExited) {
      const found = yield* repo.get(change.run)
      if (Option.isNone(found) || !found.value.isLive) return false
      const run = found.value
      if (run.phase === "running" && !run.between_turns && run.kind !== "compact") {
        yield* checkpoints.afterTurn(run, outcomeOf(run, change.exit, change.errorTail)._tag === "Failed" ? "failed" : "stopped")
      }
      const task = yield* tasks.get(run.task_id)
      return task === null ? false : yield* checkpoints.planOnly(task, run)
    })

    const releaseFollowers = Effect.fnUntraced(function* (run: Run) {
      for (const id of yield* repo.granted(run.id)) {
        const f = yield* tasks.get(id)
        if (f === null || f.status !== "todo" || f.running) continue
        const queued = yield* tasks.queued(f.id)
        if (queued.length === 0) continue
        const start = queued.every((q) => q.text.trim() === "") ? runs.send(f.id, { text: "", source: "board" }) : runs.sendQueued(f.id)
        yield* start.pipe(
          Effect.catchCause((cause) =>
            Effect.andThen(
              Effect.logWarning(`task=${f.id}: sending what was queued while its lead worked failed`, cause),
              threads.notice(f.id, "error", `Couldn't send the queued message: ${Cause.pretty(cause).split("\n")[0] ?? "it failed"}`).pipe(Effect.ignore),
            ),
          ),
        )
      }
    })

    const settleFollowers = Effect.fnUntraced(function* (leadId: TaskId, decision: FinishDecision) {
      if (!leadFinished(decision)) return
      const lead = yield* tasks.get(leadId)
      if (lead === null || !isLead(lead)) return
      const waiting = (yield* tasks.inSet(lead.id)).slice(1).filter(awaitsLead)
      const facts = yield* Effect.forEach(waiting, (task) => Effect.map(taskBase.hasWorkToMerge(task), (work) => ({ task, work })), { concurrency: 1 })
      for (const move of decideFollowers(decision, facts)) {
        const key = waiting.find((t) => t.id === move.task)?.key ?? move.task
        const review = move._tag === "Review"
        const after = yield* taskService
          .change(move.task, (t) => (!awaitsLead(t) ? null : review ? { status: "in_review" } : { status: "done", resolution: "not_done" }), board)
          .pipe(Effect.catchTag("TaskNotFound", () => Effect.succeed(null)))
        if (after === null || after.status === "todo") continue
        if (review) {
          yield* threads
            .notice(lead.id, "info", `Moved ${key} to In review: it has changes in its repository, reviewed and merged as its own task`)
            .pipe(Effect.ignore)
          yield* pullRequests.findLater(move.task)
        } else {
          yield* threads.notice(lead.id, "info", `Closed ${key} as not done: ${NO_CHANGES}`).pipe(Effect.ignore)
          yield* threads.notice(move.task, "info", `Closed as not done when ${lead.key}'s run ended: ${NO_CHANGES}`).pipe(Effect.ignore)
        }
      }
    })

    return {
      ended: Effect.fn("RunEnds.ended")(function* (change: RunExited) {
        yield* turnHooks.turnEnded(change.task)
        const planOnly = yield* turnCheckpoints(change)
        const detached = (yield* background.detached(change.run)).length > 0
        const first = yield* locks.withLock(["task", change.task])(recordEnd(change, planOnly, detached))
        if (first === null) return
        const { run, decision, later } = first
        yield* waits.over(run.task_id, run.id)
        yield* tokens.runEnded(run.task_id)
        yield* background.runEnded(run)
        yield* devServers.notifyRunEnded(run.task_id)
        yield* requests.ended(run, !later)
        yield* threads.endPreview(run.task_id)
        if (run.kind === "review") {
          yield* changes.offer({
            _tag: "ReviewFinished",
            thread: run.task_id,
            run: run.id,
            outcome: outcomeOf(run, change.exit, change.errorTail),
            attention: run.attention,
          })
        }
        yield* releaseFollowers(run)
        if (later) return
        yield* pullRequests.findLater(run.task_id)
        if (first.queued !== null && decision.sendQueued) {
          const sent = yield* Effect.exit(runs.sendQueued(run.task_id))
          if (Exit.isSuccess(sent) && (sent.value.running || sent.value.waiting)) return
          if (Exit.isFailure(sent) && !(yield* runs.isRunning(run.task_id))) {
            yield* threads
              .notice(run.task_id, "error", `Couldn't send the queued message: ${Cause.pretty(sent.cause).split("\n")[0] ?? "it failed"}`, first.queued)
              .pipe(Effect.ignore)
          }
        }
        const done = yield* locks.withLock(["task", run.task_id])(writeColumn(run, decision.columns))
        if (done === null) return
        yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: board })
        if (decision.nudge !== null) yield* nudge(run.task_id, decision.nudge, first.due, run.hops)
        if (decision.review) yield* changes.offer({ _tag: "ReviewDue", task: run.task_id })
        if ((decision.workDone && first.due !== null) || decision.mergeFinished) {
          const due = decision.workDone ? first.due : null
          yield* changes.offer({
            _tag: "WorkflowWorkDone",
            task: run.task_id,
            due: due === null ? null : { workflow_id: due.workflow_id, node: due.node, run_id: due.run_id },
            mergeFinished: decision.mergeFinished,
          })
        }
        yield* settleFollowers(run.task_id, decision)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
