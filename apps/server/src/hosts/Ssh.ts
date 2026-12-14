import * as NodeSocketServer from "@effect/platform-node/NodeSocketServer"
import { Context, Effect, FileSystem, Layer, Option, Path, Schedule, Schema, Stream } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { HostId, Invalid, Unavailable } from "@huntaway/contracts"
import { DataDir } from "../platform/DataDir.ts"
import { Identity } from "../platform/Identity.ts"
import { Proc, WATCHDOG } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { SshTarget } from "./LinkRepo.ts"

export const SshHostDetails = Schema.Struct({
  info: Schema.Struct({ host_id: HostId, host_name: Schema.String }),
  port: Schema.Int,
  started: Schema.NullOr(Schema.Boolean),
  token: Schema.String,
})
export interface SshHostDetails extends Schema.Schema.Type<typeof SshHostDetails> {}

const DetailsJson = Schema.fromJsonString(SshHostDetails)
const unavailable = (reason: string) => new Unavailable({ what: "ssh", reason })

export const checkTarget = (given: string): string | Invalid => {
  const target = given.trim()
  if (target.startsWith("-")) return new Invalid({ field: "target", reason: "a user@host can't start with -" })
  if (!target.includes("@")) return new Invalid({ field: "target", reason: "enter the target as user@host" })
  return /\s/.test(target) ? new Invalid({ field: "target", reason: "a user@host has no spaces" }) : target
}

export const sshArgs = (dir: string, t: SshTarget, more: ReadonlyArray<string>): ReadonlyArray<string> => {
  if (t.target.trim().startsWith("-")) throw new Error(`the ssh target ${t.target} starts with -`)
  const opts = [
    "IdentitiesOnly=yes",
    "BatchMode=yes",
    "ConnectTimeout=10",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
    `UserKnownHostsFile=${dir}/known_hosts`,
    "StrictHostKeyChecking=accept-new",
  ]
  return ["-i", `${dir}/id_ed25519`, ...opts.flatMap((o) => ["-o", o]), "-p", String(t.ssh_port), t.target, ...more]
}

const text = (stream: Stream.Stream<Uint8Array, unknown>) =>
  stream.pipe(
    Stream.decodeText(),
    Stream.runFold(
      () => "",
      (all, chunk) => all + chunk,
    ),
    Effect.orElseSucceed(() => ""),
  )

export class Ssh extends Context.Service<Ssh>()("huntaway-server/hosts/Ssh", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const dir = path.join((yield* DataDir).root, "ssh")
    const key = path.join(dir, "id_ed25519")
    const identity = yield* Identity
    const config = yield* ServerConfig
    const proc = yield* Proc
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const http = yield* HttpClient.HttpClient

    const publicKey = Effect.gen(function* () {
      if (!(yield* fs.exists(key).pipe(Effect.orElseSucceed(() => false)))) {
        yield* fs.makeDirectory(dir, { recursive: true, mode: 0o700 }).pipe(Effect.mapError((e) => unavailable(e.message)))
        const made = yield* proc
          .run("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-C", `huntaway-hub@${identity.hostName}`, "-f", key])
          .pipe(Effect.mapError(() => unavailable("ssh-keygen not found (the hub needs openssh-client)")))
        if (made.code !== 0) return yield* unavailable(`ssh-keygen failed: ${made.stderr.trim()}`)
      }
      return (yield* fs.readFileString(`${key}.pub`).pipe(Effect.mapError((e) => unavailable(e.message)))).trim()
    })

    const spawn = (args: ReadonlyArray<string>) =>
      spawner
        .spawn(
          ChildProcess.make("bash", ["-c", WATCHDOG, "huntaway-ssh", config.sshBin, ...args], {
            detached: true,
            env: config.agentEnv,
            extendEnv: true,
            stdin: { stream: Stream.never },
          }),
        )
        .pipe(Effect.mapError((e) => unavailable(`couldn't start ssh: ${e.message}`)))

    const freePort = Effect.scoped(
      Effect.map(NodeSocketServer.make({ port: 0, host: "127.0.0.1" }), (s) => (s.address._tag === "UnixPathAddress" ? 0 : s.address.port)),
    ).pipe(Effect.mapError((e) => unavailable(`no free port: ${e.message}`)))

    return {
      publicKey,
      details: Effect.fn("Ssh.details")(function* (t: SshTarget, adding: boolean) {
        yield* publicKey
        const out = yield* Effect.scoped(
          Effect.gen(function* () {
            const child = yield* spawn(sshArgs(dir, t, [adding ? "link" : "ensure"]))
            const [stdout, stderr, code] = yield* Effect.all([text(child.stdout), text(child.stderr), Effect.orElseSucceed(child.exitCode, () => -1)], {
              concurrency: 3,
            })
            return { stdout, stderr, code: Number(code) }
          }),
        ).pipe(Effect.timeoutOrElse({ duration: "60 seconds", orElse: () => Effect.fail(unavailable(`ssh ${t.target} took too long`)) }))
        const line = out.stdout
          .split("\n")
          .toReversed()
          .find((l) => l.trimStart().startsWith("{"))
        if (out.code === 0 && line !== undefined) {
          const parsed = Schema.decodeOption(DetailsJson)(line)
          if (Option.isSome(parsed)) return parsed.value
        }
        const err = out.stderr.trim()
        return yield* unavailable(
          err.includes("Permission denied")
            ? `${t.target} refused the hub's key; add the authorized_keys line shown in Settings → Hosts`
            : `ssh ${t.target} failed: ${err || out.stdout.trim() || `exit ${out.code}`}`,
        )
      }),
      tunnel: Effect.fn("Ssh.tunnel")(function* (t: SshTarget, port: number) {
        const local = yield* freePort
        const child = yield* spawn(sshArgs(dir, t, ["-N", "-o", "ExitOnForwardFailure=yes", "-L", `127.0.0.1:${local}:127.0.0.1:${port}`]))
        const exited = child.exitCode.pipe(
          Effect.map((code) => `ssh exited with ${code}`),
          Effect.orElseSucceed(() => "ssh ended"),
        )
        const up = http.execute(HttpClientRequest.get(`http://127.0.0.1:${local}/api/health`)).pipe(
          Effect.timeout("2 seconds"),
          Effect.retry({ schedule: Schedule.spaced("100 millis"), times: 100 }),
          Effect.mapError(() => unavailable(`the tunnel to ${t.target} didn't come up`)),
        )
        yield* Effect.raceFirst(
          up,
          Effect.flatMap(exited, (why) => Effect.fail(unavailable(why))),
        )
        return { port: local, exited }
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
