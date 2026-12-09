import { Cause, Context, Effect, Exit, Option, Ref, Schema } from "effect"
import type { FileSystem, Path, Scope } from "effect"
import { Tool } from "effect/ai"
import { Base64 } from "effect/encoding"
import { HttpRouter } from "effect/http"
import type { HttpClient } from "effect/http"
import { PluginError, pluginIdProblem } from "@huntaway/plugin"
import type { Plugin, PluginParts, PluginTool } from "@huntaway/plugin"
import { start } from "./start.ts"
import type { HostFacts } from "./start.ts"
import { firstLine } from "./wire.ts"
import type { Board, Handle } from "./wire.ts"

// HE-141, R7.13: the installed plugins as the plugin host runs them for the Rust server (apps/server/src/plugins/
// Plugins.ts, rule for rule where a plugin can tell): started in the order they are installed when the server asks
// (`start`), each on its own database; one that fails to start is kept with its error and has none of its parts. The
// server holds what it can decide alone (which plugin has what, the scopes of calls, the routes' auth); the host renders
// pages, runs calls, tools and routes, and answers `instructions` and `offer` for a run.

/** The largest MCP request a plugin's server takes unless it says otherwise. */
export const PLUGIN_BODY_LIMIT = 32 * 1024 * 1024

interface Loaded {
  readonly plugin: Plugin
  readonly parts: PluginParts | null
  readonly error: string | null
}

const Session = Schema.Struct({
  kind: Schema.Literals(["board", "device", "link"]),
  device_id: Schema.NullOr(Schema.String),
  scopes: Schema.Array(Schema.String),
})
const Profile = Schema.Struct({ id: Schema.String, name: Schema.String })
const Project = Schema.Struct({ id: Schema.String, key: Schema.String, name: Schema.String, profile_id: Schema.String, repo_path: Schema.String })
const Task = Schema.Struct({
  id: Schema.String,
  key: Schema.String,
  title: Schema.String,
  kind: Schema.String,
  status: Schema.String,
  profile_id: Schema.String,
  project_id: Schema.NullOr(Schema.String),
})
const RunContext = Schema.Struct({ run_id: Schema.String, task: Task, project: Schema.NullOr(Project), profile: Profile, review: Schema.Boolean })

const Params = {
  start: Schema.Struct({ root: Schema.String, host_id: Schema.String, host_name: Schema.String }),
  page: Schema.Struct({
    plugin: Schema.String,
    slot: Schema.Literals(["page", "settings", "task"]),
    path: Schema.String,
    query: Schema.Record(Schema.String, Schema.String),
    task_id: Schema.NullOr(Schema.String),
    session: Session,
  }),
  call: Schema.Struct({ plugin: Schema.String, method: Schema.String, payload: Schema.Unknown, session: Session }),
  tool: Schema.Struct({
    plugin: Schema.String,
    tool: Schema.String,
    args: Schema.Record(Schema.String, Schema.Unknown),
    call: Schema.Struct({ ...RunContext.fields, call_id: Schema.String }),
  }),
  instructions: Schema.Struct({ plugin: Schema.String, run: Schema.NullOr(RunContext) }),
  offer: Schema.Struct({ plugin: Schema.String, tool: Schema.String, run: RunContext }),
  route: Schema.Struct({
    /** The route the server matched and authorised: its plugin, and its place in that plugin's routes. */
    plugin: Schema.String,
    route: Schema.Int,
    url: Schema.String,
    method: Schema.String,
    headers: Schema.Array(Schema.Tuple([Schema.String, Schema.String])),
    body: Schema.String,
  }),
}

const decode =
  <S extends Schema.Top & { readonly DecodingServices: never }>(schema: S) =>
  (params: unknown) =>
    Schema.decodeUnknownEffect(schema)(params).pipe(Effect.mapError((e) => PluginError.invalid(`the server's question doesn't decode: ${e.message}`)))

/**
 * A tool's JSON Schema, an object with `properties` always there (an object of none for a tool without parameters), as
 * the TS server lists it (apps/server/src/mcp/tool.ts `inputSchema`).
 */
const inputSchema = (tool: Tool.Any): Readonly<Record<string, unknown>> => {
  const { not: _not, ...schema }: Record<string, unknown> = { ...Tool.getJsonSchema(tool) }
  schema["type"] = "object"
  if (schema["properties"] === undefined) schema["properties"] = {}
  return schema
}

/** A plugin's tool as its server lists it (`listedOn` for a server that isn't the board's own: with `readOnlyHint`). */
const listed = (tool: Tool.Any) => {
  const description = Tool.getDescription(tool)
  const base =
    description === undefined ? { name: tool.name, inputSchema: inputSchema(tool) } : { name: tool.name, description, inputSchema: inputSchema(tool) }
  return { ...base, annotations: { readOnlyHint: Context.get(tool.annotations, Tool.Readonly) } }
}

/** What the server is told of a plugin as it starts: `plugins.list`'s entry and what it needs to serve the rest. */
const describe = (l: Loaded) => {
  const parts = l.parts
  const pages = parts?.pages
  const mcp = parts?.mcp
  return {
    info: {
      id: l.plugin.id,
      name: l.plugin.name,
      version: l.plugin.version,
      description: l.plugin.description ?? null,
      nav: pages?.nav === undefined ? null : { title: pages.nav.title },
      settings: pages?.settings === undefined ? null : { title: pages.settings.title },
      task: pages?.task === true,
      mcp: mcp === undefined ? null : { tools: mcp.tools.map((t) => t.tool.name) },
      error: l.error,
    },
    pages: pages !== undefined,
    mcp:
      mcp === undefined
        ? null
        : {
            tools: mcp.tools.map((t) => listed(t.tool)),
            offers: mcp.tools.filter((t) => t.offer !== undefined).map((t) => t.tool.name),
            pre_approved: mcp.preApproved === true,
            max_request_bytes: mcp.maxRequestBytes ?? PLUGIN_BODY_LIMIT,
          },
    calls: Object.fromEntries(Object.entries(parts?.calls ?? {}).map(([name, call]) => [name, call.scope])),
    routes: (parts?.routes ?? []).map((r) => ({ method: r.method, path: r.path, auth: r.auth ?? "board" })),
  }
}

/** Where a plugin's route is kept: its plugin and its place in the plugin's `routes` (the `routes` `describe` sends). */
const routeKey = (plugin: string, index: number) => `${plugin}#${index}`

/**
 * A web handler for each started plugin's route, at `/plugins/<id><path>`, alone: the server matched the request to
 * that route and checked its auth, so only that route may answer it. A URL that route doesn't match (one the server read
 * differently: `..`, an escaped `.` or `/`, letters in another case) is a 404 here, never another route.
 */
const routeHandlers = (loaded: ReadonlyArray<Loaded>) =>
  new Map(
    loaded.flatMap((l) =>
      (l.parts?.routes ?? []).map((route, index) => {
        const plugin = l.plugin.id
        const handler = HttpRouter.toWebHandler(
          HttpRouter.use((router) =>
            router.add(route.method, `/plugins/${plugin}${route.path}`, (request) =>
              route.handle(request).pipe(Effect.annotateLogs({ module: "plugin", plugin })),
            ),
          ),
          { disableLogger: true },
        )
        return [routeKey(plugin, index), handler] as const
      }),
    ),
  )

const headersOf = (pairs: ReadonlyArray<readonly [string, string]>) => {
  const headers = new Headers()
  for (const [name, value] of pairs) headers.append(name, value)
  return headers
}

/** The host's answers to the server's questions, over the plugins `installed`. */
export const makeHandle = Effect.fnUntraced(function* (installed: ReadonlyArray<Plugin>) {
  const services = yield* Effect.context<HttpClient.HttpClient | FileSystem.FileSystem | Path.Path | Scope.Scope | Board>()
  const state = yield* Ref.make<{ readonly loaded: ReadonlyArray<Loaded>; readonly routes: ReturnType<typeof routeHandlers> | null }>({
    loaded: [],
    routes: null,
  })

  const startAll = Effect.fnUntraced(function* (facts: HostFacts) {
    const loaded: Array<Loaded> = []
    for (const plugin of installed) {
      const problem = pluginIdProblem(plugin.id) ?? (loaded.some((l) => l.plugin.id === plugin.id) ? `another plugin is called ${plugin.id}` : null)
      if (problem !== null) {
        yield* Effect.logError(`plugin ${plugin.id} isn't started: ${problem}`)
        loaded.push({ plugin, parts: null, error: problem })
        continue
      }
      const exit = yield* Effect.exit(start(plugin, facts).pipe(Effect.provideContext(services)))
      if (Exit.isFailure(exit)) {
        const error = Option.match(Cause.findErrorOption(exit.cause), { onNone: () => firstLine(exit.cause), onSome: (e) => e.message })
        yield* Effect.logError(`plugin ${plugin.id} failed to start: ${error}`, exit.cause)
        loaded.push({ plugin, parts: null, error })
        continue
      }
      loaded.push({ plugin, parts: exit.value, error: null })
      yield* Effect.logInfo(`plugin ${plugin.id} ${plugin.version} started`)
    }
    yield* Ref.set(state, { loaded, routes: routeHandlers(loaded) })
    return loaded.map(describe)
  })

  const started = Effect.fnUntraced(function* (id: string) {
    const parts = (yield* Ref.get(state)).loaded.find((l) => l.plugin.id === id)?.parts ?? null
    if (parts === null) return yield* PluginError.notFound(`plugin ${id} isn't running`)
    return parts
  })

  const toolOf = Effect.fnUntraced(function* (plugin: string, name: string) {
    const tool: PluginTool | undefined = (yield* started(plugin)).mcp?.tools.find((t) => t.tool.name === name)
    if (tool === undefined) return yield* PluginError.notFound(`${plugin} has no tool ${name}`)
    return tool
  })

  const handle: Handle = (method, params) => {
    switch (method) {
      case "start":
        return Effect.flatMap(decode(Params.start)(params), (p) => startAll({ root: p.root, hostId: p.host_id, hostName: p.host_name }))
      case "page":
        return Effect.gen(function* () {
          const p = yield* decode(Params.page)(params)
          const pages = (yield* started(p.plugin)).pages
          if (pages === undefined) return yield* PluginError.notFound(`${p.plugin} has no pages`)
          const result = yield* pages.render({ slot: p.slot, path: p.path, query: p.query, task_id: p.task_id, session: p.session })
          return result._tag === "Redirect"
            ? { type: "redirect", path: result.path }
            : { type: "html", title: result.title, html: result.html, empty: result.empty }
        })
      case "call":
        return Effect.gen(function* () {
          const p = yield* decode(Params.call)(params)
          const calls = (yield* started(p.plugin)).calls
          const call = calls === undefined || !Object.hasOwn(calls, p.method) ? undefined : calls[p.method]
          if (call === undefined) return yield* PluginError.notFound(`${p.plugin} has no call ${p.method}`)
          return yield* call.run(p.payload, p.session)
        })
      case "tool":
        return Effect.gen(function* () {
          const p = yield* decode(Params.tool)(params)
          const t = yield* toolOf(p.plugin, p.tool)
          if (t.offer !== undefined && !(yield* t.offer(p.call))) return yield* PluginError.failed(`${p.tool} isn't offered to this run`)
          return yield* t.run(p.args, p.call)
        })
      case "instructions":
        return Effect.gen(function* () {
          const p = yield* decode(Params.instructions)(params)
          const instructions = (yield* started(p.plugin)).mcp?.instructions
          if (typeof instructions !== "function") return instructions ?? null
          return p.run === null ? null : yield* instructions(p.run)
        })
      case "offer":
        return Effect.gen(function* () {
          const p = yield* decode(Params.offer)(params)
          const offer = (yield* toolOf(p.plugin, p.tool)).offer
          return offer === undefined ? true : yield* offer(p.run)
        })
      case "route":
        return Effect.gen(function* () {
          const p = yield* decode(Params.route)(params)
          const routes = (yield* Ref.get(state)).routes
          if (routes === null) return yield* PluginError.unavailable("the plugins haven't started")
          const handler = routes.get(routeKey(p.plugin, p.route))
          if (handler === undefined) return yield* PluginError.notFound(`${p.plugin} has no route ${p.route}`)
          const body = p.body === "" ? null : Base64.decode(p.body)
          if (body !== null && body._tag === "Failure") return yield* PluginError.invalid("the request's body isn't base64")
          const response = yield* Effect.promise(() =>
            handler.handler(new Request(p.url, { method: p.method, headers: headersOf(p.headers), body: body === null ? null : body.success })),
          )
          const bytes = new Uint8Array(yield* Effect.promise(() => response.arrayBuffer()))
          return { status: response.status, headers: [...response.headers.entries()], body: Base64.encode(bytes) }
        })
      default:
        return Effect.fail(PluginError.notFound(`the plugin host has no method ${method}`))
    }
  }
  return handle
})
