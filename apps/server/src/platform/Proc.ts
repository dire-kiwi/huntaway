import { Context, Duration, Effect, Layer, Schema, Stream } from "effect"
import type { PlatformError, Scope } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"

export const WATCHDOG = `exec 3<&0 </dev/null; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec "$@"`
export const MAX_OUTPUT = 16 * 1024 * 1024

export class ProcFailed extends Schema.TaggedError<ProcFailed, { readonly brand: unique symbol }>()("ProcFailed", {
  command: Schema.String,
  reason: Schema.String,
}) {}

export interface ProcResult {
  readonly code: number
  readonly stdout: string
  readonly stderr: string
}
export interface RunOptions {
  readonly cwd?: string
  readonly timeout?: Duration.Input
  readonly env?: Record<string, string | undefined>
  readonly stdin?: string
}

const collect = (stream: Stream.Stream<Uint8Array, PlatformError.PlatformError>) =>
  stream.pipe(
    Stream.decodeText(),
    Stream.runFold(
      () => "",
      (text, chunk) => (text.length >= MAX_OUTPUT ? text : text + chunk),
    ),
  )

export class Proc extends Context.Service<Proc>()("huntaway-server/platform/Proc", {
  make: Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const run = Effect.fn("Proc.run")(function* (command: string, args: ReadonlyArray<string>, options: RunOptions = {}) {
      const name = [command, ...args].join(" ").slice(0, 200)
      const once: Effect.Effect<ProcResult, PlatformError.PlatformError, Scope.Scope> = Effect.gen(function* () {
        const handle = yield* spawner.spawn(
          ChildProcess.make(command, args, {
            ...(options.cwd === undefined ? {} : { cwd: options.cwd }),
            ...(options.env === undefined ? {} : { env: options.env, extendEnv: true }),
            ...(options.stdin === undefined ? {} : { stdin: Stream.make(new TextEncoder().encode(options.stdin)) }),
          }),
        )
        const [stdout, stderr, code] = yield* Effect.all([collect(handle.stdout), collect(handle.stderr), handle.exitCode], { concurrency: 3 })
        return { code: Number(code), stdout, stderr }
      })
      const timeout = options.timeout ?? "60 seconds"
      return yield* once.pipe(
        Effect.scoped,
        Effect.mapError((e) => new ProcFailed({ command: name, reason: e.message })),
        Effect.timeoutOrElse({
          duration: timeout,
          orElse: () => Effect.fail(new ProcFailed({ command: name, reason: `timed out after ${Duration.format(Duration.fromInputUnsafe(timeout))}` })),
        }),
      )
    })
    return { run }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ProcShape = (typeof Proc)["Service"]
