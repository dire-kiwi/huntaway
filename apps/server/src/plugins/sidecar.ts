import { SqliteClient } from "@effect/sql-sqlite-node"
import { Cause, Context, Deferred, Effect, Exit, Layer, Option, Queue, Ref, Schema, Stream } from "effect"
import { Tool } from "effect/ai"
import { Base64 } from "effect/encoding"
import { HttpRouter, HttpServerResponse } from "effect/http"
import { SqlClient } from "effect/sql"
import { PluginError, PluginErrorReason, pluginIdProblem } from "@huntaway/plugin"
import type { Plugin, PluginHostShape, PluginImportShape, PluginParts } from "@huntaway/plugin"
import { listed } from "../mcp/tool.ts"
import { boardUrlOf, secretsIn } from "./host.ts"
import { PLUGIN_BODY_LIMIT, pluginInfo } from "./Plugins.ts"
import type { LoadedPlugin } from "./Plugins.ts"
import { IMPORTABLE, start, startMessage } from "./start.ts"

const NullStr = Schema.NullOr(Schema.String)
const Profile = Schema.Struct({ id: Schema.String, name: Schema.String })
const Project = Schema.Struct({ id: Schema.String, key: Schema.String, name: Schema.String, profile_id: Schema.String, repo_path: Schema.String })
const Task = Schema.Struct({
  id: Schema.String,
  key: Schema.String,
  title: Schema.String,
  kind: Schema.String,
  status: Schema.String,
  profile_id: Schema.String,
  project_id: NullStr,
})
const Run = Schema.Struct({ run_id: Schema.String, task: Task, project: Schema.NullOr(Project), profile: Profile, review: Schema.Boolean })
const Session = Schema.Struct({ kind: Schema.Literals(["board", "device", "link"]), device_id: NullStr, scopes: Schema.Array(Schema.String) })
const Args = Schema.Record(Schema.String, Schema.Unknown)
const Words = Schema.Record(Schema.String, Schema.String)
const Slot = Schema.Literals(["page", "settings", "task"])
const Failed = Schema.Struct({ reason: PluginErrorReason, message: Schema.String })
const ask = { id: Schema.Int, plugin: Schema.String }

export const SidecarConfig = Schema.Struct({
  root: Schema.String,
  database: Schema.String,
  host_id: Schema.String,
  host_name: Schema.String,
  demo: Schema.Boolean,
})
export type SidecarConfig = typeof SidecarConfig.Type

const FromServer = Schema.Union([
  Schema.Struct({ ...ask, do: Schema.Literal("instructions"), run: Run }),
  Schema.Struct({ ...ask, do: Schema.Literal("offers"), run: Run }),
  Schema.Struct({ ...ask, do: Schema.Literal("tool"), run: Run, tool: Schema.String, args: Args, call_id: Schema.String }),
  Schema.Struct({ ...ask, do: Schema.Literal("page"), slot: Slot, path: Schema.String, query: Words, task_id: NullStr, session: Session }),
  Schema.Struct({ ...ask, do: Schema.Literal("call"), method: Schema.String, payload: Schema.Unknown, session: Session }),
  Schema.Struct({ ...ask, do: Schema.Literal("route"), method: Schema.String, url: Schema.String, headers: Words, body: Schema.String, board: Schema.Boolean }),
  Schema.Struct({ answer: Schema.Int, ok: Schema.optionalKey(Schema.Unknown), error: Schema.optionalKey(Failed) }),
])
type Ask = Exclude<typeof FromServer.Type, { readonly answer: number }>
type Do<K extends Ask["do"]> = Extract<Ask, { readonly do: K }>

const decodeLine = Schema.decodeUnknownEffect(Schema.fromJsonString(FromServer))
const toLine = Schema.encodeEffect(Schema.fromJsonString(Schema.Unknown))
const BOARD = "x-huntaway-board"
const nothing = (what: string) => PluginError.notFound(`there is no ${what}`)

export const sidecar = Effect.fn("Plugins.sidecar")(function* <E>(
  plugins: ReadonlyArray<Plugin>,
  config: SidecarConfig,
  lines: Stream.Stream<string, E>,
  write: (line: string) => Effect.Effect<void>,
) {
  const out = yield* Queue.unbounded<unknown>()
  const say = (value: unknown) => Queue.offer(out, value)
  yield* Queue.take(out).pipe(
    Effect.flatMap((value) => Effect.orDie(toLine(value))),
    Effect.flatMap(write),
    Effect.forever,
    Effect.forkScoped,
  )
  const waiting = new Map<number, Deferred.Deferred<unknown, PluginError>>()
  const count = yield* Ref.make(0)

  const askServer = (host: string, more: Readonly<Record<string, unknown>> = {}) =>
    Effect.gen(function* () {
      const id = yield* Ref.updateAndGet(count, (n) => n + 1)
      const done = yield* Deferred.make<unknown, PluginError>()
      waiting.set(id, done)
      yield* say({ ask: id, host, ...more })
      return yield* Deferred.await(done)
    })
  const asked = <S extends Schema.Top & { readonly DecodingServices: never }>(as: S, host: string, more?: Readonly<Record<string, unknown>>) =>
    askServer(host, more).pipe(Effect.flatMap(Schema.decodeUnknownEffect(Schema.toCodecJson(as))), Effect.orDie)

  const hostOf = (plugin: string, filesDir: string, sql: SqlClient.SqlClient): PluginHostShape => {
    const boardUrl = Effect.map(asked(Schema.Struct({ public_url: NullStr, port: Schema.Int }), "address"), (a) => boardUrlOf(a.public_url, a.port))
    return {
      plugin,
      hostId: config.host_id,
      hostName: config.host_name,
      filesDir,
      boardUrl,
      pageUrl: (path) => Effect.map(boardUrl, (url) => `${url}/${plugin}/${path.replace(/^\/+/, "")}`),
      profiles: asked(Schema.Array(Profile), "profiles"),
      profile: (id) => asked(Schema.NullOr(Profile), "profile", { id }),
      task: (id) => asked(Schema.NullOr(Task), "task", { id }),
      project: (id) => asked(Schema.NullOr(Project), "project", { id }),
      sendToTask: (id, text) => Effect.asVoid(askServer("sendToTask", { id, text })),
      emit: (event) =>
        say({
          emit: { type: "plugin", plugin, topic: event.topic, profile_id: event.profile_id ?? null, data: event.data ?? null, reload: event.reload === true },
        }),
      secrets: secretsIn(plugin, sql),
    }
  }
  const importerOf = (plugin: string): PluginImportShape => {
    const tables = IMPORTABLE[plugin] ?? []
    return {
      tables,
      rows: (table) =>
        tables.includes(table)
          ? Effect.scoped(
              Effect.flatMap(Layer.build(SqliteClient.layer({ filename: config.database, readonly: true })), (board) =>
                Context.get(board, SqlClient.SqlClient).unsafe<Readonly<Record<string, unknown>>>(`SELECT * FROM "${table}"`),
              ),
            ).pipe(Effect.orDie)
          : Effect.fail(PluginError.notFound(`the board has no table ${table} for plugin ${plugin} to copy`)),
    }
  }

  const loaded: Array<LoadedPlugin> = []
  const partsOf = (id: string): PluginParts | null => loaded.find((l) => l.plugin.id === id && l.parts !== null)?.parts ?? null

  const instructions = Effect.fnUntraced(function* (r: Do<"instructions">) {
    const said = partsOf(r.plugin)?.mcp?.instructions
    return typeof said === "function" ? yield* said(r.run) : (said ?? null)
  })
  const offers = Effect.fnUntraced(function* (r: Do<"offers">) {
    const offered = yield* Effect.filter(partsOf(r.plugin)?.mcp?.tools ?? [], (t) => t.offer?.(r.run) ?? Effect.succeed(true), { concurrency: 1 })
    return offered.map((t) => t.tool.name)
  })
  const tool = Effect.fnUntraced(function* (r: Do<"tool">) {
    const found = partsOf(r.plugin)?.mcp?.tools.find((t) => t.tool.name === r.tool)
    if (found === undefined) return yield* nothing(`tool ${r.tool}`)
    if (found.offer !== undefined && !(yield* found.offer(r.run))) return yield* PluginError.forbidden(`${r.tool} isn't offered to this run`)
    return yield* found.run(r.args, { ...r.run, call_id: r.call_id })
  })
  const page = Effect.fnUntraced(function* ({ plugin, slot, path, query, task_id, session }: Do<"page">) {
    const pages = partsOf(plugin)?.pages
    if (pages === undefined) return yield* nothing(`page ${plugin}/${slot}`)
    const result = yield* pages.render({ slot, path, query, task_id, session })
    return result._tag === "Redirect" ? { type: "redirect", path: result.path } : { type: "html", title: result.title, html: result.html, empty: result.empty }
  })
  const call = Effect.fnUntraced(function* ({ plugin, method, payload, session }: Do<"call">) {
    const calls = partsOf(plugin)?.calls ?? {}
    const found = Object.hasOwn(calls, method) ? calls[method] : undefined
    return found === undefined ? yield* nothing(`call ${plugin}.${method}`) : yield* found.run(payload, session)
  })

  const over = yield* Deferred.make<void>()
  const web = yield* Deferred.make<(request: Request) => Promise<Response>>()
  const route = Effect.fnUntraced(function* ({ method, url, headers, body, board }: Do<"route">) {
    const handler = yield* Deferred.await(web)
    const bytes = yield* Effect.fromResult(Base64.decode(body)).pipe(Effect.orDie)
    const given = new Headers(headers)
    given.delete(BOARD)
    if (board) given.set(BOARD, "1")
    const init = { method, headers: given, ...(method === "GET" || method === "HEAD" ? {} : { body: bytes.slice() }) }
    const answer = yield* Effect.promise(() => handler(new Request(new URL(url, "http://plugins.invalid"), init)))
    const said = new Uint8Array(yield* Effect.promise(() => answer.arrayBuffer()))
    return { status: answer.status, headers: [...answer.headers], body: Base64.encode(said) }
  })

  const answerTo = (r: Ask) => {
    switch (r.do) {
      case "instructions":
        return instructions(r)
      case "offers":
        return offers(r)
      case "tool":
        return tool(r)
      case "page":
        return page(r)
      case "call":
        return call(r)
      case "route":
      default:
        return route(r)
    }
  }

  yield* Stream.runForEach(lines, (line) =>
    Effect.gen(function* () {
      const said = yield* decodeLine(line)
      if ("answer" in said) {
        const done = waiting.get(said.answer)
        waiting.delete(said.answer)
        if (done === undefined) return
        yield* said.error === undefined ? Deferred.succeed(done, said.ok) : Deferred.fail(done, new PluginError(said.error))
        return
      }
      yield* Effect.forkScoped(
        Effect.flatMap(Effect.exit(answerTo(said)), (exit) => {
          if (Exit.isSuccess(exit)) return say({ id: said.id, ok: exit.value ?? null })
          const known = Option.getOrNull(Cause.findErrorOption(exit.cause))
          const error = known === null ? { reason: "failed", message: Cause.pretty(exit.cause).split("\n")[0] ?? "it failed" } : known
          return Effect.andThen(
            known === null ? Effect.logError(`plugin ${said.plugin} failed`, exit.cause) : Effect.void,
            say({ id: said.id, error: { reason: error.reason, message: error.message } }),
          )
        }),
      )
    }).pipe(Effect.catch((e) => Effect.logWarning(`a line that isn't one of the server's: ${String(e)}`))),
  ).pipe(
    Effect.catch((e) => Effect.logWarning(`the server's lines ended: ${String(e)}`)),
    Effect.andThen(Deferred.succeed(over, undefined)),
    Effect.forkScoped,
  )

  for (const plugin of plugins) {
    const problem = pluginIdProblem(plugin.id) ?? (loaded.some((l) => l.plugin.id === plugin.id) ? `another plugin is called ${plugin.id}` : null)
    if (problem !== null) {
      yield* Effect.logError(`plugin ${plugin.id} isn't started: ${problem}`)
      loaded.push({ plugin, parts: null, error: problem })
      continue
    }
    const exit = yield* Effect.exit(start(plugin, { root: config.root, host: hostOf, importer: importerOf }))
    if (Exit.isSuccess(exit)) {
      loaded.push({ plugin, parts: exit.value, error: null })
      yield* Effect.logInfo(`plugin ${plugin.id} ${plugin.version} started`)
      continue
    }
    const error = Option.match(Cause.findErrorOption(exit.cause), {
      onNone: () => Cause.pretty(exit.cause).split("\n")[0] ?? "it failed",
      onSome: startMessage,
    })
    yield* Effect.logError(`plugin ${plugin.id} failed to start: ${error}`, exit.cause)
    loaded.push({ plugin, parts: null, error })
  }

  const routes = HttpRouter.use(
    Effect.fn(function* (router) {
      for (const { plugin, parts } of loaded) {
        for (const r of parts?.routes ?? []) {
          yield* router.add(r.method, `/plugins/${plugin.id}${r.path}`, (request) =>
            r.auth !== "public" && request.headers[BOARD] !== "1"
              ? Effect.succeed(HttpServerResponse.jsonUnsafe({ error: "unauthorized" }, { status: 401 }))
              : r.handle(request),
          )
        }
      }
    }),
  )
  const { handler, dispose } = HttpRouter.toWebHandler(routes, { disableLogger: true })
  yield* Effect.addFinalizer(() => Effect.promise(dispose))
  yield* Deferred.succeed(web, (request) => handler(request))
  yield* say({
    ready: loaded.map((l) => ({
      info: pluginInfo(l),
      mcp:
        l.parts?.mcp === undefined
          ? null
          : {
              tools: l.parts.mcp.tools.map(({ tool: t }) => ({ ...listed(t), read_only: Context.get(t.annotations, Tool.Readonly) })),
              pre_approved: l.parts.mcp.preApproved === true,
              most: l.parts.mcp.maxRequestBytes ?? PLUGIN_BODY_LIMIT,
            },
      calls: Object.fromEntries(Object.entries(l.parts?.calls ?? {}).map(([name, c]) => [name, c.scope])),
    })),
  })
  yield* Deferred.await(over)
})
