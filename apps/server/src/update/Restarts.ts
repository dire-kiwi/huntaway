import { Cause, Context, Effect, FiberSet, Layer, Ref, Schema } from "effect"
import { Conflict } from "@huntaway/contracts"
import type { RestartJob, RestartPhase } from "@huntaway/contracts"
import { Events } from "../platform/Events.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { restartArgs, Supervisor } from "./Supervisor.ts"

export class JobFailed extends Schema.TaggedError<JobFailed, { readonly brand: unique symbol }>()("JobFailed", { reason: Schema.String }) {}

const LOG_MAX = 200_000
const LOG_KEEP = 150_000

export class Restarts extends Context.Service<Restarts>()("huntaway-server/update/Restarts", {
  make: Effect.gen(function* () {
    const events = yield* Events
    const supervisor = yield* Supervisor
    const config = yield* ServerConfig
    const job = yield* Ref.make<RestartJob | null>(null)
    const running = yield* FiberSet.make()

    const phase = (to: RestartPhase, error: string | null = null) =>
      Ref.update(job, (j) => (j === null ? j : { phase: to, log: j.log, error })).pipe(Effect.andThen(events.emit({ type: "restart", phase: to, error })))

    const log = (line: string) =>
      Ref.update(job, (j) => {
        if (j === null) return j
        const all = `${j.log}${line}\n`
        return { phase: j.phase, error: j.error, log: all.length > LOG_MAX ? all.slice(all.length - LOG_KEEP) : all }
      }).pipe(Effect.andThen(events.emit({ type: "restart_log", line })))

    const begin = Effect.fn("Restarts.begin")(function* (work: Effect.Effect<void, JobFailed>) {
      const started = yield* Ref.modify(job, (j): readonly [boolean, RestartJob | null] =>
        j !== null && j.phase !== "failed" ? [false, j] : [true, { phase: "starting", log: "", error: null }],
      )
      if (!started) return yield* new Conflict({ reason: "restart_in_progress", detail: "a restart is already in progress" })
      const failed = (cause: Cause.Cause<JobFailed>) => {
        const reason = cause.reasons.find((r) => r._tag === "Fail")
        const why = reason?._tag === "Fail" ? reason.error.reason : Cause.pretty(cause)
        return Effect.andThen(Effect.logError(`restart failed: ${why}`), phase("failed", why))
      }
      return yield* Effect.asVoid(FiberSet.run(running, work.pipe(Effect.catchCause(failed))))
    })

    const restartInto = Effect.fn("Restarts.restartInto")(function* (exe: string, env: ReadonlyArray<readonly [string, string]> = []) {
      yield* phase("restarting")
      yield* Effect.sleep("300 millis")
      return yield* supervisor.exec(exe, restartArgs(config.args), env).pipe(Effect.mapError((e) => new JobFailed({ reason: e.message })))
    })

    return { current: Ref.get(job), begin, phase, log, restartInto }
  }).pipe(Effect.annotateLogs({ module: "update" })),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
