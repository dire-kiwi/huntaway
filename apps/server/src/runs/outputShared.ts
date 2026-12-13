import { Cause, Effect, Exit, MutableHashMap, Option, Schema } from "effect"
import type { AgentConfigId, NewEvent, RunId, TaskId } from "@huntaway/contracts"
import { SavedEvent } from "@huntaway/contracts"
import { Checkpoints } from "../git/Checkpoints.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Usage } from "../profiles/Usage.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import type { Run } from "./Run.ts"
import { RunInput } from "./RunInput.ts"
import { RunRepo } from "./RunRepo.ts"

const isSaved = Schema.is(SavedEvent)

export interface KeptBase<S> {
  readonly run: RunId
  readonly state: S
  readonly seq: number
}

export const makeOutputCommon = <S, K extends KeptBase<S>>(options: {
  readonly rebuild: (run: Run) => Effect.Effect<K>
  readonly observe: (state: S, events: ReadonlyArray<NewEvent>) => S
  readonly preserve?: (fresh: K, base: K) => K
}) =>
  Effect.gen(function* () {
    const db = yield* Db
    const store = yield* ThreadStore
    const repo = yield* RunRepo
    const tasks = yield* TaskRepo
    const events = yield* Events
    const input = yield* RunInput
    const usage = yield* Usage
    const checkpoints = yield* Checkpoints
    const kept = MutableHashMap.empty<TaskId, K>()

    const current = Effect.fnUntraced(function* (run: Run) {
      const had = Option.getOrUndefined(MutableHashMap.get(kept, run.task_id))
      const base = had !== undefined && had.run === run.id ? had : yield* options.rebuild(run)
      const seq = yield* store.seq(run.task_id)
      if (seq === base.seq) return base
      const since = yield* store.eventsAfter(run.task_id, base.seq)
      if (since === null) {
        const fresh = yield* options.rebuild(run)
        return options.preserve !== undefined ? options.preserve(fresh, base) : fresh
      }
      return { ...base, state: options.observe(base.state, since.filter(isSaved)), seq }
    })

    const writeTask = Effect.fnUntraced(function* (task: TaskId, columns: Parameters<typeof tasks.write>[1]) {
      yield* tasks.write(task, columns, yield* nowTimestamp)
      const after = yield* tasks.get(task)
      if (after !== null) yield* events.emit({ type: "task", task: after })
    })

    const configOf = Effect.fnUntraced(function* (run: Run) {
      return (yield* tasks.get(run.task_id))?.claude_config_id ?? null
    })

    const markLimitReset = Effect.fnUntraced(function* (run: Run, config: AgentConfigId) {
      const until = yield* usage.outUntil(config)
      if (until !== null) yield* db.tx(writeTask(run.task_id, { limit_reset_at: until }))
    })

    const applySessionStarted = Effect.fnUntraced(function* (run: Run, sessionId: string, extra?: { readonly code_mode?: boolean }) {
      const task = yield* tasks.get(run.task_id)
      if (task !== null && task.session_id !== sessionId) yield* writeTask(run.task_id, { session_id: sessionId })
      yield* repo.update(run.id, { session_id: sessionId, ...extra })
    })

    const finishTurnRow = Effect.fnUntraced(function* (run: Run, stop: Run["stop"], error: string | null, fallbackRow: Run = run) {
      const ended = Option.getOrElse(yield* repo.get(run.id), () => fallbackRow)
      yield* db.sql.afterCommit(checkpoints.afterTurn(ended, stop === "requested" ? "stopped" : error !== null ? "failed" : "done"))
      yield* repo.update(run.id, {
        write_no: null,
        stop: stop === "requested" ? "interrupted" : undefined,
        saw_result: true,
        between_turns: true,
        result_error: error,
      })
    })

    const guardLine = (run: Run, end: number, effect: Effect.Effect<void>): Effect.Effect<void> =>
      effect.pipe(
        Effect.catchCauseIf(
          (cause) => !Cause.hasInterruptsOnly(cause),
          (cause) => Effect.logError(`run=${run.id} handling a line of output failed`, cause).pipe(Effect.andThen(repo.saveOffset(run.id, end))),
        ),
        Effect.asVoid,
      )

    const commitLine = <A extends { readonly turnEnded: boolean }>(
      run: Run,
      record: Effect.Effect<A | null>,
      follow: (done: A) => Effect.Effect<void>,
      endTurnOnFailure: boolean,
    ): Effect.Effect<void> =>
      Effect.gen(function* () {
        const exit = yield* Effect.exit(record)
        if (Exit.isSuccess(exit)) {
          if (exit.value !== null) yield* follow(exit.value)
          return yield* exit.value?.turnEnded === true ? input.turnEnded(run) : Effect.void
        }
        if (endTurnOnFailure) yield* input.turnEnded(run)
        return yield* Effect.failCause(exit.cause)
      })

    const setKept = (task: TaskId, next: K) => {
      MutableHashMap.set(kept, task, next)
    }

    const releaseKept = (run: Run) => {
      const had = Option.getOrUndefined(MutableHashMap.get(kept, run.task_id))
      if (had !== undefined && had.run === run.id) MutableHashMap.remove(kept, run.task_id)
    }

    return { current, writeTask, configOf, markLimitReset, applySessionStarted, finishTurnRow, guardLine, commitLine, setKept, releaseKept }
  })
