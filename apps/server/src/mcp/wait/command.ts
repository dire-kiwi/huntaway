import { Effect, Fiber, Ref, Stream } from "effect"
import type { Scope } from "effect"
import { ChildProcess } from "effect/process"
import type { ChildProcessSpawner } from "effect/process"
import { ToolError } from "../tool.ts"

export const OUTPUT_MAX = 4000
export const LAUNCH = `exec 3<&0 </dev/null 2>&1; (read -r _ <&3; kill -KILL 0) & exec 3<&-; exec bash -c "$1"`

interface Tail {
  readonly bytes: Uint8Array
  readonly total: number
}

const append = (t: Tail, chunk: Uint8Array): Tail => {
  const joined = new Uint8Array(t.bytes.length + chunk.length)
  joined.set(t.bytes)
  joined.set(chunk, t.bytes.length)
  return { bytes: joined.length > OUTPUT_MAX ? joined.slice(joined.length - OUTPUT_MAX) : joined, total: t.total + chunk.length }
}

export const tailText = (t: Tail): string => {
  const out = new TextDecoder().decode(t.bytes)
  return t.total > OUTPUT_MAX ? `… [${t.total - OUTPUT_MAX} bytes before this]\n${out}` : out
}

export interface RunningCommand {
  readonly exited: Effect.Effect<{ readonly code: number | null; readonly output: string }>
  readonly soFar: Effect.Effect<string>
}

export const startCommand = Effect.fnUntraced(function* (
  spawner: ChildProcessSpawner.ChildProcessSpawner["Service"],
  command: string,
  cwd: string,
  env: Readonly<Record<string, string | undefined>>,
): Effect.fn.Return<RunningCommand, ToolError, Scope.Scope> {
  const handle = yield* spawner
    .spawn(
      ChildProcess.make("bash", ["-c", LAUNCH, "issue-agent-wait", command], {
        cwd,
        env,
        extendEnv: true,
        detached: true,
        killSignal: "SIGKILL",
        stdin: "pipe",
        stdout: "pipe",
        stderr: "ignore",
      }),
    )
    .pipe(Effect.mapError((e) => ToolError.other(`running the command in ${cwd}: ${e.message}`)))
  const tail = yield* Ref.make<Tail>({ bytes: new Uint8Array(0), total: 0 })
  const reading = yield* handle.stdout.pipe(
    Stream.runForEach((chunk) => Ref.update(tail, (t) => append(t, chunk))),
    Effect.ignore,
    Effect.forkScoped,
  )
  return {
    exited: Effect.gen(function* () {
      const code = yield* handle.exitCode.pipe(
        Effect.map((c): number | null => Number(c)),
        Effect.orElseSucceed(() => null),
      )
      yield* Effect.ignore(handle.kill({ killSignal: "SIGKILL" }))
      yield* Fiber.await(reading)
      return { code, output: tailText(yield* Ref.get(tail)) }
    }),
    soFar: Effect.map(Ref.get(tail), tailText),
  }
})
