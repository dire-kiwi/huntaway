import {
  Clock,
  Config,
  Context,
  Deferred,
  Duration,
  Effect,
  Exit,
  Fiber,
  FiberHandle,
  FileSystem,
  Layer,
  Option,
  Queue,
  Ref,
  Schema,
  Scope,
  Semaphore,
  Stream,
} from "effect"
import type { Cause } from "effect"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import type { DesktopDriverStatus } from "@huntaway/contracts"
import { nowTimestamp, toJson } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { CuaResult, isRecord, isVersion, LOCKERS, newestFirst, SESSION_VARS, sessionEnv, sessionKind } from "./cua.ts"
import type { Env } from "./cua.ts"

export class DriverError extends Schema.TaggedError<DriverError, { readonly brand: unique symbol }>()("DriverError", { reason: Schema.String }) {}
export const IDLE: Duration.Input = "10 minutes"
export const CALL: Duration.Input = "120 seconds"
const START: Duration.Input = "30 seconds"
const STOP_GRACE: Duration.Input = "5 seconds"
const LOCK_CACHE_MS = 2000

export type DriverSource = "env" | "installed" | "path"
export type Found = { readonly path: string; readonly source: DriverSource; readonly version: string | null }
export type DriverStatus = Omit<DesktopDriverStatus, "stderr">
type DriverProc = {
  readonly request: (method: string, params: unknown, timeout: Duration.Input, what: string) => Effect.Effect<unknown, DriverError>
  readonly notify: (method: string, params?: unknown) => Effect.Effect<void>
  readonly close: Effect.Effect<void>
  readonly stderr: Effect.Effect<string>
  readonly exited: Effect.Effect<string>
}
type Running = { readonly proc: DriverProc; readonly scope: Scope.Closeable; readonly tools: ReadonlyMap<string, ReadonlySet<string>>; readonly env: Env }
type State = { readonly running: Running | null; readonly status: DriverStatus; readonly generation: number }

const STOPPED: DriverStatus = { state: "stopped", version: null, error: null, started_at: null, last_call_at: null, tools: 0 }
const Json = Schema.fromJsonString(Schema.Unknown)
const parseJson = Schema.decodeUnknownOption(Json)
const encodeJson = Schema.encodeOption(Json)
const encoder = new TextEncoder()
const decodeTools = Schema.decodeUnknownOption(
  Schema.Struct({
    tools: Schema.optional(
      Schema.Array(
        Schema.Struct({
          name: Schema.String,
          inputSchema: Schema.optional(Schema.Struct({ properties: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)) })),
        }),
      ),
    ),
  }),
)
const decodeInit = Schema.decodeUnknownOption(Schema.Struct({ serverInfo: Schema.optional(Schema.Struct({ version: Schema.optional(Schema.String) })) }))
const decodeResult = Schema.decodeUnknownOption(CuaResult)
const withStderr = (why: string, stderr: string) =>
  stderr.trim() === "" ? `Cua Driver ${why}` : `Cua Driver ${why}: ${stderr.trim().split("\n").slice(-3).join(" / ")}`

export class CuaDriver extends Context.Service<CuaDriver>()("huntaway-server/desktop/CuaDriver", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const proc = yield* Proc
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const layerScope = yield* Effect.scope
    const idle = yield* FiberHandle.make<void, never>()
    const starting = yield* Semaphore.make(1)
    const state = yield* Ref.make<State>({ running: null, status: STOPPED, generation: 0 })
    const lockCache = yield* Ref.make<{ readonly at: number; readonly locked: boolean | null } | null>(null)
    const installRoot = (yield* DataDir).file("cua-driver")
    const platform = process.platform
    const given = config.desktopLocked

    const startDriver = Effect.fnUntraced(function* (path: string, env: Env): Effect.fn.Return<DriverProc, never, Scope.Scope> {
      const writes = yield* Queue.unbounded<Uint8Array, Cause.Done>()
      const pending = yield* Ref.make<ReadonlyMap<number, Deferred.Deferred<unknown, DriverError>>>(new Map())
      const nextId = yield* Ref.make(1)
      const status = yield* Ref.make<string | null>(null)
      const errText = yield* Ref.make("")
      const exit = yield* Deferred.make<string>()
      const ended = Effect.fnUntraced(function* (why: string) {
        if ((yield* Ref.get(status)) !== null) return
        yield* Ref.set(status, why)
        const said = withStderr(why, yield* Ref.get(errText))
        for (const p of (yield* Ref.getAndSet(pending, new Map())).values()) yield* Deferred.fail(p, new DriverError({ reason: said }))
        yield* Queue.end(writes)
        yield* Deferred.succeed(exit, why)
      })
      const spawned = yield* spawner
        .spawn(
          ChildProcess.make(path, ["mcp"], {
            env: { ...env },
            extendEnv: true,
            detached: false,
            killSignal: "SIGKILL",
            stdin: { stream: Stream.fromQueue(writes), endOnDone: true },
            stdout: "pipe",
            stderr: "pipe",
          }),
        )
        .pipe(Effect.result)
      if (spawned._tag === "Failure") yield* ended(`couldn't start (${spawned.failure.message})`)
      else {
        const handle = spawned.success
        const onLine = Effect.fnUntraced(function* (line: string) {
          const v = Option.getOrUndefined(parseJson(line))
          if (!isRecord(v) || "method" in v || typeof v["id"] !== "number") return
          const id = v["id"]
          const p = (yield* Ref.get(pending)).get(id)
          if (p === undefined) return
          yield* Ref.update(pending, (m) => new Map([...m].filter(([k]) => k !== id)))
          const err = v["error"]
          if (err !== undefined && err !== null)
            yield* Deferred.fail(
              p,
              new DriverError({
                reason: isRecord(err) && typeof err["message"] === "string" ? err["message"] : (Option.getOrNull(encodeJson(err)) ?? "error"),
              }),
            )
          else yield* Deferred.succeed(p, v["result"] ?? null)
        })
        const reader = yield* handle.stdout.pipe(Stream.decodeText(), Stream.splitLines, Stream.runForEach(onLine), Effect.ignore, Effect.forkScoped)
        const errors = yield* handle.stderr.pipe(
          Stream.decodeText(),
          Stream.runForEach((c) => Ref.update(errText, (a) => (a + c).slice(-4000))),
          Effect.ignore,
          Effect.forkScoped,
        )
        yield* handle.exitCode.pipe(
          Effect.map((code) => `exited (${Number(code)})`),
          Effect.catch((e) => Effect.succeed(`stopped (${/signal: '?([A-Z0-9]+)'?/u.exec(e.message)?.[1] ?? e.message})`)),
          Effect.flatMap((why) => Effect.andThen(Fiber.await(reader), Effect.andThen(Fiber.await(errors), ended(why)))),
          Effect.forkScoped,
        )
        yield* Effect.addFinalizer(() => Effect.andThen(Queue.end(writes), Effect.andThen(Fiber.interrupt(reader), Fiber.interrupt(errors))))
      }
      const write = (value: unknown) =>
        Effect.gen(function* () {
          if ((yield* Ref.get(status)) === null) yield* Queue.offer(writes, encoder.encode(`${yield* toJson(value)}\n`))
        })
      return {
        request: (method, params, timeout, what) =>
          Effect.gen(function* () {
            const gone = yield* Ref.get(status)
            if (gone !== null) return yield* new DriverError({ reason: withStderr(gone, yield* Ref.get(errText)) })
            const done = yield* Deferred.make<unknown, DriverError>()
            const id = yield* Ref.getAndUpdate(nextId, (n) => n + 1)
            yield* Ref.update(pending, (m) => new Map([...m, [id, done]]))
            yield* write({ jsonrpc: "2.0", id, method, params })
            return yield* Deferred.await(done).pipe(
              Effect.timeoutOrElse({
                duration: timeout,
                orElse: () =>
                  Ref.update(pending, (m) => new Map([...m].filter(([k]) => k !== id))).pipe(
                    Effect.andThen(
                      Effect.fail(new DriverError({ reason: `Cua Driver didn't answer ${what} within ${Math.round(Duration.toSeconds(timeout))}s` })),
                    ),
                  ),
              }),
            )
          }),
        notify: (method, params = {}) => write({ jsonrpc: "2.0", method, params }),
        close: Effect.asVoid(Queue.end(writes)),
        stderr: Ref.get(errText),
        exited: Deferred.await(exit),
      }
    })

    const exists = (path: string) => fs.exists(path).pipe(Effect.orElseSucceed(() => false))
    const installedVersions = Effect.gen(function* () {
      const names = yield* fs.readDirectory(installRoot).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
      return newestFirst(yield* Effect.filter(names.filter(isVersion), (v) => exists(`${installRoot}/${v}/cua-driver`), { concurrency: 1 }))
    })
    const find = Effect.gen(function* () {
      if (config.cuaDriver !== null) return { path: config.cuaDriver, source: "env", version: null } satisfies Found
      const v = (yield* installedVersions)[0]
      if (v !== undefined) return { path: `${installRoot}/${v}/cua-driver`, source: "installed", version: v } satisfies Found
      for (const dir of config.path.split(":"))
        if (dir !== "" && (yield* exists(`${dir}/cua-driver`))) return { path: `${dir}/cua-driver`, source: "path", version: null } satisfies Found
      return null
    })
    const freshEnv = Effect.gen(function* () {
      const own: Record<string, string | undefined> = {}
      for (const k of [...SESSION_VARS, "XDG_RUNTIME_DIR", "XDG_SESSION_ID", "CUA_DRIVER_RS_ENABLE_WAYLAND"]) {
        const v = yield* Config.String(k).pipe(Config.option, Effect.orElseSucceed(Option.none<string>))
        if (Option.isSome(v)) own[k] = v.value
      }
      const linux = platform === "linux"
      if (given !== null || !linux || (own["WAYLAND_DISPLAY"] ?? "") !== "" || (own["DISPLAY"] ?? "") !== "") return sessionEnv(own, linux, "", [])
      const systemd = yield* proc.run("systemctl", ["--user", "show-environment"], { timeout: "5 seconds" }).pipe(
        Effect.map((r) => (r.code === 0 ? r.stdout : "")),
        Effect.orElseSucceed(() => ""),
      )
      const runtime = own["XDG_RUNTIME_DIR"] ?? ""
      const sockets = runtime === "" ? [] : yield* fs.readDirectory(runtime).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
      return sessionEnv(own, linux, systemd, sockets)
    })
    const env = Effect.flatMap(Ref.get(state), (s) => (s.running !== null ? Effect.succeed(s.running.env) : freshEnv))
    const setStatus = (f: (s: DriverStatus) => DriverStatus) => Ref.update(state, (s) => ({ ...s, status: f(s.status) }))
    const end = (running: Running) =>
      running.proc.close.pipe(
        Effect.andThen(Effect.timeout(running.proc.exited, STOP_GRACE)),
        Effect.ignore,
        Effect.andThen(Scope.close(running.scope, Exit.void)),
        Effect.forkIn(layerScope),
        Effect.asVoid,
      )
    const stopNow = Effect.gen(function* () {
      const was = yield* Ref.modify(state, (s): readonly [Running | null, State] => [
        s.running,
        {
          running: null,
          generation: s.generation + 1,
          status: s.running === null && s.status.state !== "starting" ? s.status : { ...s.status, state: "stopped", error: null, tools: 0 },
        },
      ])
      if (was !== null) yield* end(was)
    })
    const stop = Effect.andThen(FiberHandle.clear(idle), stopNow)
    const touch = Effect.gen(function* () {
      const at = yield* nowTimestamp
      yield* setStatus((s) => ({ ...s, last_call_at: at }))
      yield* FiberHandle.run(idle, Effect.andThen(Effect.sleep(IDLE), stopNow))
    })
    const launch = Effect.gen(function* () {
      const found = yield* find
      if (found === null)
        return yield* new DriverError({ reason: "Cua Driver isn't installed on this host: install it from the host's page in Settings → Hosts" })
      const generation = (yield* Ref.get(state)).generation
      const at = yield* nowTimestamp
      yield* setStatus((s) => ({ ...s, state: "starting", error: null, started_at: at }))
      const driverEnv = yield* freshEnv
      const scope = yield* Scope.fork(layerScope)
      const p = yield* startDriver(found.path, driverEnv).pipe(Scope.provide(scope))
      const shook = yield* Effect.result(
        Effect.gen(function* () {
          const init = yield* p.request(
            "initialize",
            { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "huntaway", version: "1" } },
            START,
            "initialize",
          )
          yield* p.notify("notifications/initialized")
          const list = yield* p.request("tools/list", {}, START, "tools/list")
          const tools = new Map(
            (Option.getOrUndefined(decodeTools(list))?.tools ?? []).map((t) => [t.name, new Set(Object.keys(t.inputSchema?.properties ?? {}))] as const),
          )
          return { version: Option.getOrUndefined(decodeInit(init))?.serverInfo?.version ?? null, tools }
        }),
      )
      if (shook._tag === "Failure") {
        yield* setStatus((s) => ({ ...s, state: "failed", error: shook.failure.reason }))
        yield* end({ proc: p, scope, tools: new Map(), env: driverEnv })
        return yield* shook.failure
      }
      const running: Running = { proc: p, scope, tools: shook.success.tools, env: driverEnv }
      const kept = yield* Ref.modify(state, (s): readonly [boolean, State] =>
        s.generation !== generation
          ? [false, s]
          : [true, { ...s, running, status: { ...s.status, state: "running", version: shook.success.version, error: null, tools: running.tools.size } }],
      )
      if (!kept) {
        yield* end(running)
        return yield* new DriverError({ reason: "Cua Driver was stopped while it started" })
      }
      yield* p.exited.pipe(
        Effect.flatMap((why) =>
          Effect.gen(function* () {
            const gone = yield* Ref.modify(state, (s): readonly [boolean, State] =>
              s.running?.proc !== running.proc
                ? [false, s]
                : [
                    true,
                    {
                      ...s,
                      running: null,
                      status: {
                        ...s.status,
                        state: why.startsWith("stopped") || why === "exited (0)" ? "stopped" : "failed",
                        error: `Cua Driver ${why}`,
                        tools: 0,
                      },
                    },
                  ],
            )
            if (gone) yield* Scope.close(running.scope, Exit.void)
          }),
        ),
        Effect.forkIn(layerScope),
      )
      return yield* touch
    })
    const start = Effect.flatMap(Ref.get(state), (s) => (s.running !== null ? Effect.void : launch)).pipe(Semaphore.withPermits(starting, 1))
    const run = (cmd: string, args: ReadonlyArray<string>) =>
      proc.run(cmd, args, { timeout: "3 seconds" }).pipe(Effect.orElseSucceed(() => ({ code: 1, stdout: "", stderr: "" })))

    return {
      installRoot,
      installedVersions,
      find,
      start,
      has: (tool: string, arg?: string) =>
        Effect.map(Ref.get(state), (s) => {
          const args = s.running?.tools.get(tool)
          return args !== undefined && (arg === undefined || args.has(arg))
        }),
      call: Effect.fn("CuaDriver.call")(function* (tool: string, args: Readonly<Record<string, unknown>>, timeout: Duration.Input = CALL) {
        yield* start
        const s = yield* Ref.get(state)
        if (s.running === null) return yield* new DriverError({ reason: "Cua Driver stopped" })
        if (!s.running.tools.has(tool))
          return yield* new DriverError({ reason: `this host's Cua Driver (${s.status.version ?? "unknown version"}) has no ${tool} tool` })
        yield* touch
        const result = yield* s.running.proc.request("tools/call", { name: tool, arguments: args }, timeout, tool).pipe(Effect.ensuring(touch))
        return Option.getOrElse(decodeResult(result), (): CuaResult => ({ content: [] }))
      }),
      stop,
      status: Effect.map(Ref.get(state), (s) => s.status),
      stderr: Effect.flatMap(Ref.get(state), (s) => (s.running === null ? Effect.succeed("") : s.running.proc.stderr)),
      env,
      session: Effect.map(env, (e) => sessionKind(e, platform)),
      locked: Effect.gen(function* () {
        if (given !== null) return given
        if (platform !== "linux") return null
        const now = yield* Clock.currentTimeMillis
        const kept = yield* Ref.get(lockCache)
        if (kept !== null && now - kept.at < LOCK_CACHE_MS) return kept.locked
        const driverEnv = yield* env
        const uid = String(process.getuid?.() ?? "")
        const session = (driverEnv["XDG_SESSION_ID"] ?? "") || (yield* run("loginctl", ["show-user", uid, "-p", "Display", "--value"])).stdout.trim()
        const is =
          (session !== "" && (yield* run("loginctl", ["show-session", session, "-p", "LockedHint", "--value"])).stdout.trim() === "yes") ||
          (yield* run("pgrep", ["-u", uid, "-x", LOCKERS.join("|")])).stdout.trim() !== ""
        yield* Ref.set(lockCache, { at: now, locked: is })
        return is
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
