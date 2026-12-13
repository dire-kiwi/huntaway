import { Context, Effect, FileSystem, Layer, Option } from "effect"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"

export interface CtlResult {
  readonly success: boolean
  readonly out: string
}

export class Systemd extends Context.Service<Systemd>()("huntaway-server/update/Systemd", {
  make: Effect.gen(function* () {
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const config = yield* ServerConfig
    const env: Record<string, string> = config.runtimeDir === null ? {} : { XDG_RUNTIME_DIR: config.runtimeDir }
    const ctl = (program: string, args: ReadonlyArray<string>): Effect.Effect<CtlResult> =>
      proc.run(program, args, { env, timeout: "30 seconds" }).pipe(
        Effect.map((r) => ({ success: r.code === 0, out: (r.stderr.trim() || r.stdout.trim()).slice(0, 2000) })),
        Effect.catch((e) => Effect.succeed({ success: false, out: e.reason })),
      )
    const exists = (path: string) => fs.exists(path).pipe(Effect.orElseSucceed(() => false))
    const detached = (script: string, args: ReadonlyArray<string>) =>
      proc.run("sh", ["-c", `setsid sh -c "$0" "$@" </dev/null >/dev/null 2>&1 &`, script, ...args], { env }).pipe(Effect.ignore)
    return {
      booted: process.platform === "linux" ? exists("/run/systemd/system") : Effect.succeed(false),
      systemctl: (args: ReadonlyArray<string>) => ctl("systemctl", ["--user", ...args]),
      loginctl: (args: ReadonlyArray<string>) => ctl("loginctl", args),
      cgroup: fs.readFileString("/proc/self/cgroup").pipe(Effect.option, Effect.map(Option.getOrNull)),
      lingering: (user: string) => exists(`/var/lib/systemd/linger/${user}`),
      handOver: (unit: string, how: "start" | "restart", pid: number) =>
        how === "restart"
          ? detached(`exec systemctl --user restart "$1"`, [unit])
          : detached(`i=0; while kill -0 "$1" 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done; exec systemctl --user start "$2"`, [
              String(pid),
              unit,
            ]).pipe(Effect.andThen(Effect.sync(() => process.kill(pid, "SIGTERM")))),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)

  static readonly layerTest = (options: {
    readonly booted: boolean
    readonly cgroup?: string | null
    readonly lingering?: boolean
    readonly answer?: (program: "systemctl" | "loginctl", args: ReadonlyArray<string>) => CtlResult
    readonly called?: (line: string) => void
  }) => {
    const fake = (program: "systemctl" | "loginctl", args: ReadonlyArray<string>) =>
      Effect.sync(() => {
        options.called?.(`${program} ${args.join(" ")}`)
        return options.answer?.(program, args) ?? { success: true, out: "" }
      })
    return Layer.succeed(
      Systemd,
      Systemd.of({
        booted: Effect.succeed(options.booted),
        systemctl: (args) => fake("systemctl", ["--user", ...args]),
        loginctl: (args) => fake("loginctl", args),
        cgroup: Effect.succeed(options.cgroup ?? null),
        lingering: () => Effect.succeed(options.lingering ?? false),
        handOver: (unit, how, pid) => Effect.sync(() => options.called?.(`hand over: ${how} ${unit} after ${pid}`)),
      }),
    )
  }
}
