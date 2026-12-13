import { Cause, Context, Effect, FiberMap, FiberSet, Layer } from "effect"
import type { RunId } from "@huntaway/contracts"
import { Changes } from "../platform/Changes.ts"
import type { RunExitStatus } from "../platform/Changes.ts"
import type { Run } from "./Run.ts"
import { RunDir } from "./RunDir.ts"
import { RunOutput } from "./RunOutput.ts"
import { RunRepo } from "./RunRepo.ts"
import { Shim } from "./Shim.ts"

export const FOLLOW_POLL = "200 millis"
export const SHIM_CHECK_EVERY = 10
export const FOLDER_REMOVED = "the run's folder was removed"
export const SHIM_VANISHED = "the run's supervisor (ia-shim) disappeared"

export class RunFollower extends Context.Service<RunFollower>()("huntaway-server/runs/RunFollower", {
  make: Effect.gen(function* () {
    const dir = yield* RunDir
    const repo = yield* RunRepo
    const shim = yield* Shim
    const changes = yield* Changes
    const output = yield* RunOutput
    const fibers = yield* FiberMap.make<RunId>()
    const orphans = yield* FiberSet.make()

    const exited = (run: Run, exit: RunExitStatus, errorTail: string) => changes.offer({ _tag: "RunExited", run: run.id, task: run.task_id, exit, errorTail })

    const apply = (run: Run, line: string, end: number) =>
      output
        .handle(run, line, end)
        .pipe(
          Effect.catchCause((cause) =>
            Effect.logError(`run=${run.id} handling a line of output failed`, cause).pipe(Effect.andThen(repo.saveOffset(run.id, end))),
          ),
        )

    const loop = (run: Run) =>
      Effect.gen(function* () {
        let offset = run.out_offset
        let idle = 0
        while (true) {
          const chunk = yield* dir.readOutput(run.id, offset)
          const lines = chunk.lines.map((line, i) => [line, chunk.ends[i] ?? chunk.end] as const)
          if (output.handleChunk !== undefined && lines.length > 1) {
            yield* output.handleChunk(run, lines).pipe(Effect.catchCause((cause) => Effect.logError(`run=${run.id} handling its output failed`, cause)))
          } else for (const [line, end] of lines) yield* apply(run, line, end)
          if (chunk.end > offset) offset = yield* repo.saveOffset(run.id, chunk.end)
          if (chunk.exit !== null && chunk.drained) return yield* exited(run, chunk.exit, yield* dir.errorTail(run.id))
          if (chunk.lines.length > 0) continue
          if (!(yield* dir.exists(run.id))) return yield* exited(run, { code: null, signal: null, error: FOLDER_REMOVED }, "")
          idle += 1
          if (idle % SHIM_CHECK_EVERY === 0 && (yield* shim.vanished(run.id))) {
            yield* FiberSet.run(orphans, shim.stopOrphan(run.id))
            const written = yield* dir.writeExit(run.id, { code: null, signal: null, error: SHIM_VANISHED }).pipe(
              Effect.as(true),
              Effect.catch((e) => Effect.logError(`run=${run.id} recording its vanished shim: ${e.reason}`).pipe(Effect.as(false))),
            )
            if (written) continue
          }
          yield* Effect.sleep(FOLLOW_POLL)
        }
      }).pipe(
        Effect.onError((cause) => (Cause.hasInterruptsOnly(cause) ? Effect.void : Effect.logError(`run=${run.id} following its output failed`, cause))),
        Effect.ensuring(output.released === undefined ? Effect.void : output.released(run)),
        Effect.annotateLogs({ module: "runs" }),
        Effect.withTracerEnabled(false),
      )

    return {
      follow: (run: Run) => FiberMap.run(fibers, run.id, loop(run)).pipe(Effect.asVoid),
      stop: (run: RunId) => FiberMap.remove(fibers, run),
      isFollowing: (run: RunId) => FiberMap.has(fibers, run),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
