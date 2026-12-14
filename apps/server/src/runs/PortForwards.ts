import { Context, DateTime, Deferred, Effect, Fiber, FiberMap, Layer, Option, Ref, Schema, Stream } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { SqlClient } from "effect/sql"
import { Invalid, NotFound, TaskId, Timestamp, Unavailable } from "@huntaway/contracts"
import type { PortForward, TaskServer } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { KeyedLock } from "../platform/KeyedLock.ts"
import { Proc, WATCHDOG } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { onLocalhost, sharedSince } from "./devServers/proc.ts"

export const START_TIMEOUT = "30 seconds"
export const CHECK_EVERY = "5 seconds"
const ASK_TIMEOUT = "10 seconds"
const STDERR_KEPT = 2000

const unavailable = (reason: string) => new Unavailable({ what: "tailcat", reason })
const ListenJson = Schema.fromJsonString(Schema.Struct({ listenAddr: Schema.String }))

export const listenAddressOf = (line: string): string | null => {
  const parsed = Schema.decodeOption(ListenJson)(line.trim())
  return Option.isSome(parsed) && /^tc[A-Za-z0-9_-]+$/.test(parsed.value.listenAddr) ? parsed.value.listenAddr : null
}

export const whyNotStarted = (code: number | null, stderr: string, bin: string): string => {
  if (code === 127) return `tailcat isn't installed on this host (looked for ${bin}): see https://tailscale.com/tailcat`
  const last =
    stderr
      .split("\n")
      .map((l) => l.replace(/^#\s*/, "").trim())
      .findLast((l) => l !== "") ?? ""
  return last === "" ? `tailcat stopped${code === null ? "" : ` with exit code ${code}`} before it printed an address` : `tailcat: ${last}`
}

export const serveTarget = (port: number, address: string): string =>
  onLocalhost(address) ? String(port) : `${port}:${address.includes(":") ? `[${address}]` : address}:${port}`

export const hasMappings = (help: string): boolean => /\bport mappings?\b/i.test(help)

const marked =
  (since: Timestamp) =>
  (s: TaskServer): TaskServer =>
    s.forwarded === since ? s : sharedSince(s, since)
const unmarked =
  (since?: Timestamp) =>
  (s: TaskServer): TaskServer =>
    s.forwarded === undefined || (since !== undefined && s.forwarded !== since) ? s : sharedSince(s, undefined)

const rewriter = Effect.gen(function* () {
  const db = yield* Db
  const tasks = yield* TaskRepo
  const events = yield* Events
  return (task: TaskId, port: number | null, f: (s: TaskServer) => TaskServer) =>
    db.tx(
      Effect.gen(function* () {
        const row = yield* tasks.get(task)
        if (row === null) return
        const servers = row.servers.map((s) => (port === null || s.port === port ? f(s) : s))
        if (servers.every((s, i) => s === row.servers[i])) return
        yield* tasks.write(task, { servers }, Timestamp.make(DateTime.formatIso(yield* DateTime.now)))
        const after = yield* tasks.get(task)
        if (after !== null) yield* events.emit({ type: "task", task: after })
      }),
    )
})

export class PortForwards extends Context.Service<PortForwards>()("huntaway-server/runs/PortForwards", {
  make: Effect.gen(function* () {
    const tasks = yield* TaskRepo
    const config = yield* ServerConfig
    const shownAs = yield* rewriter
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const locks = yield* KeyedLock
    const proc = yield* Proc
    const shared = yield* Ref.make<ReadonlyMap<string, PortForward>>(new Map())
    const shares = yield* FiberMap.make<string>()

    const listed = (task: TaskId, port: number) => Effect.map(tasks.get(task), (row) => row !== null && row.servers.some((s) => s.port === port))

    const ask = (args: ReadonlyArray<string>) =>
      proc.run(config.tailcatBin, args, { env: config.agentEnv, timeout: ASK_TIMEOUT }).pipe(
        Effect.mapError((e) =>
          unavailable(e.reason.startsWith("NotFound") ? whyNotStarted(127, "", config.tailcatBin) : `tailcat ${args.join(" ")}: ${e.reason}`),
        ),
        Effect.map((r) => r.stdout),
      )

    const targetOf = Effect.fn("PortForwards.targetOf")(function* (port: number, address: string) {
      const target = serveTarget(port, address)
      if (target === String(port) || hasMappings(yield* ask(["serve", "--help"]))) return target
      const version = (yield* ask(["version"]).pipe(Effect.orElseSucceed(() => ""))).trim()
      return yield* unavailable(`listens only on ${address}; tailcat ${version === "" ? "here" : version} can only share servers on localhost`)
    })

    const share = (task: TaskId, port: number, target: string, key: string, ready: Deferred.Deferred<PortForward, Unavailable>) =>
      Effect.scoped(
        Effect.gen(function* () {
          const child = yield* spawner
            .spawn(
              ChildProcess.make("bash", ["-c", WATCHDOG, "huntaway-tailcat", config.tailcatBin, "--json", "serve", "--key=new", target], {
                detached: true,
                env: config.agentEnv,
                extendEnv: true,
                stdin: { stream: Stream.never },
              }),
            )
            .pipe(Effect.mapError((e) => unavailable(`couldn't start tailcat: ${e.message}`)))
          const stderr = yield* Ref.make("")
          const reading = yield* Effect.forkScoped(
            child.stderr.pipe(
              Stream.decodeText(),
              Stream.runForEach((text) => Ref.update(stderr, (s) => (s + text).slice(-STDERR_KEPT))),
              Effect.ignore,
            ),
          )
          const address = yield* child.stdout.pipe(
            Stream.decodeText(),
            Stream.splitLines,
            Stream.map(listenAddressOf),
            Stream.filter((a) => a !== null),
            Stream.runHead,
            Effect.orElseSucceed(() => Option.none<string>()),
          )
          if (Option.isNone(address)) {
            const code = yield* child.exitCode.pipe(
              Effect.map(Number),
              Effect.orElseSucceed(() => null),
            )
            yield* Fiber.await(reading)
            return yield* unavailable(whyNotStarted(code, yield* Ref.get(stderr), config.tailcatBin))
          }
          const since = Timestamp.make(DateTime.formatIso(yield* DateTime.now))
          const made: PortForward = { address: address.value, port, since }
          yield* Ref.update(shared, (m) => new Map([...m, [key, made]]))
          const forget = Ref.update(shared, (m) => new Map([...m].filter(([k]) => k !== key)))
          yield* Effect.addFinalizer(() => Effect.andThen(forget, shownAs(task, port, unmarked(since))))
          yield* shownAs(task, port, marked(since))
          yield* Deferred.succeed(ready, made)
          yield* Effect.logInfo(`task ${task}: sharing its server on port ${port} with tailcat`)
          const gone = Effect.gen(function* () {
            while (true) {
              yield* Effect.sleep(CHECK_EVERY)
              if (!(yield* listed(task, port))) return "its server is gone"
              yield* shownAs(task, port, marked(since))
            }
          })
          const exited = child.exitCode.pipe(
            Effect.map((code) => `tailcat exited with ${code}`),
            Effect.orElseSucceed(() => "tailcat ended"),
          )
          const why = yield* Effect.raceFirst(gone, exited)
          return yield* Effect.logInfo(`task ${task}: no longer sharing port ${port}: ${why}`)
        }),
      ).pipe(
        Effect.tapError((e) => Deferred.fail(ready, e)),
        Effect.catchCause((cause) => Effect.logWarning(`task ${task}: sharing port ${port} with tailcat`, cause)),
        Effect.ensuring(
          Effect.andThen(
            Ref.update(shared, (m) => new Map([...m].filter(([k]) => k !== key))),
            Deferred.fail(ready, unavailable("tailcat stopped")),
          ),
        ),
      )

    return {
      forward: Effect.fn("PortForwards.forward")(function* (task: TaskId, port: number) {
        if (!Number.isInteger(port) || port <= 0 || port > 65535) return yield* new Invalid({ field: "port", reason: "bad port" })
        const row = yield* tasks.get(task)
        if (row === null) return yield* new TaskNotFound({ id: task })
        const server = row.servers.find((s) => s.port === port)
        if (server === undefined) return yield* new NotFound({ what: "server", id: String(port) })
        const key = `${task}:${port}`
        return yield* locks.withLock(["forward", key])(
          Effect.gen(function* () {
            const have = (yield* Ref.get(shared)).get(key)
            if (have !== undefined) {
              if (have.since !== undefined) yield* shownAs(task, port, marked(have.since))
              return have
            }
            const target = yield* targetOf(port, server.address)
            const ready = yield* Deferred.make<PortForward, Unavailable>()
            yield* FiberMap.run(shares, key, share(task, port, target, key, ready))
            return yield* Deferred.await(ready).pipe(
              Effect.timeoutOrElse({
                duration: START_TIMEOUT,
                orElse: () => Effect.andThen(FiberMap.remove(shares, key), Effect.fail(unavailable("tailcat didn't print an address in time"))),
              }),
            )
          }),
        )
      }),
    }
  }).pipe(Effect.annotateLogs({ module: "servers" })),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly reset = Layer.effectDiscard(
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient
      const rewrite = yield* rewriter
      const rows = yield* sql<{ readonly id: string }>`SELECT id FROM tasks WHERE servers LIKE '%"forwarded"%'`.pipe(Effect.orDie)
      for (const r of rows) yield* rewrite(TaskId.make(r.id), null, unmarked())
    }),
  )
}
