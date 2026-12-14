import { Cause, Clock, Context, Effect, Exit, Fiber, FiberMap, FileSystem, Layer, Option, Ref, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { DocumentLabel, RunId, threadKindOf } from "@huntaway/contracts"
import type { NewTask, ProjectId, Task, TaskId, Timestamp } from "@huntaway/contracts"
import { AgentTools } from "../agents/AgentTools.ts"
import { styleNamed, styleOf } from "../agents/agentTools/outputStyles.ts"
import { ContextMeter } from "../agents/ContextMeter.ts"
import { planRest, startInstructions } from "../agents/prompts/start.ts"
import { worthAsking } from "../agents/titles/text.ts"
import { Titles } from "../agents/Titles.ts"
import { Checkpoints } from "../git/Checkpoints.ts"
import { Actor, Changes } from "../platform/Changes.ts"
import { nowTimestamp, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { Usage } from "../profiles/Usage.ts"
import { isResetDue } from "../profiles/usage/limits.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { deriveColumns } from "../tasks/decide.ts"
import type { TaskColumns } from "../tasks/decide.ts"
import { Dependencies, isMerged } from "../tasks/Dependencies.ts"
import { activeMerge, mergeLane, stackWaits } from "../tasks/lanes.ts"
import { leadOf, setWaitsFor } from "../tasks/sets.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import type { WriteNo } from "../threads/model.ts"
import { Threads } from "../threads/Threads.ts"
import { AgentRequests } from "./AgentRequests.ts"
import { BackgroundWork } from "./BackgroundWork.ts"
import { LaunchFacts } from "./LaunchFacts.ts"
import { combine, decideSend, isCompact, newCommand, outputStyleCommand, rowOf, takenAtStart } from "./queue.ts"
import type { Outgoing, Refusal, Take } from "./queue.ts"
import type { Run, RunKind } from "./Run.ts"
import { formatSupport, RunDir } from "./RunDir.ts"
import { RunFollower } from "./RunFollower.ts"
import { BackgroundRefused, RunInput } from "./RunInput.ts"
import { RunRepo } from "./RunRepo.ts"
import { Shim } from "./Shim.ts"

export class SendRefused extends Schema.TaggedError<SendRefused, { readonly brand: unique symbol }>()("SendRefused", {
  reason: Schema.Literals(["archived", "merge_queued", "no_agents", "already_running", "no_conversation", "nothing_queued", "agent_running"]),
  detail: Schema.String,
}) {}

export class WaitRefused extends Schema.TaggedError<WaitRefused, { readonly brand: unique symbol }>()("WaitRefused", {
  reason: Schema.String,
  invalid: Schema.Boolean,
}) {}

const refused = (r: Refusal): SendRefused => {
  if (r._tag === "Archived")
    return new SendRefused({ reason: "archived", detail: `the project "${r.project}" is archived; unarchive it in the board's settings to run its agents` })
  if (r._tag === "MergeQueued")
    return new SendRefused({
      reason: "merge_queued",
      detail: `this task is queued to merge after "${r.after}"; move it out of Ready for merge to talk to its agent now`,
    })
  if (r._tag === "NoAgents") return new SendRefused({ reason: "no_agents", detail: "This host doesn't run agents (it was started with --no-agents)" })
  if (r._tag === "AlreadyRunning") return new SendRefused({ reason: "already_running", detail: "an agent is already running on this thread" })
  return new SendRefused({ reason: "no_conversation", detail: "There's no conversation to compact yet" })
}

const actorOf = (message: Outgoing | null): Actor => (message?.source === "user" ? Actor.user : Actor.board)

export class Runs extends Context.Service<Runs>()("huntaway-server/runs/Runs", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const tasks = yield* TaskRepo
    const projects = yield* ProjectRepo
    const runs = yield* RunRepo
    const dir = yield* RunDir
    const shim = yield* Shim
    const input = yield* RunInput
    const follower = yield* RunFollower
    const threads = yield* Threads
    const events = yield* Events
    const changes = yield* Changes
    const locks = yield* KeyedLock
    const random = yield* SecureRandom.SecureRandom
    const config = yield* ServerConfig
    const facts = yield* LaunchFacts
    const requests = yield* AgentRequests
    const dependencies = yield* Dependencies
    const background = yield* BackgroundWork
    const meter = yield* ContextMeter
    const agentTools = yield* AgentTools
    const titles = yield* Titles
    const usage = yield* Usage
    const profileRepo = yield* ProfileRepo
    const configRepo = yield* AgentConfigRepo
    const fs = yield* FileSystem.FileSystem
    const checkpoints = yield* Checkpoints
    const telemetry = yield* Telemetry
    const launches = yield* FiberMap.make<TaskId>()
    const writesDocuments = yield* Ref.make<ReadonlySet<RunId>>(new Set())

    const load = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* tasks.get(id)
      return task === null ? yield* new TaskNotFound({ id }) : task
    })
    const uuid = random.uuidV4()

    const write = Effect.fnUntraced(function* (before: Task, columns: TaskColumns, at: Timestamp) {
      yield* tasks.write(before.id, deriveColumns(before, columns, at), at)
      const after = yield* load(before.id)
      yield* events.emit({ type: "task", task: after })
      return after
    })
    const publish = Effect.fnUntraced(function* (id: TaskId) {
      const after = yield* load(id)
      yield* events.emit({ type: "task", task: after })
      return after
    })
    const liveRun = Effect.fnUntraced(function* (task: TaskId) {
      const latest = yield* runs.latest(task)
      return Option.isSome(latest) && latest.value.isLive ? latest.value : null
    })
    const withLock = <A, E>(id: TaskId, effect: Effect.Effect<A, E>) => locks.withLock(["task", id])(effect)

    const giveUp = Effect.fnUntraced(function* (run: Run, error: string | undefined) {
      yield* background.keepKilled(run.id)
      yield* shim.reap(run.id)
      yield* changes.offer({ _tag: "RunExited", run: run.id, task: run.task_id, exit: { code: null, signal: null, error }, errorTail: "" })
    })

    const launchEnded = Effect.fnUntraced(function* (run: Run, exit: Exit.Exit<unknown, unknown>) {
      if (Exit.isSuccess(exit)) return
      const error = Cause.hasInterruptsOnly(exit.cause) ? "it was stopped while it was being prepared" : Cause.pretty(exit.cause).split("\n")[0]
      if (!Cause.hasInterruptsOnly(exit.cause)) yield* Effect.logError(`task=${run.task_id} run=${run.id} launching the agent failed`, exit.cause)
      yield* giveUp(run, error)
    })

    const launch = (run: Run, text: string) =>
      Effect.gen(function* () {
        const prepared = yield* facts.launch(run, text)
        if (prepared.writesDocuments) yield* Ref.update(writesDocuments, (all) => new Set([...all, run.id]))
        yield* dir.prepare(run.id, prepared.spec)
        const row = yield* runs.get(run.id)
        if (Option.isNone(row) || row.value.stop !== "none") return yield* Effect.interrupt
        yield* Effect.uninterruptible(shim.spawn(run.id, prepared.spec))
        yield* runs.setPhase(run.id, "running")
        if (prepared.runStart !== undefined) {
          const { runtime, model, effort, permission_mode, resume } = prepared.runStart
          yield* telemetry.taskEvent(run.task_id, {
            event: "run_start",
            run_id: run.id,
            kind: run.kind,
            runtime,
            model,
            effort,
            attrs: { permission_mode, resume },
          })
        }
        yield* checkpoints.rewound(run.task_id, prepared.rewind ?? null)
        if (prepared.started !== undefined) yield* prepared.started
        yield* input.writeSteers(run.task_id)
        const started = yield* runs.get(run.id)
        return yield* Option.isSome(started) ? follower.follow(started.value) : Effect.void
      }).pipe(
        Effect.onExit((exit) => launchEnded(run, exit)),
        Effect.ignore,
        Effect.annotateLogs({ module: "runs", run: run.id }),
      )

    const record = Effect.fnUntraced(function* (task: Task, kind: RunKind, combined: ReturnType<typeof combine>, message: Outgoing | null) {
      if (combined.text.trim() !== "") {
        return yield* threads.userMessage(task.id, combined.text, {
          ...(message?.auto === true ? { auto: true } : {}),
          ...(message?.review_round === undefined ? {} : { review_round: message.review_round }),
          ...(combined.fromAgent
            ? { from_agent: true }
            : combined.userText !== null && combined.userText !== combined.text
              ? { user_text: combined.userText }
              : {}),
          ...(combined.routine ? { routine: true } : {}),
        })
      }
      if (task.session_id === null && task.kind === "task" && kind !== "compact") {
        const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
        return yield* threads.userMessage(task.id, startInstructions(threadKindOf(task), project, null), {
          auto: true,
          start: true,
          ...(combined.routine ? { routine: true } : {}),
        })
      }
      return null
    })

    const register = Effect.fnUntraced(function* (
      id: TaskId,
      message: Outgoing | null,
      kind: RunKind,
      take: Take,
      explain?: (task: Task) => Effect.Effect<WriteNo | null, TaskNotFound>,
    ) {
      const runId = RunId.make(yield* uuid)
      const at = yield* nowTimestamp
      return yield* db.tx(
        Effect.gen(function* () {
          const before = yield* load(id)
          if (yield* runs.hasActive(id)) return yield* refused({ _tag: "AlreadyRunning" })
          const queued = take === "No" ? [] : yield* tasks.takeQueued(id)
          const n = takenAtStart(queued, take)
          const taken = queued.slice(0, n)
          for (const row of queued.slice(n)) yield* tasks.enqueue(id, row, at)
          if (take === "Only" && taken.every((q) => q.text.trim() === "")) {
            return yield* new SendRefused({ reason: "nothing_queued", detail: "nothing is queued to send" })
          }
          const combined = combine([...taken, ...(message === null ? [] : [rowOf(message)])])
          const run = yield* runs.insert({ id: runId, task_id: id, kind, hops: combined.hops, created_at: at })
          yield* runs.chargeAutomationRuns(run.id, combined.automationRuns)
          const writeNo = explain === undefined ? yield* record(before, kind, combined, message) : yield* explain(before)
          if (writeNo !== null) yield* runs.update(run.id, { write_no: writeNo })
          const compact = kind === "compact"
          const columns: TaskColumns = {
            running: true,
            steerable: !compact,
            ...(before.running ? {} : { run_started_at: at }),
            ...(compact
              ? before.settled_at != null
                ? { settled_at: before.settled_at }
                : {}
              : {
                  attention_reason: null,
                  waiting: false,
                  limit_reset_at: null,
                  ...(before.kind === "task" ? { status: before.merging ? ("ready_for_merge" as const) : ("in_progress" as const) } : {}),
                }),
          }
          return { run, text: combined.text, before, after: yield* write(before, columns, at) }
        }),
      )
    })

    const start = Effect.fnUntraced(function* (
      id: TaskId,
      message: Outgoing | null,
      kind: RunKind,
      take: Take,
      explain?: (task: Task) => Effect.Effect<WriteNo | null, TaskNotFound>,
    ) {
      const done = yield* register(id, message, kind, take, explain)
      yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: actorOf(message) })
      yield* FiberMap.run(launches, id, launch(done.run, done.text))
      if (kind === "prompt" && done.after.kind === "task") yield* changes.offer({ _tag: "PromptStarted", task: id, run: done.run.id })
      return done.after
    })

    const planLabel = Effect.fnUntraced(function* (task: Task, at: Timestamp) {
      if (task.labels.includes("plan")) return task
      return yield* write(task, { labels: DocumentLabel.literals.filter((l) => l === "plan" || task.labels.includes(l)) }, at)
    })

    const unmetOf = Effect.fnUntraced(function* (task: Task) {
      return task.depends_on.length === 0 ? [] : (yield* tasks.getMany(task.depends_on)).filter((t) => !isMerged(t)).map((t) => t.key)
    })

    const activeMergeOf = Effect.fnUntraced(function* (task: Task) {
      if (!task.merging || task.merge_approval === "pending" || task.project_id === null) return null
      const rows = yield* tasks.projectTasks(task.project_id)
      const other = activeMerge(rows, mergeLane(rows, task), yield* tasks.finishedLast(task.project_id))
      return other !== null && other.id !== task.id ? { title: other.title } : null
    })

    const outOfStackWait = Effect.fnUntraced(function* (task: Task, live: boolean) {
      if (!task.merging || task.status !== "ready_for_merge" || task.running || live || task.merge_approval === "pending" || task.project_id === null)
        return task
      const stacked = stackWaits(yield* tasks.projectTasks(task.project_id), task)
      if (!stacked && setWaitsFor(yield* tasks.inSet(leadOf(task)), task).length === 0) return task
      const at = yield* nowTimestamp
      const after = yield* db.tx(
        Effect.gen(function* () {
          yield* threads
            .notice(
              task.id,
              "info",
              `Out of Ready for merge while its agent works: it goes back to waiting for ${stacked ? "the task it lands after" : "the rest of its set"} when it's done`,
            )
            .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
          return yield* write(task, { status: "in_progress", merging: false, remerge: true }, at)
        }),
      )
      yield* changes.offer({ _tag: "TaskChanged", before: task, after, cause: Actor.board })
      return after
    })

    const waitForLimit = Effect.fnUntraced(function* (task: Task, configName: string, until: Timestamp, message: Outgoing | null, at: Timestamp) {
      const done = yield* db.tx(
        Effect.gen(function* () {
          if (message !== null) yield* tasks.enqueue(task.id, rowOf(message), at)
          if (!(task.waiting && task.limit_reset_at === until)) {
            yield* threads.notice(task.id, "info", `Waiting for ${configName}'s usage limit to reset`, `It resets at ${until}`)
          }
          const idle = task.running && !(yield* runs.hasActive(task.id))
          return yield* write(
            task,
            { waiting: true, limit_reset_at: until, status: "in_progress", attention_reason: null, ...(idle ? { running: false } : {}) },
            at,
          )
        }),
      )
      yield* changes.offer({ _tag: "TaskChanged", before: task, after: done, cause: actorOf(message) })
      return done
    })

    const usageGate = Effect.fnUntraced(function* (task: Task, message: Outgoing | null, at: Timestamp) {
      const own = yield* facts.config(task)
      const name = own?.name ?? "its config"
      if (task.limit_reset_at !== null && task.waiting && !isResetDue(task.limit_reset_at, Date.parse(at))) {
        return yield* waitForLimit(task, name, task.limit_reset_at, message, at)
      }
      const profile = Option.getOrNull(yield* profileRepo.get(task.profile_id))
      if (profile === null || own === null || (!profile.limit_wait && !profile.limit_switch)) return null
      const until = yield* usage.outUntil(own.id)
      if (until === null) return null
      if (profile.limit_switch && task.session_id === null) {
        const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
        for (const other of yield* tasks.configs(task.profile_id, project)) {
          if (other === own.id) continue
          const row = Option.getOrNull(yield* configRepo.get(other))
          if (row === null || row.agent !== own.agent || (yield* usage.outUntil(other)) !== null) continue
          yield* db.tx(
            Effect.gen(function* () {
              yield* write(task, { claude_config_id: other }, at)
              yield* threads.notice(task.id, "info", `Starting on ${row.name} instead: ${own.name} is out of usage`, `${own.name} resets at ${until}`)
            }),
          )
          return null
        }
      }
      return profile.limit_wait ? yield* waitForLimit(task, own.name, until, message, at) : null
    })

    const sendLocked = Effect.fnUntraced(function* (id: TaskId, message: Outgoing | null) {
      const live = yield* liveRun(id)
      const task = yield* outOfStackWait(yield* load(id), live !== null)
      const project = task.project_id === null ? null : yield* tasks.project(task.project_id)
      const text = message?.text.trim() ?? ""
      const plan = task.kind === "task" && message !== null && !message.review && planRest(text) !== null
      const decision = decideSend({
        task,
        message,
        plan,
        project: project === null ? null : { name: project.name, archived: project.archived },
        activeMerge: yield* activeMergeOf(task),
        live:
          live === null
            ? null
            : {
                kind: live.kind,
                phase: live.phase,
                acceptsInput: yield* dir.acceptsInput(live.id),
                betweenTurns: live.between_turns,
                writesDocuments: (yield* Ref.get(writesDocuments)).has(live.id),
              },
        agents: !config.noAgents,
        unmet: yield* unmetOf(task),
        heldBy: task.lead_id != null && live === null ? ((yield* tasks.heldBy(task.id))?.key ?? null) : null,
      })
      const at = yield* nowTimestamp
      const labelled = (t: Task) => (plan ? planLabel(t, at) : Effect.succeed(t))
      if (decision._tag === "Refuse") return yield* refused(decision.refusal)
      if (decision._tag === "Nothing") return task
      if (decision._tag === "Steer") {
        if (message === null || live === null) return task
        const steerId = yield* uuid
        yield* db.tx(
          Effect.gen(function* () {
            yield* tasks.addSteer(
              id,
              { id: steerId, run_id: live.id, text, source: message.source, automation_run_id: message.automation_run_id ?? null, hops: message.hops ?? 0 },
              at,
            )
            yield* labelled(task)
            if (task.settled_at != null) yield* tasks.write(id, { settled_at: null }, at)
          }),
        )
        yield* input.writeSteers(id)
        return yield* publish(id)
      }
      if (decision._tag === "Queue" || decision._tag === "HoldForLead") {
        if (message === null) return task
        return yield* db.tx(
          Effect.gen(function* () {
            const first = decision._tag === "HoldForLead" && (yield* tasks.queued(id)).length === 0
            yield* tasks.enqueue(id, rowOf(message), at)
            yield* labelled(task)
            if (decision._tag === "Queue" && task.settled_at != null) yield* tasks.write(id, { settled_at: null }, at)
            if (first) {
              yield* threads
                .notice(id, "info", `Queued until ${decision.lead}'s run ends: its lead is working in this task's worktree`)
                .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
            }
            return yield* publish(id)
          }),
        )
      }
      if (decision._tag === "WaitForDependencies") {
        const done = yield* db.tx(
          Effect.gen(function* () {
            if (message !== null) yield* tasks.enqueue(id, rowOf(message), at)
            else if ((yield* tasks.queued(id)).every((q) => q.text.trim() === "")) {
              return yield* new SendRefused({ reason: "nothing_queued", detail: "nothing is queued to send" })
            }
            const before = yield* labelled(task)
            if (!task.waiting) {
              const list = decision.unmet
              yield* threads
                .notice(id, "info", `Queued until ${list.join(", ")} ${list.length === 1 ? "is" : "are"} merged`)
                .pipe(Effect.catchTag("TaskNotFound", () => Effect.void))
            }
            const idle = task.running && !(yield* runs.hasActive(id))
            const after = yield* write(before, { waiting: true, status: "in_progress", attention_reason: null, ...(idle ? { running: false } : {}) }, at)
            return { before: task, after }
          }),
        )
        yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: actorOf(message) })
        return done.after
      }
      if (decision.kind === "prompt" && task.kind === "task" && !task.merging) {
        const held = yield* usageGate(task, message, at)
        if (held !== null) return held
      }
      if (plan) {
        yield* db.tx(labelled(task))
        yield* fs.makeDirectory(facts.documentsOf(id), { recursive: true }).pipe(Effect.ignore)
      }
      return yield* start(id, message, decision.kind, decision.take)
    })

    const newSessionLocked = Effect.fnUntraced(function* (id: TaskId) {
      const task = yield* load(id)
      if ((yield* liveRun(id)) !== null) {
        return yield* new SendRefused({ reason: "agent_running", detail: "The agent is running: stop it before starting a new conversation" })
      }
      const picked = yield* facts.threadStart(task)
      if (task.session_id === null && picked === undefined) return task
      const at = yield* nowTimestamp
      const done = yield* db.tx(
        Effect.gen(function* () {
          const after = yield* write(task, { session_id: null, rewind: null, context: null, ...picked }, at)
          yield* threads.notice(id, "info", "The next message starts a new conversation with the agent")
          yield* meter.clear(id)
          return after
        }),
      )
      yield* changes.offer({ _tag: "TaskChanged", before: task, after: done, cause: Actor.user })
      return done
    })

    const outputStyleLocked = Effect.fnUntraced(function* (id: TaskId, name: string) {
      const task = yield* load(id)
      const cfg = yield* facts.config(task)
      if (cfg !== null && cfg.agent !== "claude") {
        yield* threads.notice(id, "warning", "Output styles are Claude Code's", `${cfg.name} isn't a Claude Code config, so /output-style does nothing here`)
        return task
      }
      const listing = yield* agentTools.taskSkills(id)
      const styles = listing.output_styles ?? []
      const names = styles.map((s) => s.name).join(", ")
      const reported = listing.output_style !== undefined && listing.output_style !== null
      if (name === "") {
        const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
        const profile = Option.getOrNull(yield* profileRepo.get(task.profile_id))
        const given = styleOf(task, project, profile)
        const now = given?.style ?? listing.output_style ?? null
        const from = given === null || given.from === "task" ? "" : ` (the ${given.from}'s)`
        yield* threads.notice(
          id,
          "info",
          now === null ? "Output style: as Claude Code's settings say" : `Output style: ${now}${from}`,
          `The styles: ${names}. /output-style <name> picks one for this task.`,
        )
        return task
      }
      const picked = styleNamed(styles, name) ?? (reported ? null : name)
      if (picked === null) {
        yield* threads.notice(id, "warning", `No output style is called ${name}`, `The styles: ${names}`)
        return task
      }
      const at = yield* nowTimestamp
      const done = yield* db.tx(
        Effect.gen(function* () {
          const after = yield* write(task, { output_style: picked }, at)
          yield* threads.notice(id, "info", `Output style: ${picked}`, "The agent's replies are in this style from its next turn")
          return after
        }),
      )
      yield* changes.offer({ _tag: "TaskChanged", before: task, after: done, cause: Actor.user })
      const run = yield* liveRun(id)
      if (run !== null && run.kind !== "compact") {
        const line = yield* toJson({
          type: "control_request",
          request_id: `output-style-${yield* uuid}`,
          request: { subtype: "apply_flag_settings", settings: { outputStyle: picked } },
        })
        yield* dir.appendInput(run.id, line).pipe(Effect.catch((e) => Effect.logWarning(`run=${run.id} telling it its output style: ${e.reason}`)))
      }
      return done
    })

    const send = Effect.fn("Runs.send")(function* (id: TaskId, given: Outgoing) {
      let message = given
      const style = message.source === "user" ? outputStyleCommand(message.text) : null
      if (style !== null) {
        const styled = yield* withLock(id, outputStyleLocked(id, style.name))
        if (style.rest === "") return styled
        message = { ...message, text: style.rest }
      }
      const rest = message.source === "user" ? newCommand(message.text) : null
      if (rest !== null) {
        const renewed = yield* withLock(id, newSessionLocked(id))
        return rest === "" ? renewed : yield* withLock(id, sendLocked(id, { ...message, text: rest }))
      }
      const sent = yield* withLock(id, sendLocked(id, message))
      if (message.source === "user" && message.auto !== true && !isCompact(message.text) && worthAsking(message.text)) yield* titles.refreshLater(id)
      return sent
    })

    const stopLocked = Effect.fnUntraced(function* (id: TaskId, kill: boolean) {
      const run = yield* liveRun(id)
      if (run === null) return false
      if (yield* FiberMap.has(launches, id)) {
        yield* runs.update(run.id, { stop: "requested", stop_id: `stop-${yield* uuid}` })
        yield* FiberMap.remove(launches, id)
        return true
      }
      yield* input.stop(run, kill)
      return true
    })

    const sendQueued = Effect.fn("Runs.sendQueued")(function* (id: TaskId) {
      return yield* withLock(id, sendLocked(id, null))
    })

    const adopt = Effect.fnUntraced(function* (run: Run) {
      const startedOnDisk = yield* dir.started(run.id)
      if (startedOnDisk && formatSupport(yield* dir.header(run.id)) === "newer") {
        yield* giveUp(run, "This run was started by a newer huntaway; update this host to follow it")
        return
      }
      if (!startedOnDisk) {
        yield* giveUp(run, "Interrupted by a server restart before the agent started")
        return
      }
      if (run.phase === "preparing") yield* runs.setPhase(run.id, "running")
      yield* Effect.logInfo(`run=${run.id} resuming at offset ${run.out_offset}`)
      const now = yield* runs.get(run.id)
      if (Option.isNone(now)) return
      yield* requests.resume(now.value)
      yield* follower.follow(now.value)
      const steerable = run.kind !== "compact" && (yield* dir.acceptsInput(run.id))
      const task = yield* tasks.get(run.task_id)
      if (task !== null && task.steerable !== steerable) yield* db.tx(write(task, { steerable }, yield* nowTimestamp))
      yield* input.rearm(now.value)
    })

    const idleRunning = Effect.fnUntraced(function* (id: TaskId) {
      if ((yield* tasks.queued(id)).some((q) => q.text.trim() !== "")) {
        const sent = yield* Effect.exit(sendQueued(id))
        if (Exit.isSuccess(sent) && (sent.value.running || sent.value.waiting)) return
      }
      const done = yield* withLock(
        id,
        db.tx(
          Effect.gen(function* () {
            const before = yield* load(id)
            if (!before.running || (yield* runs.hasActive(id))) return null
            yield* threads.notice(id, "warning", "Run interrupted by server restart")
            const after = yield* write(
              before,
              {
                running: false,
                ...(before.kind === "task" ? { status: "needs_attention" as const, attention_reason: "Interrupted by server restart" } : {}),
              },
              yield* nowTimestamp,
            )
            return { before, after }
          }),
        ),
      )
      if (done !== null) yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: Actor.board })
    })

    const startWaiting = Effect.fn("Runs.startWaiting")(function* (id: TaskId) {
      const before = yield* withLock(
        id,
        db.tx(
          Effect.gen(function* () {
            if (yield* runs.hasActive(id)) return null
            const task = yield* load(id).pipe(Effect.orElseSucceed(() => null))
            if (task === null || !task.waiting) return null
            yield* write(task, { waiting: false, limit_reset_at: null }, yield* nowTimestamp)
            const why =
              task.limit_reset_at !== null
                ? "Its usage limit has reset, so its agent is carrying on"
                : task.depends_on.length === 0
                  ? "Its agent is starting"
                  : "Nothing it depends on is left to merge, so its agent is starting"
            yield* threads.notice(id, "info", why)
            return task
          }),
        ),
      ).pipe(Effect.catchTag("TaskNotFound", () => Effect.succeed(null)))
      if (before === null) return
      const queued = (yield* tasks.queued(id)).some((q) => q.text.trim() !== "")
      const text = queued
        ? null
        : before.session_id === null
          ? ""
          : before.limit_reset_at !== null
            ? "The usage limit you ran into has reset, so carry on where you left off."
            : "The tasks this one was waiting for are merged (or no longer needed), so carry on with it."
      const sent = yield* Effect.exit(text === null ? sendQueued(id) : send(id, { text, source: "board", auto: true }))
      if (Exit.isSuccess(sent)) return
      const archived = Cause.findErrorOption(sent.cause).pipe(Option.exists((e) => e._tag === "SendRefused" && e.reason === "archived"))
      const done = yield* withLock(
        id,
        db.tx(
          Effect.gen(function* () {
            const task = yield* load(id)
            if (archived) {
              yield* threads.notice(id, "info", "Its project was archived, so it waits until the project is unarchived")
              return { before: task, after: yield* write(task, { waiting: true, limit_reset_at: before.limit_reset_at }, yield* nowTimestamp) }
            }
            const reason = `Couldn't start the agent: ${Cause.pretty(sent.cause).split("\n")[0] ?? ""}`
            yield* threads.notice(id, "error", reason)
            return { before: task, after: yield* write(task, { status: "needs_attention", attention_reason: reason }, yield* nowTimestamp) }
          }),
        ),
      ).pipe(Effect.orDie)
      yield* changes.offer({ _tag: "TaskChanged", before: done.before, after: done.after, cause: Actor.board })
    })

    return {
      send,
      sendQueued,
      stop: Effect.fn("Runs.stop")(function* (id: TaskId) {
        return { stopped: yield* withLock(id, stopLocked(id, false)) }
      }),
      abort: Effect.fn("Runs.abort")(function* (id: TaskId) {
        yield* withLock(
          id,
          Effect.gen(function* () {
            yield* db.tx(Effect.andThen(tasks.takeQueued(id), tasks.takeSteers(id)))
            yield* stopLocked(id, true)
          }),
        )
      }),
      dropQueued: Effect.fn("Runs.dropQueued")(function* (id: TaskId) {
        return yield* withLock(
          id,
          db.tx(
            Effect.gen(function* () {
              const before = yield* load(id)
              if ((yield* tasks.takeQueued(id)).length > 0) yield* publish(id)
              return before
            }),
          ),
        )
      }),
      isRunning: (id: TaskId) => runs.hasActive(id),
      created: Effect.fn("Runs.created")(function* (task: Task, fields: NewTask) {
        const starting = fields.start === true ? "" : typeof fields.start === "string" ? fields.start : null
        if ((fields.title ?? "").trim() === "" && (fields.description ?? "").trim() !== "") {
          const then =
            starting === null
              ? undefined
              : Effect.gen(function* () {
                  if (yield* runs.hasActive(task.id)) return
                  const sent = yield* Effect.exit(send(task.id, { text: starting, source: "user" }))
                  if (Exit.isFailure(sent))
                    yield* threads.notice(task.id, "error", "Failed to start agent", Cause.pretty(sent.cause).split("\n")[0]).pipe(Effect.ignore)
                })
          yield* titles.generateLater(task.id, then)
          return task
        }
        return starting === null ? task : yield* send(task.id, { text: starting, source: "user" })
      }),
      stopBackground: Effect.fn("Runs.stopBackground")(function* (id: TaskId, shell: string | null) {
        const run = yield* liveRun(id)
        if (run === null) return yield* new BackgroundRefused({ reason: "the task's agent isn't running" })
        return yield* input.stopBackground(run, shell)
      }),
      waitForReset: Effect.fn("Runs.waitForReset")(function* (id: TaskId) {
        return yield* withLock(
          id,
          Effect.gen(function* () {
            const task = yield* load(id)
            if (task.kind !== "task") return yield* new WaitRefused({ reason: "only tasks can wait for a usage limit to reset", invalid: true })
            if (task.merging) {
              return yield* new WaitRefused({
                reason:
                  "a merge can't wait for a usage limit to reset, as it would give up its place in the merge queue; message its agent once the limit has reset",
                invalid: false,
              })
            }
            const at = yield* nowTimestamp
            const until = task.limit_reset_at
            if (until === null || isResetDue(until, Date.parse(at))) {
              return yield* new WaitRefused({ reason: "its agent isn't out of usage (or the limit has reset already)", invalid: false })
            }
            if (yield* runs.hasActive(id)) return yield* new WaitRefused({ reason: "its agent is running", invalid: false })
            const own = yield* facts.config(task)
            return yield* waitForLimit(task, own?.name ?? "its config", until, null, at)
          }),
        )
      }),
      launched: (id: TaskId) =>
        FiberMap.get(launches, id).pipe(
          Effect.flatMap((found) => (Option.isSome(found) ? Fiber.await(found.value) : Effect.void)),
          Effect.asVoid,
        ),
      newSession: Effect.fn("Runs.newSession")(function* (id: TaskId) {
        return yield* withLock(id, newSessionLocked(id))
      }),
      compact: Effect.fn("Runs.compact")(function* (id: TaskId, why: string) {
        return yield* withLock(
          id,
          Effect.gen(function* () {
            const task = yield* load(id)
            if (config.noAgents) return yield* refused({ _tag: "NoAgents" })
            if (task.session_id === null) return yield* refused({ _tag: "NoConversation" })
            return yield* start(id, { text: "/compact", source: "board", auto: true }, "compact", "No", (t) => threads.notice(t.id, "info", why))
          }),
        )
      }),
      reattach: Effect.gen(function* () {
        for (const name of yield* dir.list) yield* shim.resumeMarked(RunId.make(name))
        for (const run of yield* runs.active) {
          yield* adopt(run).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} re-attaching`, cause)))
        }
        for (const id of yield* runs.idleRunning) {
          yield* idleRunning(id).pipe(Effect.catchCause((cause) => Effect.logError(`task=${id} ending a run the restart interrupted`, cause)))
        }
      }).pipe(Effect.withSpan("Runs.reattach"), Effect.annotateLogs({ module: "runs" })),
      startWaiting,
      startUnblocked: Effect.fn("Runs.startUnblocked")(function* (project: ProjectId | null) {
        if (config.noAgents) return
        for (const id of yield* dependencies.ready(project, yield* Clock.currentTimeMillis)) {
          yield* startWaiting(id).pipe(Effect.catchCause((cause) => Effect.logError(`task=${id} starting a waiting task failed`, cause)))
        }
      }),
    }
  }),
}) {
  static readonly limitResets = Layer.effectDiscard(
    Effect.gen(function* () {
      const runs = yield* Runs
      const pass = runs.startUnblocked(null).pipe(Effect.catchCause((cause) => Effect.logError("starting the tasks whose usage limit reset failed", cause)))
      yield* pass.pipe(Effect.repeat(Schedule.spaced("30 seconds")), Effect.forkScoped)
    }),
  )
  static readonly layer = Layer.effect(this, this.make)
}

export type RunsShape = Runs["Service"]
export type { Outgoing }
