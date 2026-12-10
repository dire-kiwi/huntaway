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
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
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
import { TurnHooks } from "./TurnHooks.ts"
import { awaitsLead, decideFollowers, isLead, leadFinished, NO_CHANGES } from "./sets.ts"

// What the reactor does with `RunExited` (docs/plan/07-agents.md, When a run ends; inventory 01, section 9): under the
// task's lock, the run's outcome, the run recorded as exited, the steers it never took in queued again ahead of what
// was queued since, and the task's column decided (`decideFinish`) — unless a later run has started, whose start and
// end set the task's state; then what is queued is sent before the column is written (so the card stays where it is),
// and the column written, with a `TaskChanged` for the reactor.

type RunExited = Extract<Change, { readonly _tag: "RunExited" }>

/** The first part's findings, under the lock. */
interface Ended {
  readonly run: Run
  readonly decision: FinishDecision
  /** A run of the task has started since: the task's state is that run's. */
  readonly later: boolean
  readonly queued: string | null
  /** 6.6: the workflow column whose work the run did, which takes the task on (`WorkflowFacts.finishDue`). */
  readonly due: FinishDue | null
}

export interface RunEndsShape {
  /** The end of a run (its exit, or its launch given up on). Idempotent: a run already ended is left alone. */
  readonly ended: (change: RunExited) => Effect.Effect<void>
}

export class RunEnds extends Context.Service<RunEnds, RunEndsShape>()("huntaway-server/runs/RunEnds") {
  static readonly layer = Layer.effect(
    RunEnds,
    Effect.gen(function* () {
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
      // HE-118: a set's lead's run's end moves the set's tasks it worked in.
      const taskService = yield* Tasks
      const taskBase = yield* TaskBase

      const board: Actor = { _tag: "Board" }

      /** Writes `columns` on `before` with what follows from them, in the caller's transaction; the task after. */
      const write = Effect.fnUntraced(function* (before: Task, columns: TaskColumns, at: Timestamp) {
        yield* tasks.write(before.id, deriveColumns(before, columns, at), at)
        const after = yield* tasks.get(before.id)
        if (after !== null) yield* events.emit({ type: "task", task: after })
        return after
      })

      /** Part one, under the lock: the outcome, the run ended, its steers queued again, the decision and its notices. */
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
            // What the agent never took in goes with the next prompt, ahead of anything queued since.
            const steers = yield* tasks.takeSteers(task.id, run.id)
            yield* tasks.queueAhead(
              task.id,
              steers.map((s) => ({ text: s.text, source: s.source, automation_run_id: s.automation_run_id, hops: s.hops })),
              at,
            )
            const later = yield* repo.laterThan(run)
            const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
            // 6.6: what the project's workflows make of the run's end: the column that takes the task on, and its merge.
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
              // 4.7: what it merges into (or lands after) was closed or deleted while it ran.
              mergeHeld: task.kind === "task" && task.project_id !== null ? heldReasonOf(yield* tasks.projectTasks(task.project_id), task) : null,
              mergesToDone,
              finishDue: due === null ? null : { status: due.status, asksFinish: due.asksFinish },
              planOnly,
              nudged: nudged(yield* readers.lastUserMessage(task.id)),
              endOfMergeQueue: yield* tasks.endPosition(task.project_id, "ready_for_merge"),
              reviewDue: reviewDue(task, project, config.noAgents),
            })
            // Said once, by the run's own end: a later run's start doesn't unsay it.
            for (const n of decision.notices) yield* threads.notice(task.id, n.level, n.text, n.detail).pipe(Effect.orDie)
            const queued = (yield* tasks.queued(task.id))
              .map((q) => q.text)
              .filter((t) => t.trim() !== "")
              .join("\n\n")
            const ended: Ended = { run, decision, later, queued: queued === "" ? null : queued, due }
            return ended
          }),
        )

      /** Part two, under the lock: the column, unless a run has started since. */
      const writeColumn = (run: Run, columns: TaskColumns) =>
        db.tx(
          Effect.gen(function* () {
            if (yield* repo.laterThan(run)) return null
            const before = yield* tasks.get(run.task_id)
            if (before === null) return null
            // A compaction never disturbs a settled task's inbox state (HE-160), matching `Runs.register`.
            const next =
              run.kind === "compact" && before.settled_at != null && !Object.hasOwn(columns, "settled_at")
                ? { ...columns, settled_at: before.settled_at }
                : columns
            const after = yield* write(before, next, yield* nowTimestamp)
            return after === null ? null : { before, after }
          }),
        )

      /** Ask the agent to finish its todo list; one that can't be asked (its project archived, say) needs attention. */
      /** `hops`: the run's, as the nudge carries on its work (docs/plan/07-agents.md, Hops between agents). */
      const nudge = Effect.fnUntraced(function* (task: TaskId, items: NonNullable<FinishDecision["nudge"]>, due: FinishDue | null, hops: number) {
        const notice = nudgeNotice(items)
        yield* threads.notice(task, notice.level, notice.text, notice.detail).pipe(Effect.ignore)
        // 6.6: `finish_work` is the run's that called it, so the run this message starts is told again how to say it's done.
        const row = yield* tasks.get(task)
        const text = row === null ? todoNudge(items) : yield* workflowFacts.withDueFinish(row, due, todoNudge(items))
        const sent = yield* Effect.exit(runs.send(task, { text, source: "board", auto: true, hops }))
        if (Exit.isSuccess(sent)) return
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

      /**
       * 4.3: the checkpoints of the run's turns. A turn the agent never ended (stopped, failed or killed) gets its
       * checkpoint here, while the run still holds the thread: before a rewind or the next run (a queued message) can ask
       * for theirs. Then whether the run only wrote its plan (HA-198), once its turns' checkpoints are taken.
       */
      const turnCheckpoints = Effect.fnUntraced(function* (change: RunExited) {
        const found = yield* repo.get(change.run)
        if (Option.isNone(found) || !found.value.isLive) return false
        const run = found.value
        if (run.phase === "running" && !run.between_turns && run.kind !== "compact") {
          const failed = outcomeOf(run, change.exit, change.errorTail)._tag === "Failed"
          yield* checkpoints.afterTurn(run, failed ? "failed" : "stopped")
        }
        const task = yield* tasks.get(run.task_id)
        return task === null ? false : yield* checkpoints.planOnly(task, run)
      })

      /**
       * HE-118: the end of a set's lead's run lets go the tasks it held (`RunRepo.granted`, only those): what was queued for
       * one meanwhile, still in To do, is sent as any message is, so it waits for its dependencies or a usage limit as it
       * would have (a run of the lead started since holds again those it was given).
       */
      const releaseFollowers = Effect.fnUntraced(function* (run: Run) {
        for (const id of yield* repo.granted(run.id)) {
          const f = yield* tasks.get(id)
          if (f === null || f.status !== "todo" || f.running) continue
          const queued = yield* tasks.queued(f.id)
          if (queued.length === 0) continue
          // Only blank rows (a Start held for it), which `sendQueued` has nothing to send for: a Start again, not the board's
          // own (`auto`, which skips the dependencies' wait), which takes the blank rows with it.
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

      /**
       * HE-118: a set's lead's run that ended with its work finished (`decideFollowers`) moves each of the set's tasks
       * waiting for it: with work (`TaskBase.hasWorkToMerge`) to In review, else closed as not done; the lead's thread
       * says what it did. Each move is under the task's lock, and only for one still waiting.
       */
      const settleFollowers = Effect.fnUntraced(function* (leadId: TaskId, decision: FinishDecision) {
        // Git is asked about the followers only once the lead's work is finished.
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

      const ended = Effect.fn("RunEnds.ended")(function* (change: RunExited) {
        // 6.2: what a stopped or failed run had written of its documents, kept as its turn's (before the plan rule reads them).
        yield* turnHooks.turnEnded(change.task)
        const planOnly = yield* turnCheckpoints(change)
        // HA-409: the board ended it at its turn's end, leaving its dev servers running.
        const detached = (yield* background.detached(change.run)).length > 0
        const first = yield* locks.withLock(["task", change.task])(recordEnd(change, planOnly, detached))
        if (first === null) return
        const { run, decision, later } = first
        // What the run had going goes with it: its wait is over (the old `wait.ended`), its tokens are counted, its
        // servers looked for a while longer, its prompts expire (`AgentRequests`' handlers), the reply being written ends.
        yield* waits.over(run.task_id, run.id)
        yield* tokens.runEnded(run.task_id)
        yield* background.runEnded(run)
        yield* devServers.notifyRunEnded(run.task_id)
        yield* requests.ended(run, !later)
        yield* threads.endPreview(run.task_id)
        // 4.6: a review or summary thread's run only stops running here; its outcome is the review's (`Reviews.finished`).
        if (run.kind === "review") {
          const outcome = outcomeOf(run, change.exit, change.errorTail)
          yield* changes.offer({ _tag: "ReviewFinished", thread: run.task_id, run: run.id, outcome, attention: run.attention })
        }
        // HE-118: a lead's run lets the set's tasks it held go.
        yield* releaseFollowers(run)
        if (later) return
        // 4.5: the pull request its agent may have opened, looked up in the background for a task with a branch and none.
        yield* pullRequests.findLater(run.task_id)
        // The queued message carries on the conversation, so the task stays where it is. Out of usage, it would only be
        // refused too: it stays queued for when the limit resets.
        if (first.queued !== null && decision.sendQueued) {
          const sent = yield* Effect.exit(runs.sendQueued(run.task_id))
          if (Exit.isSuccess(sent) && (sent.value.running || sent.value.waiting)) return
          if (Exit.isFailure(sent) && !(yield* runs.isRunning(run.task_id))) {
            const why = Cause.pretty(sent.cause).split("\n")[0] ?? "it failed"
            yield* threads.notice(run.task_id, "error", `Couldn't send the queued message: ${why}`, first.queued).pipe(Effect.ignore)
          }
        }
        const done = yield* locks.withLock(["task", run.task_id])(writeColumn(run, decision.columns))
        if (done === null) return
        yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: board })
        if (decision.nudge !== null) yield* nudge(run.task_id, decision.nudge, first.due, run.hops)
        // 4.6: the task stays in In progress while it's reviewed (HE-66); the reactor starts the review.
        if (decision.review) yield* changes.offer({ _tag: "ReviewDue", task: run.task_id })
        // 6.6: the workflow column that held the task goes on from there, or its workflow moves the merged task to Done.
        if ((decision.workDone && first.due !== null) || decision.mergeFinished) {
          const due = decision.workDone ? first.due : null
          yield* changes.offer({
            _tag: "WorkflowWorkDone",
            task: run.task_id,
            due: due === null ? null : { workflow_id: due.workflow_id, node: due.node, run_id: due.run_id },
            mergeFinished: decision.mergeFinished,
          })
        }
        // HE-118: after the lead's own move, the set's tasks it worked in follow it.
        yield* settleFollowers(run.task_id, decision)
      })

      return RunEnds.of({ ended })
    }),
  )
}
