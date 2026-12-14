import { Context, Effect, Exit, Layer, Option } from "effect"
import type { AgentConfigId, ChangeSummary, Reviewer, RunId, Task, TaskId } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { summary as summaryPrompt } from "../prompts/summary.ts"
import type { Outcome } from "../runs/Run.ts"
import type { SendRefused } from "../runs/Runs.ts"
import type { TaskNotFound } from "../tasks/Tasks.ts"
import { failureText, isSummary, label, nonBlank, recoveredOutcome, same, stopSummaries, SUMMARY, summarizersFor, summaryEnd, variantKey } from "./model.ts"
import { makeReviewRunner } from "./runner.ts"

const threadIds = (all: ReadonlyArray<ChangeSummary>) => all.map((s) => s.thread_id).join(" ")

interface Plan {
  readonly spec: Reviewer
  readonly codex: boolean
  readonly configId: AgentConfigId | null
  readonly model: string | null
  readonly effort: string | null
  readonly variant: string
  readonly label: string
}

export class Summaries extends Context.Service<Summaries>()("huntaway-server/review/Summaries", {
  make: Effect.gen(function* () {
    const r = yield* makeReviewRunner

    const startLocked = Effect.fnUntraced(function* (id: TaskId, manual: boolean) {
      const pre = yield* r.preflight(id, manual, {
        verb: "summarise",
        noProject: "only tasks in a project have their changes summarised",
        agentWorking: "the agent is still working",
        noWorktree: "the task has no worktree branch to summarise",
        alreadyRunning: "a summary is already being written",
        skipAuto: (t, p) => !p.auto_summary || p.use_workflows || t.review?.state !== "passed" || t.status !== "in_review",
        isRunning: (t) => t.summaries.some((s) => s.state === "running"),
      })
      if (pre === null) return null
      const { task, project, lastRun, branch, head, work } = pre
      const previous = task.summaries
      const taskConfig = yield* r.facts.config(task)
      const plans: Array<Plan> = []
      for (const spec of summarizersFor(project, Option.getOrNull(yield* r.profiles.get(task.profile_id)))) {
        const cfg = (spec.claude_config_id === null ? null : Option.getOrNull(yield* r.configs.get(spec.claude_config_id))) ?? taskConfig
        const configId = cfg?.id ?? null
        const model = nonBlank(spec.model)
        const effort = nonBlank(spec.effort)
        const variant = variantKey(spec)
        if (plans.some((p) => same(p.configId, configId) && same(p.model, model) && same(p.effort, effort) && p.variant === variant)) continue
        plans.push({ spec, codex: (cfg?.agent ?? "claude") !== "claude", configId, model, effort, variant, label: label(cfg?.name ?? null, model, effort) })
      }
      const existing = (yield* r.tasks.reviewThreads(task.id)).filter(isSummary)
      const writing: Array<readonly [Plan, Task]> = []
      const summaries: Array<ChangeSummary> = []
      for (const plan of plans) {
        const name = plan.spec.name?.trim() ?? ""
        const title = name !== "" ? `Summary of ${task.key} · ${name}` : `Summary of ${task.key}`
        const thread =
          existing.find(
            (t) => same(t.claude_config_id, plan.configId) && same(t.model, plan.model) && same(t.effort, plan.effort) && t.description === plan.variant,
          ) ??
          (yield* r.createThread(task, project, {
            task_type: SUMMARY,
            title,
            description: plan.variant,
            model: plan.model,
            effort: plan.effort,
            claude_config_id: plan.configId,
          }))
        if (!manual) {
          const done = previous.find((s) => s.thread_id === thread.id && s.state === "done" && s.head === head)
          if (done !== undefined) {
            summaries.push(done)
            continue
          }
        }
        if (thread.title !== title) yield* r.writeTask(thread.id, { title })
        const skills = plan.spec.skills ?? []
        const afterRun = yield* r.prepareThread(thread, plan.label, "summary", skills)
        const nm = nonBlank(plan.spec.name)
        summaries.push({
          thread_id: thread.id,
          label: plan.label,
          ...(nm !== null ? { name: nm } : {}),
          ...(skills.length > 0 ? { skills: [...skills] } : {}),
          ...(plan.spec.prompt !== undefined ? { custom_prompt: true } : {}),
          state: "running",
          head,
          text: null,
          after_run: afterRun,
          updated_at: yield* nowTimestamp,
        })
        writing.push([plan, thread])
      }
      if (writing.length === 0) {
        if (threadIds(summaries) !== threadIds(previous)) yield* r.writeTask(task.id, { summaries })
        return null
      }
      const commit = head.slice(0, 10)
      const lastMessage = work.elsewhere ? yield* r.readers.lastAssistantText(task.id) : null
      const texts: Array<string> = []
      for (const [plan, thread] of writing) {
        texts.push(
          summaryPrompt({
            key: task.key,
            title: task.title,
            description: task.description,
            pr_url: task.pr_url,
            review: task.review?.summary ?? null,
            branch,
            base: work.base,
            commit,
            elsewhere: work.elsewhere,
            own_start: work.ownStart,
            last_message: lastMessage,
            prompt: plan.spec.prompt ?? null,
            skills: plan.spec.skills ?? [],
            codex: plan.codex,
          }),
        )
        yield* r.resetThread(thread.id)
      }
      if ((yield* r.recordIfIdle(task.id, lastRun, { summaries })) === null) return yield* r.skip("summarise", manual, "the agent is working again")
      const sent: Array<Exit.Exit<Task, SendRefused | TaskNotFound>> = []
      for (const [i, [, thread]] of writing.entries()) {
        yield* r.notice(thread.id, "info", `Summarising commit ${commit}`)
        sent.push(yield* Effect.exit(r.runs.send(thread.id, { text: texts[i] ?? "", source: "board", auto: true, review: true })))
      }
      const failed = new Map<TaskId, string>()
      writing.forEach(([, t], i) => {
        const res = sent[i]
        if (res !== undefined && Exit.isFailure(res)) failed.set(t.id, failureText(res.cause))
      })
      if (failed.size > 0) {
        const at = yield* nowTimestamp
        yield* r.changeTask(task.id, (t) =>
          Effect.succeed({
            summaries: t.summaries.map((s) => {
              const why = failed.get(s.thread_id)
              return why === undefined || s.state !== "running"
                ? s
                : { ...s, state: "failed" as const, text: `Couldn't start the summary: ${why}`, updated_at: at }
            }),
          }),
        )
      }
      const first = sent.find(Exit.isFailure)
      if (first !== undefined && sent.every(Exit.isFailure)) return yield* first
      yield* r.notice(task.id, "info", `Summarising the changes (commit ${commit})`)
      return yield* r.tasks.get(task.id)
    })

    const start = Effect.fn("Summaries.start")(function* (id: TaskId, manual: boolean) {
      return yield* r.locks.withLock(["summary", id])(startLocked(id, manual))
    })

    const finished = Effect.fn("Summaries.finished")(function* (thread: Task, run: RunId, outcome: Outcome, attention: string | null) {
      const parentId = thread.parent_id
      if (parentId === null) return
      const ended = yield* r.changeTaskWith(parentId, (parent) =>
        Effect.gen(function* () {
          const summary = parent.summaries.find((s) => s.state === "running" && s.thread_id === thread.id)
          if (summary === undefined || !(yield* r.repo.runAfter(thread.id, run, summary.after_run))) return null
          const written = outcome._tag === "Ok" && attention === null ? yield* r.readers.saidSinceAsked(thread.id) : null
          const done: ChangeSummary = Object.assign({}, summary, summaryEnd(outcome, attention, written), { updated_at: yield* nowTimestamp })
          return [{ summaries: parent.summaries.map((s) => (s.thread_id === thread.id ? done : s)) }, { done, several: parent.summaries.length > 1 }] as const
        }),
      )
      if (ended === null) return
      const { done, several } = ended.value
      const title = (what: string) => (several ? `${what} (${done.label})` : what)
      if (done.state === "done") yield* r.notice(parentId, "info", title("Changes summarised"))
      else if (done.state !== "stopped") yield* r.notice(parentId, "warning", title("Couldn't summarise the changes"), done.text)
    })

    const stop = Effect.fn("Summaries.stop")(function* (id: TaskId, superseded: boolean) {
      const why = superseded ? "Stopped because the agent started working on the task again." : "Stopped by the user."
      return yield* r.stopThreads(id, (task, at) => {
        const done = stopSummaries(task.summaries, why, at)
        return done === null ? null : ([{ summaries: done.summaries }, done.running] as const)
      })
    })

    const recover = Effect.fn("Summaries.recover")(function* (id: TaskId) {
      const task = yield* r.tasks.get(id)
      if (task === null) return
      const running: Array<ChangeSummary & { readonly thread: Task }> = []
      for (const s of task.summaries.filter((x) => x.state === "running")) {
        const thread = yield* r.tasks.get(s.thread_id)
        if (thread !== null) running.push({ ...s, thread })
      }
      yield* r.recoverParts(
        running,
        (s, run) => finished(s.thread, run.id, recoveredOutcome(run), run.attention),
        (s) =>
          r
            .changeTask(id, (t) =>
              Effect.map(nowTimestamp, (at) => ({
                summaries: t.summaries.map((x) =>
                  x.thread_id === s.thread_id && x.state === "running"
                    ? { ...x, state: "failed" as const, text: "Couldn't start the summary: the server stopped first", updated_at: at }
                    : x,
                ),
              })),
            )
            .pipe(Effect.asVoid),
      )
    })

    return {
      start,
      reviewPassed: (id: TaskId) => r.guarded(id, "a summary", "Couldn't summarise the changes", start(id, false)),
      finished,
      stop,
      recover,
    }
  }),
}) {
  static readonly layer = Layer.effect(Summaries, Summaries.make)
}
