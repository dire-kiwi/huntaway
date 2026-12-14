import { Duration, Effect, Schema, Stream } from "effect"
import type { PlatformError } from "effect"
import { ChildProcess } from "effect/process"
import type { ChildProcessSpawner } from "effect/process"
import { TaskId } from "@huntaway/contracts"
import { truncate } from "../git/paths.ts"
import { cut } from "./delivery.ts"

export const SINCE_USER_MESSAGE_ENV = "HUNTAWAY_MINUTES_SINCE_USER_MESSAGE"
export const PRECHECK_LIMIT = "120 seconds"
const MAX_PRECHECK_CHARS = 20_000

export class RunStopped extends Schema.TaggedError<RunStopped, { readonly brand: unique symbol }>()("RunStopped", {
  skipped: Schema.Boolean,
  detail: Schema.String,
  task: Schema.NullOr(TaskId),
}) {}

export const skipped = (detail: string) => new RunStopped({ skipped: true, detail, task: null })
export const failed = (detail: string, task: TaskId | null = null) => new RunStopped({ skipped: false, detail, task })

const collect = (s: Stream.Stream<Uint8Array, PlatformError.PlatformError>) =>
  s.pipe(
    Stream.decodeText(),
    Stream.runFold(
      () => "",
      (text, chunk) => (text.length > 4 * MAX_PRECHECK_CHARS ? text : text + chunk),
    ),
  )

export const runPrecheck = (
  spawner: ChildProcessSpawner.ChildProcessSpawner["Service"],
  env: Readonly<Record<string, string | undefined>>,
  command: string,
  cwd: string,
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const handle = yield* spawner
        .spawn(ChildProcess.make("bash", ["-c", command], { cwd, env, extendEnv: true, detached: true, killSignal: "SIGKILL", stdin: "ignore" }))
        .pipe(Effect.mapError((e) => failed(`its precheck failed: ${e.message}`)))
      const ran = yield* Effect.all([collect(handle.stdout), collect(handle.stderr), handle.exitCode], { concurrency: 3 }).pipe(
        Effect.map(([stdout, stderr, code]) => ({ _tag: "Exited", stdout, stderr, code: Number(code) }) as const),
        Effect.catch((e) => Effect.succeed({ _tag: "Signalled", reason: e.message } as const)),
        Effect.timeoutOrElse({ duration: PRECHECK_LIMIT, orElse: () => Effect.succeed({ _tag: "Over" } as const) }),
      )
      if (ran._tag === "Over") {
        yield* handle.kill({ killSignal: "SIGKILL" }).pipe(Effect.ignore)
        return yield* failed(`its precheck failed: it was still running after ${Duration.format(Duration.fromInputUnsafe(PRECHECK_LIMIT))}`)
      }
      if (ran._tag === "Signalled") return yield* failed(`its precheck failed (${ran.reason})`)
      const stdout = ran.stdout.trim()
      const stderr = ran.stderr.trim()
      if (ran.code === 0) return cut(stdout, MAX_PRECHECK_CHARS)
      if (ran.code === 1) {
        const said = stdout || stderr
        return yield* skipped(`Skipped: its precheck found nothing to do (exit 1)${said ? `: ${truncate(said, 2000)}` : ""}`)
      }
      const said = truncate(stderr || stdout, 2000)
      return yield* failed(`its precheck failed (exit status: ${ran.code})${said ? `: ${said}` : ""}`)
    }),
  )
