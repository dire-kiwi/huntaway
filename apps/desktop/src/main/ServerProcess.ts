import { Deferred, Effect, Exit, Fiber, Option, Ref, Schema, Scope, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { StartupStep } from "@huntaway/contracts"
import { BackupFailure, StartFailed } from "./fallback.ts"

const ReadyLine = Schema.fromJsonString(Schema.Struct({ port: Schema.Finite, token: Schema.NullOr(Schema.String) }))
const BackupLine = Schema.fromJsonString(BackupFailure)
const ProgressLine = Schema.fromJsonString(StartupStep)
const DRAIN = "500 millis"

export interface ServerCommand {
  readonly bin: string
  readonly args: ReadonlyArray<string>
  readonly env: Readonly<Record<string, string | undefined>>
}

export interface ServerHandle {
  readonly pid: number
  readonly ready: Deferred.Deferred<string | null>
  readonly exited: Deferred.Deferred<number | null>
  readonly backup: Ref.Ref<BackupFailure | null>
  readonly stop: Effect.Effect<void>
}

const taggedLine = <A>(line: string, prefix: string, schema: Schema.Decoder<A>, anywhere = true): Effect.Effect<Option.Option<A>> => {
  const at = anywhere ? line.indexOf(prefix) : line.startsWith(prefix) ? 0 : -1
  return at < 0 ? Effect.succeedNone : Schema.decodeEffect(schema)(line.slice(at + prefix.length).trim()).pipe(Effect.option)
}

export const readyToken = (line: string) =>
  Effect.map(
    taggedLine(line, "HUNTAWAY_READY ", ReadyLine),
    Option.map((r) => r.token),
  )
export const backupFailure = (line: string) => taggedLine(line, "HUNTAWAY_BACKUP_FAILED ", BackupLine)
export const startupStep = (line: string) => taggedLine(line, "HUNTAWAY_PROGRESS ", ProgressLine, false)
export const protocolLine = (line: string): boolean => line.includes("HUNTAWAY_READY ") || line.startsWith("HUNTAWAY_PROGRESS ")

export const spawnServer = Effect.fn("spawnServer")(function* (
  command: ServerCommand,
  onLine: (stream: "stdout" | "stderr", line: string) => Effect.Effect<void>,
) {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
  const scope = yield* Scope.make()
  const handle = yield* spawner
    .spawn(
      ChildProcess.make(command.bin, command.args, {
        env: command.env,
        extendEnv: true,
        detached: false,
        stdin: "ignore",
        killSignal: "SIGTERM",
        forceKillAfter: "10 seconds",
      }),
    )
    .pipe(
      Scope.provide(scope),
      Effect.catch((error) =>
        Scope.close(scope, Exit.void).pipe(Effect.andThen(Effect.fail(new StartFailed({ message: error.message, early: true, backup: null })))),
      ),
    )
  const ready = yield* Deferred.make<string | null>()
  const exited = yield* Deferred.make<number | null>()
  const backup = yield* Ref.make<BackupFailure | null>(null)

  const lines = (stream: "stdout" | "stderr", bytes: Stream.Stream<Uint8Array, unknown>) =>
    bytes.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.runForEach((line) =>
        Effect.gen(function* () {
          yield* onLine(stream, line)
          if (stream !== "stdout") return
          const token = yield* readyToken(line)
          if (Option.isSome(token)) yield* Deferred.succeed(ready, token.value)
          const failure = yield* backupFailure(line)
          if (Option.isSome(failure)) yield* Ref.set(backup, failure.value)
        }),
      ),
      Effect.ignore,
    )
  const output = yield* Effect.all([lines("stdout", handle.stdout), lines("stderr", handle.stderr)], { concurrency: 2, discard: true }).pipe(
    Effect.forkIn(scope),
  )
  yield* handle.exitCode.pipe(
    Effect.map((code): number | null => Number(code)),
    Effect.orElseSucceed(() => null),
    Effect.tap(() => Fiber.join(output).pipe(Effect.timeoutOption(DRAIN))),
    Effect.flatMap((code) => Deferred.succeed(exited, code)),
    Effect.forkIn(scope),
  )
  return { pid: Number(handle.pid), ready, exited, backup, stop: Scope.close(scope, Exit.void) } satisfies ServerHandle
})
