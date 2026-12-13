import { Cause, Clock, Effect, Exit, Option, Ref } from "effect"
import type { ChildProcessSpawner } from "effect/process"
import { AgentConfigId, Effort, Timestamp } from "@huntaway/contracts"
import type { AutomationId, AutomationRun, Invalid, ProjectId, Task, TaskId } from "@huntaway/contracts"
import type { ProjectRepoShape } from "../projects/ProjectRepo.ts"
import type { RunsShape } from "../runs/Runs.ts"
import { expandTilde } from "../settings/Folders.ts"
import type { TasksShape } from "../tasks/Tasks.ts"
import type { AutomationRepoShape, StoredAutomation, StoredRun } from "./AutomationRepo.ts"
import { eventLabel, namesHistory, render, untrustedNote } from "./delivery.ts"
import type { Delivery, Vars } from "./delivery.ts"
import { failed, runPrecheck, SINCE_USER_MESSAGE_ENV, skipped } from "./precheck.ts"
import type { RunStopped } from "./precheck.ts"
import type { RoutineHostShape } from "./RoutineHost.ts"
import type { RoutinesShape } from "./Routines.ts"
import { activeContains, activeText, formatLocal, isoOf, MINUTE, parseTime } from "./schedule.ts"
import type { Zone } from "./schedule.ts"

export type RunSource = AutomationRun["source"]

export interface ActDeps {
  readonly repo: AutomationRepoShape
  readonly routines: RoutinesShape
  readonly host: RoutineHostShape
  readonly tasks: TasksShape
  readonly runs: RunsShape
  readonly projects: ProjectRepoShape
  readonly spawner: ChildProcessSpawner.ChildProcessSpawner["Service"]
  readonly agentEnv: Readonly<Record<string, string | undefined>>
  readonly home: string
  readonly starting: Ref.Ref<ReadonlySet<string>>
  readonly zone: Zone
  readonly targetTask: (project: ProjectId, task: string) => Effect.Effect<Task, Invalid>
}

export const makeRun = (id: string, automation: AutomationId, source: RunSource, status: AutomationRun["status"], at: Timestamp): StoredRun => ({
  id,
  automation_id: automation,
  source,
  status,
  detail: null,
  outcome: null,
  cost_usd: null,
  task_id: null,
  delivery_id: null,
  event: null,
  count: 1,
  batch_id: null,
  due_at: null,
  created_at: at,
  finished_at: null,
  agent_run_id: null,
  batch_key: null,
  payload: null,
})

const howOf = (source: RunSource, ev: string | null): string =>
  source === "schedule"
    ? "on its schedule"
    : source === "webhook"
      ? ev !== null
        ? `from a webhook delivery (${ev})`
        : "from a webhook delivery"
      : ev !== null
        ? `from a test delivery (${ev}) on the board`
        : "by hand, from the board"

const money = (n: number) => `$${n.toFixed(2)}`
const isEffort = (e: string | null): e is Effort => e !== null && Effort.literals.some((x) => x === e)
const why = (e: { readonly _tag: string; readonly reason?: string; readonly detail?: string }): string =>
  e.reason ?? e.detail ?? (e._tag === "ProjectNotFound" ? "the project is gone" : e._tag === "TaskNotFound" ? "the task is gone" : e._tag)
const cantPrecheck = (e: string) => failed(`couldn't run its precheck: ${e}`)

const precheckPlace = Effect.fnUntraced(function* (d: ActDeps, a: StoredAutomation, now: number) {
  if (a.project_id !== null) {
    const p = yield* d.projects.get(a.project_id)
    if (p._tag === "None") return yield* cantPrecheck("the project is gone")
    return { dir: expandTilde(p.value.repo_path, d.home), env: d.agentEnv }
  }
  const assistant = yield* d.host.assistant(a.profile_id).pipe(Effect.mapError((e) => cantPrecheck(e.reason)))
  const dir = yield* d.host.workspace(assistant).pipe(Effect.mapError((e) => cantPrecheck(e.reason)))
  const wrote = yield* d.routines.userLastWrote(assistant.id)
  return { dir, env: wrote === null ? d.agentEnv : { ...d.agentEnv, [SINCE_USER_MESSAGE_ENV]: String(Math.max(0, Math.floor((now - wrote) / MINUTE))) } }
})

const guards = Effect.fnUntraced(function* (d: ActDeps, a: StoredAutomation, source: RunSource, now: number) {
  if (a.project_id === null) {
    const elsewhere = yield* d.host.elsewhere(a.profile_id)
    if (elsewhere !== null) return yield* failed(elsewhere)
  }
  const byHand = source === "manual"
  if (!byHand && a.trigger.kind !== "at" && a.active_hours !== null && !activeContains(a.active_hours, now, d.zone)) {
    return yield* skipped(`Skipped: outside its active hours (${activeText(a.active_hours)})`)
  }
  if (!byHand && a.budget_usd !== null) {
    const spent = yield* d.routines.spentToday(a.id, now)
    if (spent >= a.budget_usd) {
      return yield* skipped(`Skipped: over budget (its runs today cost ${money(spent)}, and its budget is ${money(a.budget_usd)} a day)`)
    }
  }
  if (!byHand) {
    const t = yield* d.routines.stillRunning(a)
    if (t !== null) return yield* skipped(`Skipped: its last run (A-${t.number}) is still going`)
  }
  if (a.precheck === null) return null
  const place = yield* precheckPlace(d, a, now)
  return yield* runPrecheck(d.spawner, place.env, a.precheck, place.dir)
})

const action = Effect.fnUntraced(function* (d: ActDeps, a: StoredAutomation, run: string, vars: Vars, ev: string | null) {
  const how = howOf(vars.source === "schedule" || vars.source === "webhook" || vars.source === "manual" ? vars.source : "manual", ev)
  const actCfg = a.action
  if (a.project_id === null) {
    if (actCfg.kind !== "message_assistant") return yield* failed("a routine can only message the assistant")
    return yield* d.routines.message(a, run, vars, how, actCfg.message, actCfg.mode)
  }
  const found = yield* d.projects.get(a.project_id)
  if (found._tag === "None") return yield* failed("the project is gone")
  if (found.value.archived_at !== null) return yield* failed("the project is archived")
  if (actCfg.kind === "message_assistant") return yield* failed("message_assistant is for a profile's routines")
  if (actCfg.kind === "create_task") {
    const [rendered, titleUntrusted] = render(actCfg.title, vars, "title")
    const [body, bodyUntrusted] = render(actCfg.description, vars, "text")
    const text =
      (titleUntrusted || bodyUntrusted ? untrustedNote(vars, titleUntrusted) : "") +
      (body.trim() !== "" ? `${body.trimEnd()}\n\n` : "") +
      `*Created by the automation "${a.name}" ${how}.*`
    const t = yield* d.tasks
      .create(
        {
          project_id: found.value.id,
          title: rendered || `${a.name} (${formatLocal(d.zone, vars.now)})`,
          description: text,
          status: actCfg.status,
          task_type: actCfg.task_type,
          labels: actCfg.labels ?? [],
          claude_config_id: actCfg.claude_config_id === null ? null : AgentConfigId.make(actCfg.claude_config_id),
          model: actCfg.model,
          effort: isEffort(actCfg.effort) ? actCfg.effort : null,
        },
        { _tag: "Automation", automation_id: a.id },
      )
      .pipe(Effect.mapError((e) => failed(why(e))))
    if (actCfg.start) {
      yield* d.runs
        .send(t.id, { text: "", source: "automation", automation_run_id: run })
        .pipe(Effect.mapError((e) => failed(`created the task, but couldn't start its agent: ${why(e)}`, t.id)))
    }
    return t.id
  }
  const t = yield* d.targetTask(found.value.id, actCfg.task_id).pipe(Effect.mapError((e) => failed(e.reason)))
  const [body, untrusted] = render(actCfg.message, vars, "text")
  yield* d.runs
    .send(t.id, {
      text: `From the automation "${a.name}", ${how}:\n\n${untrusted ? untrustedNote(vars, false) : ""}${body.trim()}`,
      source: "automation",
      automation_run_id: run,
    })
    .pipe(Effect.mapError((e) => failed(why(e), t.id)))
  return t.id
})

const history = Effect.fnUntraced(function* (d: ActDeps, a: StoredAutomation, run: string) {
  const ahead = (yield* d.repo.runs(a.id, 50)).filter((r) => r.id !== run && r.status === "ok")
  let quietRuns = 0
  for (const r of ahead) {
    if (r.outcome === null) continue
    if (r.outcome !== "quiet") break
    quietRuns++
  }
  return { lastRun: ahead[0] === undefined ? null : parseTime(ahead[0].created_at), quietRuns }
})

const takeStart = (starting: Ref.Ref<ReadonlySet<string>>, id: string) =>
  Ref.modify(starting, (all): readonly [boolean, ReadonlySet<string>] => (all.has(id) ? [false, all] : [true, new Set([...all, id])]))

export const act = (d: ActDeps, a: StoredAutomation, run: string, source: RunSource, delivery: Delivery | null, count: number) =>
  Effect.gen(function* () {
    const now = yield* Clock.currentTimeMillis
    const ev = delivery === null ? null : eventLabel(delivery)
    const waits = source !== "manual" && a.action.kind === "message_assistant" && a.action.mode === "fresh"
    const body: Effect.Effect<TaskId, RunStopped> = Effect.gen(function* () {
      const precheck = yield* guards(d, a, source, now)
      const google =
        a.action.kind === "message_assistant" && a.project_id === null && a.action.message.includes("{{google}}") ? yield* d.host.google(a.profile_id) : null
      const template = a.action.kind === "create_task" ? `${a.action.title}\n${a.action.description}` : a.action.message
      const past = namesHistory(template) ? yield* history(d, a, run) : undefined
      return yield* action(d, a, run, { automation: a.name, source, delivery, count, now, zone: d.zone, precheck, google, history: past }, ev)
    })
    const guarded: Effect.Effect<TaskId, RunStopped> = waits
      ? Effect.flatMap(takeStart(d.starting, a.id), (took) =>
          took
            ? Effect.ensuring(
                body,
                Ref.update(d.starting, (all) => new Set([...all].filter((x) => x !== a.id))),
              )
            : Effect.fail(skipped("Skipped: its last run is still starting")),
        )
      : body
    const exit = yield* Effect.exit(guarded)
    const at = Timestamp.make(isoOf(yield* Clock.currentTimeMillis))
    if (Exit.isSuccess(exit)) yield* d.repo.finishRun(run, "ok", exit.value, null, at)
    else {
      const stopped = Option.getOrUndefined(Cause.findErrorOption(exit.cause))
      if (stopped === undefined) {
        yield* Effect.logError(`automation ${a.id}: running it`, exit.cause)
        yield* d.repo.finishRun(run, "failed", null, "it failed: see the server's log", at)
      } else if (stopped.skipped) yield* d.repo.finishRun(run, "skipped", null, stopped.detail, at)
      else {
        yield* Effect.logWarning(`automation ${a.id}: automation "${a.name}" failed: ${stopped.detail}`)
        yield* d.repo.finishRun(run, "failed", stopped.task, stopped.detail, at)
      }
    }
    yield* d.repo.setLastRun(a.id, at)
    yield* d.routines.changed(a)
    return yield* d.repo.getRun(run)
  }).pipe(Effect.annotateLogs({ module: "automations" }))
