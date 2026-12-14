import { Context, Effect, Exit, Layer, Option } from "effect"
import type { Review, ReviewerRun, RunId, Task, TaskId } from "@huntaway/contracts"
import { reviewerInstructions } from "../agents/prompts/project.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { REPLIES, review as reviewPrompt, reviewSkills } from "../prompts/review.ts"
import type { ReviewWork } from "../prompts/review.ts"
import { reviewFixes } from "../prompts/reviewFixes.ts"
import type { Outcome } from "../runs/Run.ts"
import type { SendRefused } from "../runs/Runs.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { changesCode } from "./changesCode.ts"
import {
  decideExtend,
  decideIssues,
  endPart,
  failureText,
  found,
  inProgress,
  isReviewer,
  label,
  listed,
  nonBlank,
  recoveredOutcome,
  reviewerEnd,
  reviewersFor,
  ReviewRefused,
  same,
  stopReview,
  submission,
  submitted,
} from "./model.ts"
import type { Submitted } from "./model.ts"
import { ReviewStats } from "./ReviewStats.ts"
import { makeReviewRunner } from "./runner.ts"
import { Summaries } from "./Summaries.ts"

export const RECORDED = "Recorded. End your turn now with a short summary of the review."

export class Reviews extends Context.Service<Reviews>()("huntaway-server/review/Reviews", {
  make: Effect.gen(function* () {
    const r = yield* makeReviewRunner
    const stats = yield* ReviewStats
    const summaries = yield* Summaries

    const changedElsewhere = Effect.fnUntraced(function* (task: Task, dir: string, previous: Review | null) {
      const since = previous !== null && (previous.state === "passed" || previous.state === "issues") ? previous.updated_at : null
      if ((yield* r.readers.toolCallsSince(task.id, since)).some((c) => changesCode(c.call, c.result))) return true
      if (since === null && task.pr_url !== null && task.pr_url.trim() !== "") return true
      const o = yield* r.git.run(dir, ["status", "--porcelain"]).pipe(Effect.orElseSucceed(() => null))
      return o !== null && o.ok && o.stdout.trim() !== ""
    })

    const endThreadPart = Effect.fnUntraced(function* (
      parent: TaskId,
      thread: TaskId,
      run: RunId | null,
      end: (p: ReviewerRun) => Pick<ReviewerRun, "state" | "summary">,
    ) {
      const ended = yield* r.changeTaskWith(parent, (task) =>
        Effect.gen(function* () {
          const rev = inProgress(task.review, thread)
          const part = rev?.reviewers.find((p) => p.thread_id === thread)
          if (rev === null || part === undefined) return null
          if (run !== null && !(yield* r.repo.runAfter(thread, run, part.after_run))) return null
          const next = endPart(rev, thread, end, yield* nowTimestamp)
          return next === null ? null : ([{ review: next }, next] as const)
        }),
      )
      return ended === null || ended.value.state === "running" ? null : { task: ended.after, review: ended.value }
    })

    const leave = (id: TaskId) =>
      r
        .changeTask(id, (task) =>
          Effect.gen(function* () {
            if (task.kind !== "task" || task.status !== "in_progress" || task.running || task.waiting || task.merging) return null
            if (task.review?.state === "running" || (yield* r.runs.isRunning(id))) return null
            return { status: "in_review" as const, attention_reason: null }
          }),
        )
        .pipe(Effect.asVoid)

    const sendIssues = Effect.fnUntraced(function* (id: TaskId, review: Review) {
      const task = yield* r.tasks.get(id)
      if (task === null) return
      const project = task.project_id === null ? null : Option.getOrNull(yield* r.projects.get(task.project_id))
      const decision = decideIssues({ status: task.status, running: task.running || (yield* r.runs.isRunning(id)) }, review, project?.review_rounds ?? 0)
      if (decision._tag === "MovedOn") {
        yield* r.notice(id, "warning", found(review), listed(review))
        return
      }
      if (decision._tag === "OutOfRounds") {
        yield* r.notice(id, "warning", found(review), listed(review))
        yield* r.writeTask(id, { status: "needs_attention", attention_reason: decision.reason })
        return
      }
      yield* r.writeTask(id, { review: decision.review })
      const sent = yield* Effect.exit(
        r.runs.send(id, {
          text: reviewFixes(decision.review.issues, decision.review.reviewers.length),
          source: "board",
          auto: true,
          review_round: decision.review.fixes,
        }),
      )
      if (Exit.isFailure(sent)) {
        yield* r.notice(id, "error", "Couldn't send the review's issues to the agent", failureText(sent.cause))
        yield* leave(id)
      }
    })

    const act = Effect.fnUntraced(function* (task: Task, review: Review) {
      if (review.state === "passed") {
        yield* leave(task.id)
        yield* r.notice(task.id, "info", "Review passed", review.summary)
        yield* summaries.reviewPassed(task.id)
      } else if (review.state === "issues") yield* sendIssues(task.id, review)
      else {
        yield* leave(task.id)
        yield* r.notice(task.id, "warning", "Review didn't finish", review.summary)
      }
    })

    const startLocked = Effect.fnUntraced(function* (id: TaskId, manual: boolean) {
      const pre = yield* r.preflight(id, manual, {
        verb: "review",
        noProject: "only tasks in a project can be reviewed",
        agentWorking: "the agent is still working; its changes are reviewed when it finishes",
        noWorktree: "the task has no worktree branch to review",
        alreadyRunning: "a review is already running",
        skipAuto: (_t, p) => !p.auto_review || p.use_workflows,
        isRunning: (t) => t.review?.state === "running",
      })
      if (pre === null) return null
      const { task, project, lastRun, dir, branch, head, work } = pre
      const previous = task.review
      const done = work.elsewhere ? ["passed"] : ["passed", "issues"]
      if (!manual && previous !== null && previous.head === head && done.includes(previous.state)) return null
      if (work.elsewhere && !manual && !(yield* changedElsewhere(task, dir, previous))) {
        yield* r.notice(
          task.id,
          "info",
          "Not reviewed: no code changes",
          "The branch has no commits of its own, and the agent didn't edit files, commit, push or open a pull request. Use Review now to review it anyway.",
        )
        return null
      }
      const specs = reviewersFor(project, Option.getOrNull(yield* r.profiles.get(task.profile_id)))
      const taskConfig = yield* r.facts.config(task)
      const existing = (yield* r.tasks.reviewThreads(task.id)).filter(isReviewer)
      const parts: Array<ReviewerRun> = []
      const instructions: Array<string> = []
      for (const spec of specs) {
        const cfg = (spec.claude_config_id === null ? null : Option.getOrNull(yield* r.configs.get(spec.claude_config_id))) ?? taskConfig
        const configId = cfg?.id ?? null
        const model = nonBlank(spec.model)
        const effort = nonBlank(spec.effort)
        const lbl = label(cfg?.name ?? null, model, effort)
        const at = existing.findIndex((t) => same(t.claude_config_id, configId) && same(t.model, model) && same(t.effort, effort))
        const reused = at >= 0 ? (existing.splice(at, 1)[0] ?? null) : null
        const thread =
          reused ??
          (yield* r.createThread(task, project, {
            task_type: null,
            title: specs.length > 1 ? `Review of ${task.key} (${lbl})` : `Review of ${task.key}`,
            description: "",
            model,
            effort,
            claude_config_id: configId,
          }))
        const skills = spec.skills ?? []
        const afterRun = yield* r.prepareThread(thread, lbl, "review", skills)
        instructions.push(reviewerInstructions(project, spec) + reviewSkills(skills, (cfg?.agent ?? "claude") !== "claude"))
        parts.push({ thread_id: thread.id, label: lbl, state: "running", summary: null, issues: [], after_run: afterRun })
      }
      const first = parts[0]
      if (first === undefined) return null
      const fixed = previous?.state === "issues" ? previous.issues : []
      const at = yield* nowTimestamp
      const review: Review = {
        thread_id: first.thread_id,
        state: "running",
        head,
        summary: null,
        issues: [],
        fixes: manual ? 0 : (previous?.fixes ?? 0),
        extra_rounds: manual ? 0 : (previous?.extra_rounds ?? 0),
        updated_at: at,
        started_at: at,
        reviewers: parts,
      }
      if ((yield* r.recordIfIdle(task.id, lastRun, { review })) === null) {
        return yield* r.skip("review", manual, "the agent is working again; its changes are reviewed when it finishes")
      }
      const commit = head.slice(0, 10)
      const where: ReviewWork = work.elsewhere
        ? { kind: "elsewhere", last_message: yield* r.readers.lastAssistantText(task.id) }
        : { kind: "branch", own_start: work.ownStart }
      const replies = yield* r.readers.userReplies(task.id, REPLIES)
      let started = 0
      let failed: Exit.Exit<Task, SendRefused | TaskNotFound> | null = null
      for (const [i, part] of parts.entries()) {
        const text = reviewPrompt({
          key: task.key,
          title: task.title,
          description: task.description,
          pr_url: task.pr_url,
          branch,
          base: work.base,
          commit,
          work: where,
          fixed,
          replies,
          instructions: instructions[i] ?? "",
        })
        yield* r.resetThread(part.thread_id)
        if (inProgress((yield* r.tasks.get(task.id))?.review ?? null, part.thread_id) === null) return yield* r.tasks.get(task.id)
        yield* r.notice(part.thread_id, "info", `Reviewing commit ${commit}`)
        const sent = yield* Effect.exit(r.runs.send(part.thread_id, { text, source: "board", auto: true, review: true }))
        if (Exit.isSuccess(sent)) {
          started += 1
          if (inProgress((yield* r.tasks.get(task.id))?.review ?? null, part.thread_id) === null) yield* r.runs.stop(part.thread_id)
          continue
        }
        const ended = yield* endThreadPart(task.id, part.thread_id, null, () => ({
          state: "failed",
          summary: `Couldn't start the review: ${failureText(sent.cause)}`,
        }))
        if (ended !== null && started > 0) yield* act(ended.task, ended.review)
        failed ??= sent
      }
      if (failed !== null && started === 0) return yield* failed
      yield* r.notice(task.id, "info", `Reviewing the changes (commit ${commit})${parts.length > 1 ? ` with ${parts.length} reviewers` : ""}`)
      yield* r.changeTask(task.id, (now) =>
        Effect.gen(function* () {
          if ((now.status !== "in_review" && now.status !== "needs_attention") || now.merging || now.review?.state !== "running") return null
          if (yield* r.repo.laterRun(task.id, lastRun)) return null
          return { status: "in_progress" as const, attention_reason: null }
        }),
      )
      return yield* r.tasks.get(task.id)
    })

    const start = Effect.fn("Reviews.start")(function* (id: TaskId, manual: boolean) {
      return yield* r.locks.withLock(["review", id])(startLocked(id, manual))
    })

    const stopReviewOf = (id: TaskId, why: string) =>
      r.stopThreads(id, (task, at) => {
        const done = stopReview(task.review, why, at)
        return done === null ? null : ([{ review: done.review }, done.running] as const)
      })

    const finished = Effect.fn("Reviews.finished")(function* (threadId: TaskId, run: RunId, outcome: Outcome, attention: string | null) {
      const thread = yield* r.tasks.get(threadId)
      if (thread === null || thread.kind !== "review" || thread.parent_id === null || thread.task_type === "workflow") return
      if (thread.task_type === "summary") {
        yield* summaries.finished(thread, run, outcome, attention)
        return
      }
      const ended = yield* endThreadPart(thread.parent_id, thread.id, run, reviewerEnd(outcome, attention))
      if (ended !== null) yield* act(ended.task, ended.review)
    })

    const submit = Effect.fn("Reviews.submit")(function* (thread: Task, run: RunId, args: Submitted) {
      if (thread.kind !== "review") return yield* ReviewRefused.invalid("submit_review is only for review threads")
      if (thread.parent_id === null) return yield* ReviewRefused.conflict("no review is in progress, so there's nothing to submit")
      const recorded = yield* r.changeTask(thread.parent_id, (task) =>
        Effect.gen(function* () {
          const rev = inProgress(task.review, thread.id)
          const part = rev?.reviewers.find((p) => p.thread_id === thread.id)
          if (rev === null || part === undefined) return yield* ReviewRefused.conflict("no review is in progress, so there's nothing to submit")
          if (!(yield* r.repo.runAfter(thread.id, run, part.after_run))) {
            return yield* ReviewRefused.conflict("the review this run was asked for has ended, so there's nothing to submit")
          }
          const s = submission(args)
          const at = yield* nowTimestamp
          yield* stats.record(
            {
              task_id: task.id,
              thread_id: thread.id,
              round: rev.started_at ?? rev.updated_at,
              run_id: run,
              verdict: s.verdict,
              serious: s.issues.length,
              minor: s.minor === null ? 0 : s.minor.length,
              summary: s.summary,
              label: part.label,
            },
            at,
          )
          return { review: submitted(rev, thread.id, s, at) }
        }),
      )
      if (recorded === null) return yield* ReviewRefused.conflict("no review is in progress, so there's nothing to submit")
      return { ok: true, note: RECORDED }
    })

    const extend = Effect.fn("Reviews.extend")(function* (id: TaskId) {
      const extended = yield* r.changeTaskWith(id, (task) =>
        Effect.gen(function* () {
          const project = task.project_id !== null && task.kind === "task" ? Option.getOrNull(yield* r.projects.get(task.project_id)) : null
          if (project === null) return yield* ReviewRefused.conflict("only tasks in a project are reviewed")
          const decision = decideExtend(
            { status: task.status, merging: task.merging, review: task.review, running: task.running || (yield* r.runs.isRunning(task.id)) },
            project.review_rounds,
          )
          if (decision._tag === "Refused") return yield* ReviewRefused.conflict(decision.reason)
          return [{ review: decision.review }, { before: task.review, given: decision }] as const
        }),
      )
      if (extended === null) return yield* new TaskNotFound({ id })
      const { before, given } = extended.value
      const sent = yield* Effect.exit(
        r.runs.send(id, {
          text: reviewFixes(given.review.issues, given.review.reviewers.length),
          source: "board",
          auto: true,
          review_round: given.review.fixes,
        }),
      )
      if (Exit.isSuccess(sent)) {
        yield* r.notice(id, "info", `Given ${given.more === 1 ? "another round of fixes" : `${given.more} more rounds of fixes`}`)
        return sent.value
      }
      yield* r.changeTask(id, (task) =>
        Effect.succeed(
          task.review !== null &&
            task.review.fixes === given.review.fixes &&
            task.review.extra_rounds === given.review.extra_rounds &&
            task.review.updated_at === given.review.updated_at
            ? { review: before }
            : null,
        ),
      )
      return yield* sent
    })

    const reconcileAll = Effect.gen(function* () {
      for (const id of yield* r.repo.unsettled) {
        yield* Effect.gen(function* () {
          const review = (yield* r.tasks.get(id))?.review ?? null
          if (review !== null && review.state === "running") {
            yield* r.recoverParts(
              review.reviewers.filter((p) => p.state === "running"),
              (part, row) => finished(part.thread_id, row.id, recoveredOutcome(row), row.attention),
              (part) =>
                Effect.flatMap(
                  endThreadPart(id, part.thread_id, null, () => ({ state: "failed", summary: "Couldn't start the review: the server stopped first" })),
                  (ended) => (ended === null ? Effect.void : act(ended.task, ended.review)),
                ),
            )
          }
          yield* summaries.recover(id)
        }).pipe(Effect.catchCause((cause) => Effect.logError(`task=${id} settling a review the server stopped during`, cause)))
      }
    }).pipe(Effect.withSpan("Reviews.reconcileAll"))

    const reconcile = (id: TaskId) => r.guarded(id, "a review", "Couldn't start the review", start(id, false))

    return {
      start,
      reconcile,
      held: Effect.fn("Reviews.held")(function* (id: TaskId) {
        yield* reconcile(id)
        yield* leave(id)
      }),
      submit,
      finished,
      supersede: Effect.fn("Reviews.supersede")(function* (id: TaskId) {
        yield* stopReviewOf(id, "Stopped because the agent started working on the task again.")
        yield* summaries.stop(id, true)
      }),
      stopTask: Effect.fn("Reviews.stopTask")(function* (id: TaskId) {
        const agent = (yield* r.runs.stop(id)).stopped
        const reviewing = yield* stopReviewOf(id, "Stopped by the user.")
        if (reviewing) {
          yield* r.notice(id, "warning", "Review stopped")
          yield* leave(id)
        }
        const summarising = yield* summaries.stop(id, false)
        return { stopped: agent || reviewing || summarising }
      }),
      extend,
      reconcileAll,
    }
  }),
}) {
  static readonly layer = Layer.effect(Reviews, Reviews.make)
}
