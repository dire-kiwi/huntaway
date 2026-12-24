import * as NodeServices from "@effect/platform-node/NodeServices"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { SqliteClient } from "@effect/sql-sqlite-node"
import { it } from "@effect/vitest"
import { createHmac } from "node:crypto"
import { pathToFileURL } from "node:url"
import { Deferred, Effect, FileSystem, Layer, Option, Path, Queue, Ref, Schedule, Schema, Stream } from "effect"
import type { Duration, Scope } from "effect"
import { FetchHttpClient, Headers, HttpClient, HttpClientRequest } from "effect/http"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { RpcClient, RpcMiddleware, RpcSerialization } from "effect/rpc"
import { Socket } from "effect/socket"
import { SqlClient } from "effect/sql"
import {
  applyEvent,
  Auth,
  HostRpcs,
  HubRpcs,
  ItemAdded,
  LinkRpcs,
  PublicRpcs,
  RequestId,
  RequestOpened,
  RpcNdjson,
  TaskChanged,
  ThreadEvent,
  ThreadSnapshot,
} from "@huntaway/contracts"
import type { Host, HostId, Snapshot, Task, TaskId } from "@huntaway/contracts"
import { FAKE_CLAUDE } from "@huntaway/testing"
import { CliRpcs, httpRpcClientLayer } from "../../src/cli/rpc.ts"

/** What the tests start: this server's launcher, or the server at `HUNTAWAY_TEST_BIN` (rust/server). */
const other = process.env["HUNTAWAY_TEST_BIN"]
export const isOwn = !other
export const ownLauncherUrl = new URL("../../bin/huntaway", import.meta.url)
export const launcherUrl = other ? pathToFileURL(other) : ownLauncherUrl
export const HOST_SERVE = ["--no-agents", "--no-discovery"] as const
export const BoardRpcs = PublicRpcs.merge(HostRpcs, HubRpcs)
export const RelayedRpcs = HostRpcs.merge(LinkRpcs)
export const AT = "2026-11-12T00:00:00.000Z"

const ReadyLine = Schema.fromJsonString(Schema.Struct({ port: Schema.Int, token: Schema.NullOr(Schema.String) }))

export interface ServerInfo {
  readonly port: number
  readonly token: string
  readonly dataDir: string
}

const agentGroups = (dataDir: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const runs = yield* fs.readDirectory(`${dataDir}/runs`).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
    const pids: Array<number> = []
    for (const file of ["shim.pid", "pid"]) {
      for (const run of runs) {
        const pid = Number((yield* fs.readFileString(`${dataDir}/runs/${run}/${file}`).pipe(Effect.orElseSucceed(() => ""))).trim())
        if (Number.isInteger(pid) && pid > 1) pids.push(pid)
      }
    }
    return pids
  })

const groupAlive = (pid: number) => {
  try {
    process.kill(-pid, 0)
    return true
  } catch {
    return false
  }
}

export const e2eDataDir = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const dataDir = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-e2e-" })
  yield* Effect.addFinalizer(() =>
    agentGroups(dataDir).pipe(
      Effect.flatMap((pids) =>
        Effect.sync(() => {
          for (const pid of pids) {
            try {
              process.kill(-pid, "SIGKILL")
            } catch {
              // Already exited.
            }
          }
          return pids
        }).pipe(
          Effect.flatMap((killed) =>
            Effect.sync(() => killed.some(groupAlive)).pipe(Effect.repeat({ until: (alive) => !alive, schedule: Schedule.spaced("20 millis"), times: 100 })),
          ),
        ),
      ),
    ),
  )
  return dataDir
})

export const launchServer = (args: ReadonlyArray<string>, env: Readonly<Record<string, string | undefined>> = {}) =>
  Effect.gen(function* () {
    const [spawner, path] = [yield* ChildProcessSpawner.ChildProcessSpawner, yield* Path.Path]
    const handle = yield* spawner.spawn(ChildProcess.make(yield* path.fromFileUrl(launcherUrl), args, { env, extendEnv: true }))
    const [ready, log, exited] = [
      yield* Queue.unbounded<{ readonly port: number; readonly token: string }>(),
      yield* Ref.make(""),
      yield* Deferred.make<number>(),
    ]
    yield* handle.stdout.pipe(
      Stream.decodeText(),
      Stream.splitLines,
      Stream.runForEach((line) =>
        line.startsWith("HUNTAWAY_READY ")
          ? Schema.decodeEffect(ReadyLine)(line.slice("HUNTAWAY_READY ".length)).pipe(
              Effect.flatMap(({ port, token }) => Queue.offer(ready, { port, token: token ?? "" })),
            )
          : Effect.void,
      ),
      Effect.forkScoped,
    )
    yield* handle.stderr.pipe(
      Stream.decodeText(),
      Stream.runForEach((text) => Ref.update(log, (all) => all + text)),
      Effect.forkScoped,
    )
    yield* handle.exitCode.pipe(
      Effect.flatMap((code) => Deferred.succeed(exited, Number(code))),
      Effect.forkScoped,
    )
    const nextReady = Effect.raceFirst(
      Queue.take(ready),
      Deferred.await(exited).pipe(
        Effect.andThen((code) => Ref.get(log).pipe(Effect.andThen((text) => Effect.die(`the server exited with ${code}:\n${text}`)))),
      ),
    )
    return { handle, pid: Number(handle.pid), nextReady, exited: Deferred.await(exited), log: Ref.get(log) }
  })

export const startServer = (args: ReadonlyArray<string> = [], env: Readonly<Record<string, string>> = {}, folder?: string, host: string | null = "127.0.0.1") =>
  Effect.gen(function* () {
    const dataDir = folder ?? (yield* e2eDataDir)
    const launched = yield* launchServer(
      ["serve", ...(args.includes("--port") ? [] : ["--port", "0"]), ...(host === null ? [] : ["--host", host]), "--data-dir", dataDir, ...args],
      env,
    )
    const { port, token } = yield* launched.nextReady
    return { port, token, dataDir, process: launched.handle, log: launched.log }
  })

export const socketRpcClientLayer = (port: number, token: string) =>
  Layer.mergeAll(
    RpcClient.layerProtocolSocket({ retryTransientErrors: true }).pipe(
      Layer.provide(Socket.layerWebSocket(`ws://127.0.0.1:${port}/api/rpc`)),
      Layer.provide(Socket.layerWebSocketConstructorGlobal),
      Layer.provide(RpcNdjson),
    ),
    RpcMiddleware.layerClient(Auth, ({ next, request }) => next({ ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${token}`) })),
  )

export const live = <A, E>(e: Effect.Effect<A, E, Scope.Scope | NodeServices.NodeServices>) => e.pipe(Effect.scoped, Effect.provide(NodeServices.layer))

export const liveHttp = <A, E>(e: Effect.Effect<A, E, Scope.Scope | NodeServices.NodeServices | HttpClient.HttpClient>) =>
  e.pipe(Effect.scoped, Effect.provide([NodeServices.layer, FetchHttpClient.layer]))

export const itLive = <A, E>(name: string, body: Effect.Effect<A, E, Scope.Scope | NodeServices.NodeServices>, timeout?: number) =>
  it.live(name, () => live(body), timeout)

export const itLiveHttp = <A, E>(name: string, body: Effect.Effect<A, E, Scope.Scope | NodeServices.NodeServices | HttpClient.HttpClient>, timeout?: number) =>
  it.live(name, () => liveHttp(body), timeout)

export const httpClient = (port: number, token: string) => RpcClient.make(CliRpcs).pipe(Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))
export type CliClient = Effect.Success<ReturnType<typeof httpClient>>

export const rpc = <A, E>(port: number, token: string, f: (c: CliClient) => Effect.Effect<A, E>) =>
  Effect.flatMap(RpcClient.make(CliRpcs), f).pipe(Effect.scoped, Effect.provide(httpRpcClientLayer(`http://127.0.0.1:${port}`, token)))

export const withSocket = <A, E, R>(port: number, token: string, f: (socket: CliClient) => Effect.Effect<A, E, R>) =>
  Effect.flatMap(RpcClient.make(CliRpcs), f).pipe(Effect.scoped, Effect.provide(socketRpcClientLayer(port, token)))

export const queryDb = <A, E, R>(dataDir: string, f: (sql: SqlClient.SqlClient) => Effect.Effect<A, E, R>, readonly = false) =>
  Effect.flatMap(SqlClient.SqlClient, f).pipe(Effect.provide(SqliteClient.layer({ filename: `${dataDir}/board.db`, busyTimeout: "5 seconds", readonly })))

export const mcpSecret = (token: string, run: string) => createHmac("sha256", token).update(`mcp:${run}`).digest("hex")

export const sseEvents = (text: string) =>
  text
    .split("\n\n")
    .filter((block) => block.trim() !== "" && !block.startsWith(":"))
    .map((block) => {
      const lines = block.split("\n")
      const field = (name: string) =>
        lines
          .find((l) => l.startsWith(`${name}:`))
          ?.slice(name.length + 1)
          .trim()
      return { id: field("id"), data: field("data") ?? "" }
    })

export const lastSseData = (text: string) => {
  const data = text.split("\n").findLast((l) => l.startsWith("data:") && l.trim() !== "data:")
  return data === undefined ? text : data.slice("data:".length).trim()
}

export const McpAnswer = Schema.fromJsonString(
  Schema.Struct({
    id: Schema.Finite,
    result: Schema.Struct({
      content: Schema.optional(Schema.Array(Schema.Struct({ text: Schema.String }))),
      tools: Schema.optional(Schema.Array(Schema.Struct({ name: Schema.String }))),
      isError: Schema.optional(Schema.Boolean),
    }),
  }),
)

export const seedMcpRun = (
  dataDir: string,
  run: string,
  opts: { readonly profileId?: string; readonly taskType?: string; readonly inProcess?: boolean } = {},
) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const [pid, taskId] = [opts.profileId ?? "e2e", `${run}-task`]
    yield* queryDb(dataDir, (sql) =>
      Effect.gen(function* () {
        if (opts.profileId === undefined) yield* sql`INSERT INTO profiles (id, name, created_at) VALUES (${pid}, ${pid}, ${AT})`
        if (opts.taskType !== undefined) {
          yield* sql`INSERT INTO tasks (id, profile_id, title, status, task_type, number, running, last_activity_at, created_at, updated_at)
            VALUES (${taskId}, ${pid}, 'The caller', 'in_progress', ${opts.taskType}, 1, 1, ${AT}, ${AT}, ${AT})`
        } else {
          yield* sql`INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
            VALUES (${taskId}, ${pid}, 'A task', 'in_progress', 1, ${AT}, ${AT}, ${AT})`
        }
        yield* sql`INSERT INTO runs (id, task_id, kind, status, created_at) VALUES (${run}, ${taskId}, 'prompt', 'running', ${AT})`
      }),
    )
    yield* fs.makeDirectory(`${dataDir}/runs/${run}`, { recursive: true })
    yield* fs.writeFileString(
      `${dataDir}/runs/${run}/mcp-run.json`,
      `{"cwd":"/tmp","github_account":null,"review":false,"in_process":${opts.inProcess === true ? "true" : "false"},"desktop":false}`,
    )
  })

export const mcpCaller = (s: { readonly port: number; readonly token: string }, run: string, server = "huntaway") =>
  Effect.gen(function* () {
    const client = yield* HttpClient.HttpClient
    const url = `http://127.0.0.1:${s.port}/api/mcp/${run}/${server}`
    const headers = { authorization: `Bearer ${mcpSecret(s.token, run)}`, accept: "application/json, text/event-stream" }
    let seq = 0
    const send = (method: string, params: unknown, id = ++seq) =>
      client
        .execute(
          HttpClientRequest.post(url).pipe(HttpClientRequest.setHeaders(headers), HttpClientRequest.bodyJsonUnsafe({ jsonrpc: "2.0", id, method, params })),
        )
        .pipe(
          Effect.flatMap((r) => r.text),
          Effect.flatMap((text) => Schema.decodeEffect(McpAnswer)(lastSseData(text))),
        )
    const call = (name: string, args: unknown) =>
      Effect.map(send("tools/call", { name, arguments: args }), (a) => ({ text: a.result.content?.[0]?.text ?? "", error: a.result.isError === true }))
    return { url, headers, send, call }
  })

export const isSnapshot = Schema.is(ThreadSnapshot)
export const isEvent = Schema.is(ThreadEvent)
export const isAdded = Schema.is(ItemAdded)
export const isOpened = Schema.is(RequestOpened)
export const isTaskEvent = Schema.is(TaskChanged)

export const streamItems = (socket: CliClient, taskId: TaskId) =>
  socket["threads.watch"]({ task_id: taskId, limit: 50 }).pipe(Stream.flatMap((m) => Stream.fromIterable(isSnapshot(m) ? m.items : isAdded(m) ? [m.item] : [])))

export const streamRequests = (socket: CliClient, taskId: TaskId) =>
  socket["threads.watch"]({ task_id: taskId, limit: 50 }).pipe(
    Stream.flatMap((m) => Stream.fromIterable(isSnapshot(m) ? m.requests : isOpened(m) ? [m.request] : [])),
  )

export const forkHead = <A, E, R>(stream: Stream.Stream<A, E, R>, pred: (a: A) => boolean) =>
  stream.pipe(Stream.filter(pred), Stream.runHead, Effect.forkChild({ startImmediately: true }))

export const foldThread = (socket: CliClient, taskId: TaskId, autoAllow?: CliClient) =>
  socket["threads.watch"]({ task_id: taskId, limit: 50 }).pipe(
    Stream.mapAccum(
      (): Snapshot | null => null,
      (state, m) => {
        const next = isSnapshot(m)
          ? { thread: m.thread, items: m.items, requests: m.requests, seq: m.seq }
          : state !== null && isEvent(m)
            ? applyEvent(state, m)
            : state
        return [next, [{ state: next, message: m }]]
      },
    ),
    Stream.tap(({ message }) =>
      autoAllow !== undefined && isOpened(message) && message.request.type === "permission" && message.request.resolution === undefined
        ? autoAllow["permissions.answer"]({ id: RequestId.make(message.request.id), answer: { decision: "allow" } }).pipe(Effect.ignore)
        : Effect.void,
    ),
    Stream.takeUntil(({ message }) => isAdded(message) && message.item.type === "turn_result"),
    Stream.runLast,
    Effect.map((last) => (last._tag === "Some" ? last.value.state : null)),
    Effect.forkChild({ startImmediately: true }),
  )

export const waitTask = (socket: CliClient, done: (t: Task) => boolean) =>
  socket["board.watch"]({}).pipe(
    Stream.flatMap((m) => (isTaskEvent(m) && done(m.task) ? Stream.make(m.task) : Stream.empty)),
    Stream.take(1),
    Stream.runHead,
    Effect.map(Option.getOrThrow),
    Effect.forkChild({ startImmediately: true }),
  )

export const setupConfig = (http: CliClient, dataDir: string, name: string, agent: "claude" | "codex" | "acp", command?: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = `${dataDir}/${name.toLowerCase()}-home`
    yield* fs.makeDirectory(dir, { recursive: true })
    return yield* http["configs.create"]({ config: { name, agent, config_dir: dir, ...(command === undefined ? {} : { command }) } })
  })

export const setupLearning = Effect.gen(function* () {
  const { port, token, dataDir } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
  const http = yield* httpClient(port, token)
  const claude = yield* setupConfig(http, dataDir, "Claude", "claude")
  const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [claude.id] } })
  yield* http["host.updateSettings"]({ patch: { experiments: ["learning"] } })
  return { port, token, http, profile }
})

export const untilLearning = <A, E>(socket: CliClient, matchTask: (t: Task) => boolean, read: Effect.Effect<A, E>, holds: (a: A) => boolean) =>
  socket["board.watch"]({}).pipe(
    Stream.filter((m) => isTaskEvent(m) && m.task.task_type === "learning" && !m.task.running && matchTask(m.task)),
    Stream.mapEffect(() => read),
    Stream.filter(holds),
    Stream.take(1),
    Stream.runHead,
    Effect.map(Option.getOrThrow),
    Effect.forkChild({ startImmediately: true }),
  )

export const boardClient = (s: { readonly port: number; readonly token: string }) =>
  Effect.gen(function* () {
    const context = yield* Layer.build(httpRpcClientLayer(`http://127.0.0.1:${s.port}`, s.token))
    return yield* RpcClient.make(BoardRpcs, { flatten: true }).pipe(Effect.provideContext(context))
  })
export type Board = Effect.Success<ReturnType<typeof boardClient>>

export const startBoard = (args: ReadonlyArray<string> = HOST_SERVE, env: Readonly<Record<string, string>> = {}, folder?: string) =>
  Effect.gen(function* () {
    const s = yield* startServer(args, env, folder)
    const board = yield* boardClient(s)
    const info = yield* board("host.info", undefined)
    return { ...s, board, info, id: info.host_id }
  })

export const relayedClient = (hubPort: number, token: string | null, ticket: Effect.Effect<string>, retryTransientErrors = true) =>
  Effect.gen(function* () {
    const url = Effect.map(ticket, (t) => `ws://127.0.0.1:${hubPort}/api/relay/${t}`)
    const context = yield* Layer.build(
      Layer.mergeAll(
        RpcClient.layerProtocolSocket({ retryTransientErrors }).pipe(
          Layer.provide(Layer.effect(Socket.Socket, Socket.makeWebSocket(url))),
          Layer.provide(NodeWS.layerWebSocketConstructor),
          Layer.provide(RpcSerialization.layerNdjson),
        ),
        RpcMiddleware.layerClient(Auth, ({ next, request }) =>
          token === null ? next(request) : next({ ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${token}`) }),
        ),
      ),
    )
    return yield* RpcClient.make(RelayedRpcs, { flatten: true }).pipe(Effect.provideContext(context))
  })

export const untilStream = <A, E>(stream: Stream.Stream<A, E>, ready: (a: A) => boolean, what = "condition", duration: Duration.Input = "30 seconds") =>
  stream.pipe(
    Stream.filter(ready),
    Stream.runHead,
    Effect.orDie,
    Effect.map(Option.getOrThrow),
    Effect.timeoutOrElse({ duration, orElse: () => Effect.die(`never: ${what}`) }),
  )

export const hostEntry = (hosts: ReadonlyArray<Host>, id: HostId | string) => hosts.find((h) => String(h.id) === String(id))
export const isConnected = (id: HostId | string) => (hosts: ReadonlyArray<Host>) => hostEntry(hosts, id)?.connected === true
export const hostsWhen = (board: Board, ready: (hosts: ReadonlyArray<Host>) => boolean, what = "the hub's hosts") =>
  untilStream(board("hub.hosts.watch", undefined), ready, what)
export const relayTicket = (board: Board, hostId: HostId) => Effect.map(board("hub.hosts.openRelay", { host_id: hostId }), (r) => r.ticket).pipe(Effect.orDie)
export const addHost = (hub: Board, host: { readonly port: number; readonly token: string }) =>
  hub("hub.hosts.add", { url: `http://127.0.0.1:${host.port}`, token: host.token })
export const linkHost = (hub: Board, host: { readonly port: number; readonly token: string }, id: HostId) =>
  Effect.andThen(addHost(hub, host), hostsWhen(hub, isConnected(id), `${id} connected`))

export const dialIn = (hub: ServerInfo, extraArgs: ReadonlyArray<string> = [], env: Readonly<Record<string, string>> = {}, folder?: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const hubToken = (yield* fs.readFileString(`${hub.dataDir}/hub_token`)).trim()
    const host = yield* startBoard([...HOST_SERVE, "--hub", `http://127.0.0.1:${hub.port}`, "--hub-token", hubToken, ...extraArgs], env, folder)
    return { host, hubToken }
  })
