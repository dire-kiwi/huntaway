import { Context, Effect, FileSystem, Layer, Schedule, Schema } from "effect"
import { ServerConfig } from "../platform/ServerConfig.ts"

export const EXEC_CODE = 75
export const NOT_SUPERVISED = "not started by bin/huntaway, which execs for this server"
export const ONE_SHOT_ARGS: ReadonlyArray<string> = []
export const restartArgs = (args: ReadonlyArray<string>): ReadonlyArray<string> => args.filter((a) => !ONE_SHOT_ARGS.includes(a))
export const shQuote = (s: string) => `'${s.replaceAll("'", `'\\''`)}'`
export const quoted = (s: string) => `"${s.replaceAll('"', '\\"')}"`
export const restartScript = (exe: string, args: ReadonlyArray<string>, env: ReadonlyArray<readonly [string, string]>) =>
  `${[`next=${shQuote(exe)}`, `set -- ${args.map(shQuote).join(" ")}`, ...env.map(([k, v]) => `${k}=${shQuote(v)}; export ${k}`)].join("\n")}\n`

export class ExecFailed extends Schema.TaggedError<ExecFailed, { readonly brand: unique symbol }>()("ExecFailed", {
  exe: Schema.String,
  reason: Schema.String,
}) {
  override get message() {
    return `failed to exec ${this.exe}: ${this.reason}`
  }
}

export interface ExecCall {
  readonly exe: string
  readonly args: ReadonlyArray<string>
  readonly env: ReadonlyArray<readonly [string, string]>
}

const VARIABLE = /^[A-Za-z_][A-Za-z0-9_]*$/

export class Supervisor extends Context.Service<Supervisor>()("huntaway-server/update/Supervisor", {
  make: Effect.gen(function* () {
    const { supervisor } = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    if (supervisor === null) {
      return {
        pid: null,
        started: Effect.void,
        exec: (exe: string, _args: ReadonlyArray<string>, _env: ReadonlyArray<readonly [string, string]>): Effect.Effect<never, ExecFailed> =>
          Effect.fail(new ExecFailed({ exe, reason: NOT_SUPERVISED })),
      }
    }
    const dir = supervisor.file.slice(0, supervisor.file.lastIndexOf("/"))
    yield* Effect.sync(() => process.ppid !== supervisor.pid).pipe(
      Effect.repeat({ schedule: Schedule.spaced("1 second"), until: (gone) => gone }),
      Effect.andThen(Effect.logWarning(`bin/huntaway (${supervisor.pid}) has gone; shutting down`)),
      Effect.andThen(Effect.sync(() => process.kill(process.pid, "SIGTERM"))),
      Effect.forkScoped,
    )
    const exec = Effect.fn("Supervisor.exec")(function* (exe: string, args: ReadonlyArray<string>, env: ReadonlyArray<readonly [string, string]>) {
      const failed = (reason: string) => new ExecFailed({ exe, reason: reason.slice(0, 500) })
      const info = yield* fs.stat(exe).pipe(Effect.mapError((e) => failed(e.message)))
      if (info.type !== "File") return yield* failed("Permission denied (not a file)")
      if ((info.mode & 0o111) === 0) return yield* failed("Permission denied (not executable)")
      const bad = env.find(([k]) => !VARIABLE.test(k))
      if (bad !== undefined) return yield* failed(`${quoted(bad[0])} isn't a variable name`)
      const tmp = `${supervisor.file}.${process.pid}.tmp`
      yield* fs.writeFileString(tmp, restartScript(exe, args, env), { mode: 0o600 }).pipe(
        Effect.andThen(fs.rename(tmp, supervisor.file)),
        Effect.mapError((e) => failed(`writing ${supervisor.file}: ${e.message}`)),
        Effect.tapError(() => fs.remove(tmp, { force: true }).pipe(Effect.ignore)),
      )
      yield* Effect.logInfo(`re-executing ${exe}`)
      return yield* Effect.sync(() => process.exit(EXEC_CODE))
    })
    return {
      pid: supervisor.pid,
      started: fs
        .writeFileString(`${dir}/started`, `${process.pid}\n`)
        .pipe(Effect.catch((e) => Effect.logWarning(`telling bin/huntaway the server is up: ${e.message}`))),
      exec,
    }
  }).pipe(Effect.annotateLogs({ module: "supervisor" })),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly layerTest = (onExec: (call: ExecCall) => Effect.Effect<void>) =>
    Layer.succeed(
      Supervisor,
      Supervisor.of({
        pid: null,
        started: Effect.void,
        exec: (exe, args, env) => Effect.andThen(onExec({ exe, args, env }), Effect.fail(new ExecFailed({ exe, reason: NOT_SUPERVISED }))),
      }),
    )
}
