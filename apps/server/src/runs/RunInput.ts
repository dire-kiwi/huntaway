import { Clock, Context, Effect, Fiber, FiberMap, FileSystem, Layer, Option, Schema } from "effect"
import type { Duration } from "effect"
import { SecureRandom } from "effect/crypto"
import type { RunId, TaskId } from "@huntaway/contracts"
import { interruptLine, userInput } from "../agents/claude/launch.ts"
import { Prompts } from "../agents/Prompts.ts"
import { Changes } from "../platform/Changes.ts"
import { nowTimestamp, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { fromAgent, TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { detachable, kindOf, listed, notTakenIn } from "./background.ts"
import { BackgroundWork } from "./BackgroundWork.ts"
import { shellsListen, SUPPORTED } from "./DevServers.ts"
import { lastingOf } from "./finish.ts"
import { plainAhead } from "./queue.ts"
import type { Run } from "./Run.ts"
import { RunDir } from "./RunDir.ts"
import { RunRepo } from "./RunRepo.ts"
import { Shim } from "./Shim.ts"

export const STOP_GRACE = "10 seconds"
export const STEER_GRACE = "30 seconds"
export const BACKGROUND_GRACE = "120 seconds"
export const FOLLOW_UP_GRACE = "15 seconds"
export const BACKGROUND_STOP_GRACE = "10 seconds"
export const DETACH_AFTER = "1500 millis"
export const DETACH_RETRY = "5 seconds"
export const DETACH_FOR_MS = 120_000
const BACKGROUND_STOP = "bgstop-"

export class BackgroundRefused extends Schema.TaggedError<BackgroundRefused, { readonly brand: unique symbol }>()("BackgroundRefused", {
  reason: Schema.String,
}) {}

export class RunInput extends Context.Service<RunInput>()("huntaway-server/runs/RunInput", {
  make: Effect.gen(function* () {
    const { tx } = yield* Db
    const dir = yield* RunDir
    const repo = yield* RunRepo
    const tasks = yield* TaskRepo
    const threads = yield* Threads
    const events = yield* Events
    const locks = yield* KeyedLock
    const shim = yield* Shim
    const prompts = yield* Prompts
    const background = yield* BackgroundWork
    const changes = yield* Changes
    const random = yield* SecureRandom.SecureRandom
    const fs = yield* FileSystem.FileSystem
    const timers = {
      detach: yield* FiberMap.make<RunId>(),
      stop: yield* FiberMap.make<RunId>(),
      steer: yield* FiberMap.make<RunId>(),
      grace: yield* FiberMap.make<RunId>(),
      shells: yield* FiberMap.make<RunId>(),
    }

    const closeInput = (run: RunId) => dir.closeInput(run).pipe(Effect.catch((e) => Effect.logError(`run=${run} closing the agent's input: ${e.reason}`)))
    const closeAndKill = Effect.fnUntraced(function* (run: RunId) {
      yield* background.keepKilled(run)
      yield* closeInput(run)
      return yield* shim.kill(run)
    })
    const asksOnOutput = (run: Run) => (run.kind === "compact" ? Effect.succeed(false) : dir.acceptsInput(run.id))
    const stopping = (run: RunId) => Effect.map(repo.get(run), (r) => Option.isSome(r) && r.value.stop !== "none")

    const publish = Effect.fnUntraced(function* (task: TaskId) {
      const now = yield* tasks.get(task)
      if (now !== null) yield* events.emit({ type: "task", task: now })
    })

    const writeSteers = Effect.fn("RunInput.writeSteers")(function* (task: TaskId) {
      let wrote = false
      for (const steer of yield* tasks.steers(task)) {
        if (steer.written) continue
        const text = yield* prompts.steer(task, steer.text).pipe(Effect.orElseSucceed(() => steer.text))
        const sent = yield* dir
          .appendInput(steer.run_id, yield* userInput(steer.id, text))
          .pipe(Effect.catch((e) => Effect.logWarning(`run=${steer.run_id} writing a message to the agent: ${e.reason}`).pipe(Effect.as(false))))
        if (!sent) break
        yield* tasks.steerWritten(steer.id)
        wrote = true
      }
      if (wrote) yield* publish(task)
      return wrote
    })

    const steered = Effect.fnUntraced(function* (run: Run, id: string) {
      const steer = yield* tasks.takeSteer(run.task_id, id)
      if (steer === null) return false
      const row = yield* repo.get(run.id)
      const newTurn = row._tag === "Some" && row.value.between_turns
      const stop = row._tag === "Some" && row.value.stop === "interrupted" ? "none" : undefined
      const byAgent = fromAgent(steer.source, steer.text)
      const writeNo = yield* threads
        .userMessage(run.task_id, steer.text, {
          steered: true,
          ...(byAgent ? { from_agent: true } : {}),
          ...(steer.source === "routine" ? { routine: true } : {}),
        })
        .pipe(Effect.orDie)
      yield* repo.update(run.id, {
        between_turns: false,
        stop,
        ...(byAgent ? {} : { attention: null, finished: false }),
        ...(newTurn ? { write_no: writeNo } : {}),
        hops: steer.hops,
      })
      if (steer.automation_run_id !== null) yield* repo.chargeAutomationRuns(run.id, [steer.automation_run_id])
      yield* publish(run.task_id)
      return true
    })

    const closeUnlessTakenIn = (run: Run, waiting: ReadonlyArray<string>) =>
      FiberMap.run(
        timers.steer,
        run.id,
        Effect.gen(function* () {
          yield* Effect.sleep(STEER_GRACE)
          if ((yield* tasks.steers(run.task_id, run.id)).some((s) => waiting.includes(s.id))) {
            yield* Effect.logWarning(`run=${run.id} the agent didn't take in the messages sent to it; ending its run`)
            yield* closeInput(run.id)
          }
        }),
      ).pipe(Effect.asVoid)

    const queuedForTurnEnd = Effect.fn("RunInput.queuedForTurnEnd")(function* (run: Run, queued: ReadonlyArray<{ readonly text: string }>) {
      return !run.isLive || run.kind === "compact" || queued.length === 0 || !(yield* dir.acceptsInput(run.id)) ? 0 : plainAhead(queued)
    })

    const steerQueued = Effect.fnUntraced(function* (run: Run) {
      const at = yield* nowTimestamp
      const moved = yield* tx(
        Effect.gen(function* () {
          const row = yield* repo.get(run.id)
          if (Option.isNone(row) || row.value.stop !== "none" || row.value.result_error !== null) return false
          const queued = yield* tasks.queued(run.task_id)
          const n = yield* queuedForTurnEnd(row.value, queued)
          const messages = queued.slice(0, n).filter((q) => q.text.trim() !== "")
          if (messages.length === 0) return false
          const all = yield* tasks.takeQueued(run.task_id)
          for (const q of messages) {
            yield* tasks.addSteer(
              run.task_id,
              { id: yield* random.uuidV4(), run_id: run.id, text: q.text, source: q.source, automation_run_id: q.automation_run_id, hops: q.hops ?? 0 },
              at,
            )
          }
          for (const q of all.slice(n)) yield* tasks.enqueue(run.task_id, q, at)
          return true
        }),
      )
      if (!moved) return false
      if (!(yield* writeSteers(run.task_id))) yield* publish(run.task_id)
      return true
    })

    const onlyServers = Effect.fnUntraced(function* (id: RunId) {
      const row = yield* repo.get(id)
      if (Option.isNone(row) || !row.value.isLive || !row.value.between_turns || row.value.stop !== "none" || row.value.kind === "compact") return null
      if ((yield* tasks.steers(row.value.task_id, id)).length > 0) return null
      return detachable(yield* background.tasks(id), yield* background.waited(id)) ? row.value : null
    })

    const detachLater = Effect.fnUntraced(function* (run: Run) {
      if (!SUPPORTED || run.kind === "compact") return
      const task = yield* tasks.get(run.task_id)
      if (task === null || task.kind !== "task" || lastingOf(task) !== null || (yield* onlyServers(run.id)) === null) return
      yield* FiberMap.run(
        timers.detach,
        run.id,
        Effect.gen(function* () {
          yield* Effect.sleep(DETACH_AFTER)
          const until = (yield* Clock.currentTimeMillis) + DETACH_FOR_MS
          while (true) {
            if ((yield* onlyServers(run.id)) === null) return
            const { agent } = yield* dir.pids(run.id)
            if (agent !== null && (yield* shellsListen(fs, agent))) break
            if ((yield* Clock.currentTimeMillis) >= until) return
            yield* Effect.sleep(DETACH_RETRY)
          }
          const left = yield* background.tasks(run.id)
          yield* background.setDetached(run.id, left)
          if (yield* shim.killAgentOnly(run.id)) {
            yield* Effect.logInfo(
              `run=${run.id} its turn ended with only servers left in the background; ending it, and leaving ${left.map((t) => t.id).join(", ")} running`,
            )
          } else yield* background.setDetached(run.id, [])
        }),
        { onlyIfMissing: true },
      )
    })

    const closeUnlessTurnStarts = (run: Run, grace: Duration.Input): Effect.Effect<void> =>
      Effect.gen(function* () {
        const at = Option.match(yield* repo.get(run.id), { onNone: () => Number.MAX_SAFE_INTEGER, onSome: (r) => r.out_offset })
        yield* FiberMap.run(
          timers.grace,
          run.id,
          Effect.gen(function* () {
            yield* Effect.sleep(grace)
            const now = yield* repo.get(run.id)
            if (Option.isNone(now) || !now.value.isLive || !now.value.between_turns || (yield* background.tasks(run.id)).length > 0) return
            if (now.value.out_offset > at) {
              yield* closeUnlessTurnStarts(now.value, grace)
              return
            }
            yield* Effect.logWarning(`run=${run.id} the agent took no turn on its background tasks' outcome; ending its run`)
            yield* turnEnded(now.value)
          }),
        )
      })

    const turnEnded: (run: Run) => Effect.Effect<void> = Effect.fn("RunInput.turnEnded")(function* (run: Run) {
      yield* locks.withLock(["task", run.task_id])(
        Effect.gen(function* () {
          yield* steerQueued(run)
          const waiting = yield* tasks.steers(run.task_id, run.id)
          if (waiting.length > 0) {
            yield* closeUnlessTakenIn(
              run,
              waiting.map((s) => s.id),
            )
            return
          }
          if ((yield* background.tasks(run.id)).length > 0) {
            yield* background.setEnded(run.id, null)
            if (yield* stopping(run.id)) yield* closeAndKill(run.id)
            else yield* detachLater(run)
            return
          }
          const ended = yield* background.ended(run.id)
          if (ended !== null) {
            yield* background.setEnded(run.id, null)
            if (notTakenIn(ended).length > 0 && (yield* asksOnOutput(run)) && !(yield* stopping(run.id))) {
              yield* closeUnlessTurnStarts(run, FOLLOW_UP_GRACE)
              return
            }
          }
          yield* closeInput(run.id)
        }),
      )
    })

    const backgroundChanged = Effect.fn("RunInput.backgroundChanged")(function* (run: Run, given: ReadonlyArray<unknown>) {
      const before = yield* background.tasks(run.id)
      const after = listed(before, given, yield* nowTimestamp)
      yield* background.setTasks(run.id, after)
      yield* background.sync(run.id)
      const asks = yield* asksOnOutput(run)
      const row = yield* repo.get(run.id)
      if (Option.isNone(row) || !row.value.isLive) return
      const ids = after.map((t) => t.id)
      if (!row.value.between_turns) {
        if (!asks) return
        const gone: Array<string | null> = before.flatMap((t) => (t.id !== null && !ids.includes(t.id) ? [t.id] : []))
        if (before.some((t) => t.id === null) && ids.length < before.length) gone.push(null)
        if (gone.length === 0) return
        const ended = (yield* background.ended(run.id)) ?? { ended: [], taken: [] }
        yield* background.setEnded(run.id, { ended: [...ended.ended, ...gone], taken: ended.taken })
        return
      }
      if (ids.length > 0) return
      const stopped = new Set((yield* background.killed(run.id)).map((t) => t.id))
      const unasked = before.some((t) => t.id === null || !stopped.has(t.id))
      if (asks && unasked && !(yield* stopping(run.id))) yield* closeUnlessTurnStarts(row.value, BACKGROUND_GRACE)
      else yield* turnEnded(row.value)
    })

    const stopUnlessInterrupted = (run: RunId, stopId: string) =>
      FiberMap.run(
        timers.stop,
        run,
        Effect.gen(function* () {
          yield* Effect.sleep(STOP_GRACE)
          const row = yield* repo.get(run)
          if (row._tag === "None" || !row.value.isLive || row.value.stop !== "requested" || (row.value.stop_id ?? "") !== stopId) return
          yield* Effect.logWarning(`run=${run} the agent didn't end its turn when stopped; stopping its process`)
          yield* closeAndKill(run)
        }),
      ).pipe(Effect.asVoid)

    const interrupt = Effect.fn("RunInput.interrupt")(function* (run: RunId, stopId: string) {
      const sent = yield* dir
        .appendInput(run, yield* interruptLine(stopId))
        .pipe(Effect.catch((e) => Effect.logWarning(`run=${run} couldn't interrupt the agent: ${e.reason}`).pipe(Effect.as(false))))
      if (sent) yield* stopUnlessInterrupted(run, stopId)
      return sent
    })

    const stop = Effect.fn("RunInput.stop")(function* (run: Run, kill: boolean) {
      const stopId = `stop-${yield* random.uuidV4()}`
      yield* repo.update(run.id, { stop: "requested", stop_id: stopId })
      let now = kill
      if (!now && (yield* background.tasks(run.id)).length > 0) {
        const row = yield* repo.get(run.id)
        now = Option.isSome(row) && row.value.between_turns && (yield* tasks.steers(run.task_id, run.id)).length === 0
      }
      if (!now && (yield* interrupt(run.id, stopId))) return
      const signalled = yield* closeAndKill(run.id)
      if (!signalled && !(yield* dir.started(run.id))) {
        yield* changes.offer({
          _tag: "RunExited",
          run: run.id,
          task: run.task_id,
          exit: { code: null, signal: null, error: "it was stopped before its agent started" },
          errorTail: "",
        })
      }
    })

    const stopBackground = Effect.fn("RunInput.stopBackground")(function* (run: Run, id: string | null) {
      const shells = (yield* background.tasks(run.id)).filter((t) => kindOf(t) === "shell" && (id === null || t.id === id))
      if (shells.length === 0)
        return yield* new BackgroundRefused({ reason: id === null ? "the agent has no background shells going" : `the agent has no background shell ${id}` })
      yield* background.addKilled(run.id, shells)
      const asked: Array<string> = []
      for (const t of shells) {
        if (t.id === null) continue
        const line = yield* toJson({
          type: "control_request",
          request_id: `${BACKGROUND_STOP}${yield* random.uuidV4()}`,
          request: { subtype: "stop_task", task_id: t.id },
        })
        if (yield* dir.appendInput(run.id, line).pipe(Effect.orElseSucceed(() => false))) asked.push(t.id)
      }
      if (asked.length < shells.length) {
        yield* Effect.logWarning(`run=${run.id} stopping the run to end its background shells`)
        yield* stop(run, false)
        return asked
      }
      yield* FiberMap.run(
        timers.shells,
        run.id,
        Effect.gen(function* () {
          yield* Effect.sleep(BACKGROUND_STOP_GRACE)
          const left = (yield* background.tasks(run.id)).filter((t) => t.id !== null && asked.includes(t.id))
          const now = yield* repo.get(run.id)
          if (left.length === 0 || Option.isNone(now) || !now.value.isLive) return
          yield* Effect.logWarning(`run=${run.id} the agent didn't stop its background tasks; stopping the run`)
          yield* stop(now.value, false)
        }),
      )
      return asked
    })

    return {
      writeSteers,
      steered: (run: Run, id: string) => tx(steered(run, id)),
      turnStarted: (run: RunId) => repo.startTurn(run),
      turnEnded,
      queuedForTurnEnd,
      interrupt,
      closeAndKill,
      closeInput,
      stop,
      backgroundChanged,
      tookIn: Effect.fnUntraced(function* (run: Run, id: string) {
        if (!(yield* asksOnOutput(run))) return
        const ended = (yield* background.ended(run.id)) ?? { ended: [], taken: [] }
        if (!ended.taken.includes(id)) yield* background.setEnded(run.id, { ended: ended.ended, taken: [...ended.taken, id] })
      }),
      stopBackground,
      onStopResponse: Effect.fnUntraced(function* (run: Run, requestId: string | undefined, ok: boolean) {
        if (requestId === undefined || !requestId.startsWith(BACKGROUND_STOP)) return false
        if (!ok) {
          yield* Effect.logWarning(`run=${run.id} the agent refused to stop a background task; stopping the run`)
          yield* stop(run, false)
        }
        return true
      }),
      rearm: Effect.fn("RunInput.rearm")(function* (run: Run) {
        if (!(yield* dir.acceptsInput(run.id))) return
        if (run.stop === "requested") yield* stopUnlessInterrupted(run.id, run.stop_id ?? "")
        if (!run.between_turns) return
        yield* writeSteers(run.task_id)
        if ((yield* tasks.steers(run.task_id, run.id)).length > 0) {
          yield* turnEnded(run)
          return
        }
        if (run.stop === "none" && (yield* background.tasks(run.id)).length === 0 && (yield* asksOnOutput(run))) {
          yield* closeUnlessTurnStarts(run, BACKGROUND_GRACE)
          return
        }
        yield* turnEnded(run)
      }),
      settled: (run: RunId, timer: keyof typeof timers) =>
        FiberMap.get(timers[timer], run).pipe(
          Effect.flatMap((found) => (Option.isSome(found) ? Fiber.await(found.value) : Effect.void)),
          Effect.asVoid,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
