import { Cause, Clock, Context, DateTime, Duration, Effect, Exit, Fiber, FiberMap, FileSystem, Layer, Option, Queue, Ref, Result, Stream } from "effect"
import { ChildProcessSpawner } from "effect/process"
import { Timestamp } from "@huntaway/contracts"
import type { AgentWait, BoardEvent, CallId, RunId, Task, TaskId, WaitPr, WaitTask } from "@huntaway/contracts"
import { githubAccount } from "../agents/claude/access.ts"
import { Gh } from "../github/Gh.ts"
import { PrWatch, storedPr } from "../github/PrWatch.ts"
import type { PrRequest } from "../github/PrWatch.ts"
import { targetLabel } from "../github/prWatch/target.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import type { Run } from "../runs/Run.ts"
import { RunInput } from "../runs/RunInput.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { RunWaits } from "../runs/RunWaits.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { McpHooks, refuseAsk } from "./McpHooks.ts"
import { ToolError } from "./tool.ts"
import type { LocalCaller } from "./tool.ts"
import { startCommand } from "./wait/command.ts"
import type { RunningCommand } from "./wait/command.ts"
import { period, resuming, tasksChanged, TICK } from "./wait/ended.ts"
import type { Ended, Watched } from "./wait/ended.ts"

export interface WaitRequest {
  readonly reason: string | null
  readonly seconds: number | null
  readonly tasks: ReadonlyArray<WaitTask>
  readonly command: string | null
  readonly pullRequest: PrRequest | null
}
export interface WaitOutcome {
  readonly ended: Ended
  readonly wait: AgentWait
  readonly output: string | null
}

const millisOf = (at: string, now: number): number => Option.match(DateTime.make(at), { onNone: () => now, onSome: DateTime.toEpochMillis })
const iso = (millis: number): Timestamp => Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(millis)))
const TICK_MILLIS = Duration.toMillis(Duration.fromInputUnsafe(TICK))

export class Wait extends Context.Service<Wait>()("huntaway-server/mcp/Wait", {
  make: Effect.gen(function* () {
    const { tx } = yield* Db
    const tasks = yield* TaskRepo
    const runs = yield* RunRepo
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const gh = yield* Gh
    const prWatch = yield* PrWatch
    const events = yield* Events
    const runWaits = yield* RunWaits
    const input = yield* RunInput
    const tmp = yield* TaskTmp
    const dataDir = yield* DataDir
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const fibers = yield* FiberMap.make<RunId, WaitOutcome, ToolError>()

    const writeWait = (task: TaskId, agent_wait: AgentWait | null, expectedCall?: string) =>
      tx(
        Effect.gen(function* () {
          if (expectedCall !== undefined && (yield* tasks.get(task))?.agent_wait?.call_id !== expectedCall) return
          yield* tasks.write(task, { agent_wait }, yield* nowTimestamp)
          const now = yield* tasks.get(task)
          if (now !== null) yield* events.emit({ type: "task", task: now })
        }),
      )

    const workDir = Effect.fn("Wait.workDir")(function* (task: Task) {
      if (task.kind === "review" && task.parent_id !== null) {
        const parent = yield* tasks.get(task.parent_id)
        if (parent?.worktree_path != null && parent.worktree_state === "ready") return parent.worktree_path
      }
      if (task.worktree_path !== null) return task.worktree_path
      const project = task.project_id === null ? Option.none() : yield* projects.get(task.project_id)
      if (Option.isSome(project)) return project.value.repo_path
      const scratch = `${dataDir.profileDir(task.profile_id)}/scratch`
      yield* fs.makeDirectory(scratch, { recursive: true }).pipe(Effect.ignore)
      return scratch
    })

    const check = Effect.fnUntraced(function* (task: TaskId, wait: AgentWait): Effect.fn.Return<Ended | null> {
      const run = yield* runs.get(wait.run_id)
      if (Option.isNone(run) || run.value.stop !== "none" || !run.value.isLive) return { _tag: "Stopped" }
      const now = yield* tasks.get(task)
      if (now === null) return { _tag: "Stopped" }
      const current = resuming(now, wait.call_id)
      if (current === null) return { _tag: "Resumed" }
      if (current.moved_to !== undefined) return { _tag: "Moved", status: current.moved_to }
      const queued = (yield* tasks.queued(task)).filter((q) => q.text.trim() !== "")
      if (queued.length > (yield* input.queuedForTurnEnd(run.value, queued)) || (yield* tasks.steers(task, wait.run_id)).length > 0) return { _tag: "Message" }
      if (current.subagent_finished !== undefined) return { _tag: "Subagent", agent: current.subagent_finished }
      if (current.pull_request?.news !== undefined) return { _tag: "PullRequest", news: current.pull_request.news }
      if (wait.tasks.length === 0) return null
      const found = new Map((yield* tasks.getMany(wait.tasks.map((w) => w.id))).map((t) => [t.id, t] as const))
      return tasksChanged(wait.tasks, (id): Watched | null => {
        const t = found.get(id)
        return t === undefined ? null : { status: t.status, review: t.review === null ? null : { state: t.review.state, updated_at: t.review.updated_at } }
      })
    })

    const waitOut = Effect.fnUntraced(function* (task: Task, wait: AgentWait, live: Stream.Stream<BoardEvent>, readNow: boolean) {
      const until = millisOf(wait.until, yield* Clock.currentTimeMillis)
      const ids = new Set<string>([...wait.tasks.map((t) => t.id), task.id])
      const changed = yield* Queue.sliding<void>(1)
      yield* live.pipe(
        Stream.runForEach((e) =>
          (e.type === "task" && ids.has(e.task.id)) || (e.type === "task_deleted" && ids.has(e.id)) || e.type === "resync"
            ? Queue.offer(changed, undefined)
            : Effect.void,
        ),
        Effect.forkScoped,
      )
      let command: RunningCommand | null = null
      if (wait.command !== undefined) {
        const project = task.project_id === null ? null : Option.getOrNull(yield* projects.get(task.project_id))
        const profile = Option.getOrNull(yield* profiles.get(task.profile_id))
        const ghEnv = yield* gh.shellEnv(profile === null ? null : githubAccount(project, profile)).pipe(Effect.mapError((e) => ToolError.other(e.message)))
        const dir = yield* tmp.ensure(task)
        command = yield* startCommand(spawner, wait.command, yield* workDir(task), { ...config.agentEnv, ...(dir === null ? {} : { TMPDIR: dir }), ...ghEnv })
      }
      const exited = command === null ? null : yield* Effect.forkScoped(command.exited)
      const soFar = command === null ? Effect.succeed(null) : command.soFar
      if (wait.pull_request !== undefined && wait.pull_request.news === undefined) yield* Effect.forkScoped(prWatch.watch(task, wait, readNow))
      while (true) {
        const ended = yield* check(task.id, wait)
        if (ended !== null) return { ended, output: yield* soFar }
        const left = until - (yield* Clock.currentTimeMillis)
        if (left <= 0) return { ended: { _tag: "Timeout" } satisfies Ended, output: yield* soFar }
        const next = yield* Effect.raceAll([
          Queue.take(changed).pipe(Effect.as(null)),
          Effect.sleep(Duration.millis(Math.min(left, TICK_MILLIS))).pipe(Effect.as(null)),
          ...(exited === null ? [] : [Fiber.join(exited)]),
        ])
        if (next !== null) return { ended: { _tag: "Command", code: next.code, output: next.output } satisfies Ended, output: null }
      }
    })

    const waiting = (caller: LocalCaller, request: WaitRequest, shown: Ref.Ref<AgentWait>) =>
      Effect.gen(function* () {
        const watching = yield* events.watch(undefined)
        const task = yield* tasks.get(caller.task.id)
        if (task === null) return yield* ToolError.other("unknown task")
        let wait = resuming(task, caller.call_id)
        const resumed = wait !== null
        if (wait === null) {
          const command = request.command?.trim() ?? ""
          const secs = period({ seconds: request.seconds, tasks: request.tasks, command, pullRequest: request.pullRequest !== null })
          if (Result.isFailure(secs)) return yield* ToolError.other(secs.failure)
          let pullRequest: WaitPr | null = null
          if (request.pullRequest !== null) {
            const pr = request.pullRequest
            const news = yield* prWatch.poll(task.id, caller.call_id, pr.events, yield* prWatch.readerOf(task, pr.target)).pipe(
              Effect.mapError((e) => {
                const hint = pr.target.host === "github.com" ? "" : ` (if ${pr.target.host} isn't a GitHub host, give the pull request's URL)`
                return ToolError.other(`The wait didn't start: ${targetLabel(pr.target)} couldn't be read: ${e.reason}${hint}`)
              }),
            )
            pullRequest = storedPr(pr, news)
          }
          const now = yield* Clock.currentTimeMillis
          const reason = request.reason?.trim() ?? ""
          wait = {
            reason: reason === "" ? null : reason,
            since: iso(now),
            until: iso(now + Math.trunc(secs.success * 1000)),
            tasks: request.tasks,
            ...(command === "" ? {} : { command }),
            call_id: caller.call_id,
            run_id: caller.run.id,
            ...(pullRequest === null ? {} : { pull_request: pullRequest }),
          }
          yield* writeWait(task.id, wait)
        }
        yield* Ref.set(shown, wait)
        const out = yield* Effect.exit(waitOut(task, wait, watching.live, resumed))
        if (Exit.isFailure(out) && Cause.hasInterruptsOnly(out.cause)) return yield* Effect.failCause(out.cause)
        const now = yield* tasks.get(task.id)
        const last = (now === null ? null : resuming(now, caller.call_id)) ?? wait
        yield* writeWait(task.id, null, caller.call_id)
        if (Exit.isFailure(out)) return yield* Effect.failCause(out.cause)
        const pr = last.pull_request
        if (pr?.news !== undefined && out.value.ended._tag !== "Stopped" && out.value.ended._tag !== "Resumed")
          yield* prWatch.delivered(task.id, caller.call_id, pr)
        return { ended: out.value.ended, wait: last, output: out.value.output } satisfies WaitOutcome
      }).pipe(Effect.scoped)

    return {
      wait: Effect.fn("Wait.wait")(function* (caller: LocalCaller, request: WaitRequest): Effect.fn.Return<WaitOutcome, ToolError> {
        const now = yield* nowTimestamp
        const shown = yield* Ref.make<AgentWait>({ reason: null, since: now, until: now, tasks: request.tasks, call_id: caller.call_id, run_id: caller.run.id })
        const fiber = yield* FiberMap.run(fibers, caller.run.id, waiting(caller, request, shown))
        const exit = yield* Fiber.await(fiber).pipe(Effect.onInterrupt(() => Fiber.interrupt(fiber)))
        if (Exit.isSuccess(exit)) return exit.value
        if (!Cause.hasInterruptsOnly(exit.cause)) return yield* Effect.failCause(exit.cause)
        yield* writeWait(caller.task.id, null, caller.call_id)
        return { ended: { _tag: "Resumed" }, wait: yield* Ref.get(shown), output: null }
      }),
      workDir,
      callMade: (caller: LocalCaller) => runWaits.over(caller.task.id, caller.run.id),
      cancelled: (run: Run, call: CallId) => writeWait(run.task_id, null, call),
    }
  }),
}) {
  static readonly layer = Layer.effect(Wait, Wait.make)
  static readonly hooks = Layer.effect(
    McpHooks,
    Effect.map(Wait, (waits) => McpHooks.of({ callMade: waits.callMade, askRule: refuseAsk, cancelled: waits.cancelled })),
  )
}
