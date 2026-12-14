import { Context, DateTime, Effect, Layer, Option } from "effect"
import { SecureRandom } from "effect/crypto"
import { TaskId, Timestamp } from "@huntaway/contracts"
import type { AgentConfigId, AssistantMode, AutomationId, Notice, RunOutcome, Task } from "@huntaway/contracts"
import { Actor } from "../platform/Changes.ts"
import type { Change } from "../platform/Changes.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { agentOf, assistantStart } from "../profiles/assistantStart.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { outcomeOf } from "../runs/finish.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { Runs } from "../runs/Runs.ts"
import { TaskDeletion } from "../runs/TaskDeletion.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { legacyId } from "../threads/model.ts"
import { ThreadReaders } from "../threads/ThreadReaders.ts"
import { Threads } from "../threads/Threads.ts"
import { AutomationRepo } from "./AutomationRepo.ts"
import type { StoredAutomation } from "./AutomationRepo.ts"
import { cut, render, untrustedNote } from "./delivery.ts"
import type { Vars } from "./delivery.ts"
import { failed } from "./precheck.ts"
import { RoutineHost } from "./RoutineHost.ts"
import { DAY, dayStart, dayTimeText, isoOf, parseTime, whenText } from "./schedule.ts"

export const NO_REPLY = "NO_REPLY"
export const KEEP_THREAD_DAYS = 14
const MAX_REPORT_CHARS = 20_000

export const isQuiet = (text: string): boolean => {
  const last = text
    .split("\n")
    .map((l) => l.trim())
    .findLast(Boolean)
  return last === undefined || last.replace(/^[`*_."' ]+|[`*_."' ]+$/g, "") === NO_REPLY
}

const sendError = (e: { readonly _tag: string; readonly detail?: string }) => failed(e.detail ?? (e._tag === "TaskNotFound" ? "the assistant is gone" : e._tag))
const str = (v: unknown, fallback: string) => (typeof v === "string" ? v : fallback)

export type ThreadOutcome = { readonly _tag: "Ok" } | { readonly _tag: "Cancelled" } | { readonly _tag: "Failed"; readonly reason: string }
export interface UnreadReports {
  readonly text: string
  readonly reports: ReadonlyArray<Notice>
}

type RunExited = Extract<Change, { readonly _tag: "RunExited" }>
export type RoutinesShape = Context.Service.Shape<typeof Routines>

export class Routines extends Context.Service<Routines>()("huntaway-server/automations/Routines", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const repo = yield* AutomationRepo
    const host = yield* RoutineHost
    const runs = yield* Runs
    const runRepo = yield* RunRepo
    const tasks = yield* TaskRepo
    const profiles = yield* ProfileRepo
    const agentConfigs = yield* AgentConfigRepo
    const threads = yield* Threads
    const readers = yield* ThreadReaders
    const events = yield* Events
    const deletions = yield* TaskDeletion
    const random = yield* SecureRandom.SecureRandom
    const zone = Option.getOrElse(yield* Effect.serviceOption(DateTime.CurrentTimeZone), DateTime.zoneMakeLocal)

    const agentFor = (config: AgentConfigId | null) =>
      config === null ? Effect.succeed(agentOf(null)) : Effect.map(agentConfigs.get(config), (c) => (Option.isSome(c) ? c.value.agent : null))

    const changed = (a: Pick<StoredAutomation, "id" | "project_id" | "profile_id">) =>
      events.emit({ type: "automations_changed", project_id: a.project_id, profile_id: a.profile_id, automation_id: a.id })

    const newThread = Effect.fnUntraced(function* (assistant: Task, run: string, title: string) {
      const id = TaskId.make(yield* random.uuidV4().pipe(Effect.orDie))
      const at = yield* nowTimestamp
      const profile = Option.getOrNull(yield* profiles.get(assistant.profile_id))
      const config = profile?.assistant_config_id ?? assistant.claude_config_id
      const had = yield* agentFor(assistant.claude_config_id)
      const start = assistantStart({
        profile,
        agent: (yield* agentFor(config)) ?? agentOf(null),
        was: had === null ? null : { agent: had, model: assistant.model, effort: assistant.effort },
      })
      const made = yield* db.tx(
        Effect.gen(function* () {
          yield* tasks.insert(
            id,
            {
              family: "assistant",
              profile_id: assistant.profile_id,
              project_id: null,
              generateTitle: false,
              columns: {
                title,
                description: "",
                status: "todo",
                use_worktree: false,
                task_type: "routine",
                parent_id: assistant.id,
                work_dir: assistant.work_dir,
                permission_mode: assistant.permission_mode,
                title_pinned: true,
                model: start.model,
                effort: start.effort,
                claude_config_id: config,
              },
            },
            at,
          )
          yield* repo.setRunTask(run, id)
          return yield* tasks.get(id)
        }),
      )
      if (made !== null) yield* events.emit({ type: "task", task: made })
      return made
    })

    const dropThread = Effect.fnUntraced(function* (thread: Task, run: string) {
      const gone = yield* db.tx(
        Effect.gen(function* () {
          yield* repo.setRunTask(run, null)
          const t = yield* tasks.get(thread.id)
          if (t === null || t.running) return false
          yield* tasks.delete(thread.id)
          return true
        }),
      )
      if (gone) yield* events.emit({ type: "task_deleted", id: thread.id, project_id: null })
    })

    const message = Effect.fn("Routines.message")(function* (a: StoredAutomation, run: string, vars: Vars, how: string, text: string, mode: AssistantMode) {
      const assistant = yield* host.assistant(a.profile_id).pipe(Effect.mapError((e) => failed(e.reason)))
      const [body, untrusted] = render(text, vars, "text")
      const note = untrusted ? untrustedNote(vars, false) : ""
      if (mode === "thread") {
        yield* repo.setRunTask(run, assistant.id)
        yield* runs
          .send(assistant.id, { text: `From your routine "${a.name}", ${how}:\n\n${note}${body.trim()}`, source: "routine", automation_run_id: run })
          .pipe(
            Effect.mapError(sendError),
            Effect.tapError(() => repo.setRunTask(run, null)),
          )
        return assistant.id
      }
      const when = whenText(zone, vars.now)
      const thread = yield* newThread(assistant, run, `${a.name} · ${when}`)
      if (thread === null) return yield* failed("the routine's thread couldn't be made")
      const msg =
        `This is a run of your routine "${a.name}", ${how} (${when}), in a thread of its own (A-${thread.number}).\n\n${note}${body.trim()}\n\n` +
        "When you're done, reply with a short report for the user: it's posted to your main thread. If there's nothing " +
        `new or worth telling them, reply with just ${NO_REPLY}, and nothing is posted.`
      yield* runs.send(thread.id, { text: msg, source: "routine" }).pipe(
        Effect.mapError(sendError),
        Effect.tapError(() => dropThread(thread, run)),
      )
      return thread.id
    })

    const finished = Effect.fn("Routines.finished")(function* (thread: Task, outcome: ThreadOutcome, attention: string | null) {
      const assistant = thread.parent_id
      if (assistant === null) return
      const run = yield* repo.runOfTask(thread.id)
      const automation = run === null ? null : yield* repo.get(run.automation_id)
      const name = automation?.name ?? thread.title.split(" · ")[0] ?? thread.title
      let kind: RunOutcome
      let text: string | null
      if (outcome._tag === "Cancelled") [kind, text] = ["stopped", null]
      else if (outcome._tag === "Failed") [kind, text] = ["failed", outcome.reason.split("\n")[0] ?? ""]
      else if (attention !== null) [kind, text] = ["asked", attention]
      else {
        const said = (yield* readers.saidSinceAsked(thread.id)) ?? ""
        ;[kind, text] = isQuiet(said) ? ["quiet", null] : ["reported", cut(said.trim(), MAX_REPORT_CHARS)]
      }
      if (text !== null) {
        const said = kind
        yield* threads
          .report(assistant, kind === "failed" ? "error" : "info", text, {
            automation_id: automation?.id ?? null,
            automation: name,
            task_id: thread.id,
            key: thread.key,
            outcome: kind,
            text,
          })
          .pipe(
            Effect.flatMap((n) =>
              said === "reported" || said === "failed" || said === "asked"
                ? events.emit({ type: "routine_report", id: legacyId(n), task_id: thread.id, automation: name, outcome: said, text })
                : Effect.void,
            ),
            Effect.catchTag("TaskNotFound", () => Effect.logWarning(`task=${thread.id} posting a routine's report: the assistant is gone`)),
          )
      }
      if (run !== null) {
        yield* repo.setOutcome(run.id, kind, ((yield* tasks.get(thread.id)) ?? thread).cost_usd)
        if (automation !== null) yield* changed(automation)
      }
    })

    const runEnded = Effect.fn("Routines.runEnded")(function* (change: RunExited) {
      const found = yield* runRepo.get(change.run)
      if (Option.isNone(found) || found.value.kind === "compact") return
      const run = found.value
      for (const id of yield* repo.agentRunEnded(run.id)) {
        const a = yield* repo.get(id)
        if (a !== null) yield* changed(a)
      }
      const thread = yield* tasks.get(run.task_id)
      if (thread === null || thread.kind !== "task" || thread.task_type !== "routine" || (yield* runRepo.laterThan(run))) return
      yield* finished(thread, outcomeOf(run, change.exit, change.errorTail), run.attention)
    })

    const unreadReports = Effect.fn("Routines.unreadReports")(function* (assistant: TaskId) {
      const reports = yield* readers.unreadReports(assistant)
      if (reports.length === 0) return null
      let text = "Since your last turn, your routines posted these in this thread (the user has seen them):\n"
      for (const m of reports) {
        const d = m.metadata ?? {}
        const t = parseTime(m.created_at)
        const what = d["outcome"] === "failed" ? "failed" : d["outcome"] === "asked" ? "is waiting for the user" : "reported"
        text += `\n### "${str(d["automation"], "A routine")}" ${what} (${str(d["key"], "")}, ${t === null ? "" : dayTimeText(zone, t)})\n\n${str(d["text"], m.text).trim()}\n`
      }
      return { text: `${text}\n---\n\n`, reports } satisfies UnreadReports
    })

    return {
      message,
      finished,
      runEnded,
      unreadReports,
      markRead: Effect.fn("Routines.markRead")(function* (assistant: TaskId, reports: ReadonlyArray<Notice>) {
        for (const m of reports) yield* threads.updateItem(assistant, m.id, { metadata: { ...m.metadata, read: true } }).pipe(Effect.ignore)
      }),
      spentToday: (automation: AutomationId, now: number) => repo.spent(automation, Timestamp.make(isoOf(dayStart(zone, now)))),
      stillRunning: Effect.fn("Routines.stillRunning")(function* (a: StoredAutomation) {
        if (!(a.action.kind === "message_assistant" && a.action.mode === "fresh")) return null
        const id = yield* repo.stillRunning(a.id)
        return id === null ? null : yield* tasks.get(id)
      }),
      pruneThreads: Effect.fn("Routines.pruneThreads")(function* (now: number) {
        for (const id of yield* repo.oldRoutineThreads(Timestamp.make(isoOf(now - KEEP_THREAD_DAYS * DAY)))) {
          yield* deletions
            .delete(id, { deleteBranch: false }, Actor.board)
            .pipe(Effect.catch((e) => Effect.logWarning(`task=${id} pruning an old routine thread: ${e._tag === "Conflict" ? e.detail : e._tag}`)))
        }
      }),
      userLastWrote: (assistant: TaskId) => Effect.map(readers.userLastWrote(assistant), (at) => (at === null ? null : parseTime(at))),
      changed,
      zone,
    }
  }),
}) {
  static readonly layer = Layer.effect(Routines, Routines.make)
}
