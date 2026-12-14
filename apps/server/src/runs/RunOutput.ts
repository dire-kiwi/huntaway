import { Context, Effect, Layer } from "effect"
import type { Run } from "./Run.ts"
import { RunRepo } from "./RunRepo.ts"

export interface RunOutputShape {
  readonly handle: (run: Run, line: string, end: number) => Effect.Effect<void>
  readonly handleChunk?: (run: Run, lines: ReadonlyArray<readonly [line: string, end: number]>) => Effect.Effect<void>
  readonly released?: (run: Run) => Effect.Effect<void>
}

export class RunOutput extends Context.Service<RunOutput, RunOutputShape>()("huntaway-server/runs/RunOutput") {
  static readonly layerLog = Layer.effect(
    RunOutput,
    Effect.gen(function* () {
      const repo = yield* RunRepo
      return RunOutput.of({
        handle: Effect.fnUntraced(function* (run: Run, line: string, end: number) {
          yield* Effect.logDebug(`run=${run.id} output not handled: ${line.slice(0, 200)}`)
          yield* repo.saveOffset(run.id, end)
        }),
      })
    }),
  )
}
