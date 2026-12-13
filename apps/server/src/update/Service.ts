import { Context, Effect, FileSystem, Layer, Schedule, Schema } from "effect"
import { Unavailable } from "@huntaway/contracts"
import type { ServiceStatus } from "@huntaway/contracts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { JobFailed, Restarts } from "./Restarts.ts"
import { quoted, restartArgs, shQuote, Supervisor } from "./Supervisor.ts"
import { Systemd } from "./Systemd.ts"

export class ServiceFailed extends Schema.TaggedError<ServiceFailed, { readonly brand: unique symbol }>()("ServiceFailed", { reason: Schema.String }) {}
export const unitName = (port: number) => `huntaway-${port}.service`
export const unitDir = (configHome: string) => `${configHome}/systemd/user`

export const serviceOf = (cgroup: string): { readonly unit: string; readonly user: boolean } | null => {
  const lines = cgroup.split("\n")
  const line = lines.find((l) => l.startsWith("0::")) ?? lines.find((l) => l.includes(":name=systemd:"))
  if (line === undefined) return null
  const path = line.slice(line.indexOf(":", line.indexOf(":") + 1) + 1)
  const last = path.split("/").pop() ?? ""
  return last.endsWith(".service") ? { unit: last, user: /\/user@\d+\.service\//.test(path) } : null
}

const ONCE = new Set(
  "HUNTAWAY_EXE HUNTAWAY_RESTART_FILE HUNTAWAY_SUPERVISOR_PID HUNTAWAY_SERVE_SIGNALS HUNTAWAY_MALLOC_MMAP HUNTAWAY_BUNDLED_SERVER HUNTAWAY_SKIP_DB_BACKUP_ONCE".split(
    " ",
  ),
)

export const keptEnv = (env: ReadonlyArray<readonly [string, string]>): ReadonlyArray<readonly [string, string]> =>
  env.filter(([k]) => k.startsWith("HUNTAWAY_") && !ONCE.has(k) && !k.startsWith("HUNTAWAY_DESKTOP_")).toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))

export interface Spec {
  readonly exe: string
  readonly args: ReadonlyArray<string>
  readonly env: ReadonlyArray<readonly [string, string]>
  readonly shell: string
  readonly port: number
  readonly cwd: string
}

export const withPort = (args: ReadonlyArray<string>, port: number): ReadonlyArray<string> => {
  const out: Array<string> = []
  for (let i = 0; i < args.length; i++) {
    const a = args[i] ?? ""
    if (a === "--port") i++
    else if (!a.startsWith("--port=")) out.push(a)
  }
  return [...out, "--port", String(port)]
}

export const thisServer = (config: ServerConfig["Service"], exe: string, port: number): Spec => {
  const args = restartArgs(config.args)
  return {
    exe: config.bundledServer ?? exe,
    args: withPort(args[0] === "serve" ? args : ["serve", ...args], port),
    env: keptEnv(config.huntawayEnv),
    shell: config.loginShell,
    port,
    cwd: config.cwd,
  }
}

const unitQuote = (s: string, dollar: boolean) => {
  const q = s.replaceAll("\\", "\\\\").replaceAll('"', '\\"').replaceAll("%", "%%")
  return `"${dollar ? q.replaceAll("$", () => "$$") : q}"`
}

export const unitText = (spec: Spec): { readonly text: string } | { readonly refused: string } => {
  const bad = [spec.exe, spec.shell, spec.cwd, ...spec.args, ...spec.env.flat()].find((s) => /[\n\r\0]/.test(s))
  if (bad !== undefined) return { refused: `${quoted(bad)} can't go in a unit file` }
  const command = `exec ${[spec.exe, ...spec.args].map(shQuote).join(" ")}`
  return {
    text: [
      "# Written by Huntaway (a host's page in Settings → Hosts, or `huntaway install-service`).",
      "[Unit]",
      `Description=Huntaway host on port ${spec.port}`,
      "",
      "[Service]",
      ...spec.env.map(([k, v]) => `Environment=${unitQuote(`${k}=${v}`, false)}`),
      `WorkingDirectory=-${spec.cwd.replaceAll("%", "%%")}`,
      `ExecStart=${unitQuote(spec.shell, true)} -lc ${unitQuote(command, true)}`,
      "Restart=on-failure",
      "RestartSec=5",
      "KillMode=process",
      "",
      "[Install]",
      "WantedBy=default.target",
      "",
    ].join("\n"),
  }
}

const UNAVAILABLE = "this machine doesn't run systemd, so it can't run the host as a user service"
const available = Effect.gen(function* () {
  return (yield* ServerConfig).desktopVersion === null && (yield* (yield* Systemd).booted)
})
const runCtl = (args: ReadonlyArray<string>, emptyOk = false) =>
  Effect.flatMap(Systemd, (systemd) =>
    Effect.flatMap(systemd.systemctl(args), (o) =>
      o.success
        ? Effect.void
        : Effect.fail(new ServiceFailed({ reason: `systemctl --user ${args.join(" ")} failed${emptyOk || o.out !== "" ? `: ${o.out}` : ""}` })),
    ),
  )

export const statusOf = (port: number) =>
  Effect.gen(function* () {
    if (!(yield* available)) return null
    const config = yield* ServerConfig
    const systemd = yield* Systemd
    const fs = yield* FileSystem.FileSystem
    const unit = unitName(port)
    const dir = unitDir(config.configHome)
    const own = serviceOf((yield* systemd.cgroup) ?? "")
    const running = own !== null && own.user && own.unit === unit
    const exists = (p: string) => fs.exists(p).pipe(Effect.orElseSucceed(() => false))
    return {
      unit,
      path: `${dir}/${unit}`,
      installed: yield* exists(`${dir}/${unit}`),
      enabled: yield* exists(`${dir}/default.target.wants/${unit}`),
      running,
      other: own === null || running ? null : own.user ? own.unit : `${own.unit} (system)`,
      linger: yield* systemd.lingering(config.user),
      user: config.user,
    } satisfies ServiceStatus
  })

export const install = (spec: Spec, say: (line: string) => Effect.Effect<void>) =>
  Effect.gen(function* () {
    if (!(yield* available)) return yield* new ServiceFailed({ reason: UNAVAILABLE })
    const config = yield* ServerConfig
    const systemd = yield* Systemd
    const fs = yield* FileSystem.FileSystem
    const unit = unitName(spec.port)
    const dir = unitDir(config.configHome)
    const path = `${dir}/${unit}`
    const text = unitText(spec)
    if ("refused" in text) return yield* new ServiceFailed({ reason: text.refused })
    const tmp = `${path}.${process.pid}.tmp`
    yield* fs.makeDirectory(dir, { recursive: true }).pipe(
      Effect.andThen(fs.writeFileString(tmp, text.text, { mode: 0o600 })),
      Effect.andThen(fs.chmod(tmp, 0o600)),
      Effect.andThen(fs.rename(tmp, path)),
      Effect.tapError(() => fs.remove(tmp, { force: true }).pipe(Effect.ignore)),
      Effect.mapError((e) => new ServiceFailed({ reason: `writing ${path}: ${e.message}` })),
    )
    yield* say(`wrote ${path}`)
    if (!(yield* systemd.lingering(config.user))) {
      const o = yield* systemd.loginctl(["enable-linger"])
      yield* say(
        o.success
          ? `turned lingering on for ${config.user}, so the service starts at boot`
          : `couldn't turn lingering on (${o.out}), so the service starts when ${config.user} logs in; \`sudo loginctl enable-linger ${config.user}\` starts it at boot`,
      )
    }
    yield* runCtl(["daemon-reload"]).pipe(Effect.retry({ schedule: Schedule.spaced("250 millis"), times: 20 }))
    yield* runCtl(["enable", unit])
    yield* say(`enabled ${unit}`)
    return (yield* statusOf(spec.port)) ?? (yield* new ServiceFailed({ reason: UNAVAILABLE }))
  })

export const installFromCli = (spec: Spec, listening: Effect.Effect<boolean>, say: (line: string) => Effect.Effect<void>) =>
  Effect.gen(function* () {
    const status = yield* install(spec, say)
    const start = (verb: "start" | "restart") => Effect.andThen(runCtl([verb, status.unit], true), say(`${verb}ed ${status.unit}`))
    if ((yield* (yield* Systemd).systemctl(["is-active", status.unit])).success) yield* start("restart")
    else if (yield* listening)
      return yield* say(
        `A host is running on port ${spec.port} already, so ${status.unit} isn't started: stop that one, then run \`systemctl --user start ${status.unit}\`.`,
      )
    else yield* start("start")
    return yield* say(`Its log: journalctl --user -u ${status.unit}`)
  })

const unavail = (reason: string) => new Unavailable({ what: "service", reason })

export class Service extends Context.Service<Service>()("huntaway-server/update/Service", {
  make: Effect.gen(function* () {
    const context = yield* Effect.context<ServerConfig | Systemd | FileSystem.FileSystem>()
    const config = yield* ServerConfig
    const restarts = yield* Restarts
    const supervisor = yield* Supervisor
    const systemd = yield* Systemd
    const port = config.port
    const installAndSwitch = Effect.gen(function* () {
      if (!(yield* available)) return yield* unavail(UNAVAILABLE)
      if (supervisor.pid === null || config.exe === null)
        return yield* unavail("this server wasn't started by bin/huntaway, so it can't hand over to a service")
      if (port === 0) return yield* unavail("this server listens on a port picked at random: start it with --port N first")
      const pid = supervisor.pid
      const spec = thisServer(config, config.exe, port)
      return yield* restarts.begin(
        Effect.gen(function* () {
          const status = yield* install(spec, restarts.log).pipe(Effect.mapError((e) => new JobFailed({ reason: e.reason })))
          yield* restarts.phase("restarting")
          yield* Effect.sleep("300 millis")
          yield* systemd.handOver(status.unit, status.running ? "restart" : "start", pid)
        }).pipe(Effect.provideContext(context)),
      )
    }).pipe(Effect.provideContext(context))
    return { status: port === 0 ? Effect.succeed(null) : statusOf(port).pipe(Effect.provideContext(context)), installAndSwitch }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
