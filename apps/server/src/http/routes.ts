import { ByteSize, Clock, Deferred, Duration, Effect, FileSystem, Layer, Option, Path, Redacted } from "effect"
import { HttpIncomingMessage, HttpMiddleware, HttpRouter, type HttpServerError, HttpServerRequest, HttpServerResponse, HttpStaticServer } from "effect/http"
import { MAX_BODY as HOOK_MAX_BODY } from "../automations/model.ts"
import { Webhooks } from "../automations/Webhooks.ts"
import { LinkConnections } from "../hosts/LinkConnections.ts"
import { acceptWith, pipe } from "../hosts/pipe.ts"
import { Relay } from "../hosts/Relay.ts"
import { LanguageServers } from "../lsp/LanguageServers.ts"
import { Identity } from "../platform/Identity.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { Plugins } from "../plugins/Plugins.ts"
import { bearer, sameSecret } from "../rpc/AuthLive.ts"
import { About } from "../settings/About.ts"
import { Terminals } from "../terminal/Terminals.ts"
import { size } from "../terminal/tmux.ts"

const json = (status: number, body: unknown) => HttpServerResponse.jsonUnsafe(body, { status })
const one = (v: string | ReadonlyArray<string> | undefined): string | undefined => (typeof v === "string" ? v : v?.[0])

export const HealthRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const about = yield* About
    yield* router.add(
      "GET",
      "/api/health",
      Effect.map(about.health, (health) => HttpServerResponse.jsonUnsafe(health)),
    )
  }),
)

export const ApiNotFound = HttpRouter.use(
  Effect.fn(function* (router) {
    yield* router.add("*", "/api/*", (request) => Effect.succeed(json(404, { error: `no such API route: ${request.method} ${request.url}` })))
  }),
)

const checkoutUi = new URL("../../../web/dist/", import.meta.url)

export const StaticUi = Layer.unwrap(
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const root = config.uiDir ?? (yield* path.fromFileUrl(checkoutUi).pipe(Effect.orDie))
    const hasUi = yield* fs.exists(path.join(root, "index.html")).pipe(Effect.orElseSucceed(() => false))
    if (!hasUi) {
      yield* Effect.logWarning(`no built UI in ${root}: run pnpm build, or give --ui-dir`)
      return HttpRouter.use(
        Effect.fn(function* (router) {
          yield* router.add("GET", "/*", HttpServerResponse.text("no UI here: run pnpm build", { status: 404 }))
        }),
      )
    }
    return HttpRouter.use(
      Effect.fn(function* (router) {
        const serve = yield* HttpStaticServer.make({ root, spa: true })
        yield* router.add("GET", "/*", (request) =>
          Effect.gen(function* () {
            const response = yield* servePrecompressed(serve, request)
            const immutable = request.url.startsWith("/assets/") && !request.url.endsWith(".html")
            return HttpServerResponse.setHeader(response, "cache-control", immutable ? "public, max-age=31536000, immutable" : "no-cache")
          }).pipe(Effect.catch((e) => Effect.succeed(HttpServerResponse.text(e.message, { status: 404 })))),
        )
      }),
    )
  }),
)

const compressibleTypes: Record<string, string> = {
  js: "text/javascript; charset=utf-8",
  mjs: "text/javascript; charset=utf-8",
  css: "text/css; charset=utf-8",
  html: "text/html; charset=utf-8",
  svg: "image/svg+xml; charset=utf-8",
  json: "application/json; charset=utf-8",
  webmanifest: "application/manifest+json",
  txt: "text/plain; charset=utf-8",
  xml: "application/xml; charset=utf-8",
  ttf: "font/ttf",
  wasm: "application/wasm",
}

const encodings = [
  { name: "br", suffix: ".br" },
  { name: "gzip", suffix: ".gz" },
] as const

export const acceptsEncoding = (header: string | undefined, name: string): boolean => {
  if (header === undefined) return false
  let wildcard: boolean | undefined
  for (const part of header.toLowerCase().split(",")) {
    const [coding = "", ...params] = part.split(";").map((s) => s.trim())
    const q = params.find((p) => p.startsWith("q="))
    const accepted = q === undefined || Number(q.slice(2)) > 0
    if (coding === name) return accepted
    if (coding === "*") wildcard = accepted
  }
  return wildcard === true
}

const isNotFound = (e: HttpServerError.HttpServerError): boolean => e.reason._tag === "RouteNotFound"

const servePrecompressed = (
  serve: Effect.Effect<HttpServerResponse.HttpServerResponse, HttpServerError.HttpServerError, HttpServerRequest.HttpServerRequest>,
  request: HttpServerRequest.HttpServerRequest,
): Effect.Effect<HttpServerResponse.HttpServerResponse, HttpServerError.HttpServerError> => {
  const plain = Effect.provideService(serve, HttpServerRequest.HttpServerRequest, request)
  const queryAt = request.url.indexOf("?")
  const pathname = queryAt === -1 ? request.url : request.url.slice(0, queryAt)
  const query = queryAt === -1 ? "" : request.url.slice(queryAt)
  const extension = pathname.slice(pathname.lastIndexOf(".") + 1).toLowerCase()
  const type = pathname.includes(".") ? compressibleTypes[extension] : undefined
  if (type === undefined) return plain
  const accept = request.headers["accept-encoding"]
  const chosen = encodings
    .filter((encoding) => acceptsEncoding(accept, encoding.name))
    .reduceRight(
      (fallback, encoding) =>
        Effect.provideService(serve, HttpServerRequest.HttpServerRequest, request.modify({ url: `${pathname}${encoding.suffix}${query}` })).pipe(
          Effect.map((response) =>
            response.status === 200 || response.status === 206
              ? HttpServerResponse.setHeaders(response, { "content-type": type, "content-encoding": encoding.name })
              : response,
          ),
          Effect.catchIf(isNotFound, () => fallback),
        ),
      plain,
    )
  return Effect.map(chosen, (response) => HttpServerResponse.setHeader(response, "vary", "Accept-Encoding"))
}

export const MAX_BODY = ByteSize.mebibytes(16)
export const BodyLimit = HttpRouter.middleware((app) => Effect.provideService(app, HttpIncomingMessage.MaxBodySize, MAX_BODY), { global: true })

export const isCompressibleType = (contentType: string): boolean => {
  const semi = contentType.indexOf(";")
  const type = (semi === -1 ? contentType : contentType.slice(0, semi)).trim().toLowerCase()
  if (type === "text/event-stream") return false
  if (type.startsWith("text/")) return true
  return (
    type === "application/x-ndjson" ||
    type === "application/json" ||
    type === "application/javascript" ||
    type === "application/xml" ||
    type === "image/svg+xml" ||
    type === "application/wasm" ||
    type.endsWith("+json") ||
    type.endsWith("+xml")
  )
}

export const ResponseCompression = HttpRouter.middleware(
  HttpMiddleware.compression({
    algorithms: ["br", "gzip", "deflate"],
    minSize: 1024,
    compressible: isCompressibleType,
    levels: { br: 4, gzip: 6, deflate: 6 },
  }),
  { global: true },
)

export const LinkStreamRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const connections = yield* LinkConnections
    const identity = yield* Identity
    const hubToken = Redacted.value(identity.hubToken)
    yield* router.add(
      "GET",
      "/api/link/stream/:id",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest
        const given = bearer(request.headers["authorization"])
        if (given === null || !(sameSecret(given, hubToken) || sameSecret(given, Redacted.value(identity.token)))) return json(401, { error: "unauthorized" })
        const waiting = yield* connections.arrived((yield* HttpRouter.params)["id"] ?? "")
        if (Option.isNone(waiting)) return json(404, { error: "no such request for a socket" })
        const end = yield* acceptWith({ compress: waiting.value.compress })
        const done = yield* Deferred.make<void>()
        yield* Deferred.succeed(waiting.value.handoff, { end, done })
        yield* Deferred.await(done)
        return HttpServerResponse.empty()
      }).pipe(Effect.catchTag("HttpServerError", () => Effect.succeed(HttpServerResponse.empty({ status: 400 })))),
    )
  }),
)

export const RelayRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const relay = yield* Relay
    yield* router.add(
      "GET",
      "/api/relay/:ticket",
      Effect.gen(function* () {
        const taken = yield* Effect.result(relay.take((yield* HttpRouter.params)["ticket"] ?? ""))
        if (taken._tag === "Failure") return json(503, { error: `host ${taken.failure.host_name} is offline` })
        const opened = taken.success
        if (Option.isNone(opened)) return json(404, { error: "no such relay ticket, or it was used or has expired" })
        const client = yield* acceptWith({ compress: opened.value.compress })
        const host = yield* opened.value.end
        const left = Duration.millis(Math.max(0, opened.value.expires - (yield* Clock.currentTimeMillis)))
        yield* Effect.raceFirst(pipe(client, host).pipe(Effect.timeoutOption(left)), opened.value.revoked)
        return HttpServerResponse.empty()
      }).pipe(Effect.catchTag("HttpServerError", () => Effect.succeed(HttpServerResponse.empty({ status: 400 })))),
    )
  }),
)

export const LspRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const servers = yield* LanguageServers
    yield* router.add("GET", "/api/lsp/:ticket", (request) =>
      Effect.gen(function* () {
        return yield* servers.serve((yield* HttpRouter.params)["ticket"] ?? "", request.upgrade).pipe(
          Effect.as(HttpServerResponse.empty()),
          Effect.catchTag("LspTicketInvalid", () => Effect.succeed(json(403, { error: "no such language server ticket, or it expired" }))),
          Effect.orDie,
        )
      }),
    )
  }),
)

export const TerminalRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const terminals = yield* Terminals
    yield* router.add("GET", "/api/terminal/:ticket", (request) =>
      Effect.gen(function* () {
        const ticket = (yield* HttpRouter.params)["ticket"] ?? ""
        const query = yield* HttpServerRequest.ParsedSearchParams
        return yield* terminals.serve(ticket, { cols: size(one(query["cols"]), 80), rows: size(one(query["rows"]), 24) }, request.upgrade).pipe(
          Effect.as(HttpServerResponse.empty()),
          Effect.catchTags({
            TicketInvalid: () => Effect.succeed(json(403, { error: "no such terminal ticket, or it expired" })),
            TaskNotFound: (e) => Effect.succeed(json(404, { error: `task ${e.id} not found` })),
            TerminalUnavailable: (e) => Effect.succeed(json(503, { error: e.reason })),
          }),
          Effect.orDie,
        )
      }),
    )
  }),
)

export const WebhookRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const webhooks = yield* Webhooks
    const handler = Effect.fnUntraced(function* (request: HttpServerRequest.HttpServerRequest) {
      const { id, token } = yield* HttpRouter.params
      if (id === undefined || token === undefined) return json(404, { error: "no such webhook" })
      const body = yield* Effect.option(Effect.provideService(request.arrayBuffer, HttpIncomingMessage.MaxBodySize, ByteSize.bytes(HOOK_MAX_BODY)))
      if (Option.isNone(body)) return json(413, { error: `the body is over ${HOOK_MAX_BODY} bytes` })
      const q = request.url.indexOf("?")
      const answer = yield* webhooks.deliver(id, token, request.headers, q < 0 ? null : request.url.slice(q + 1), new Uint8Array(body.value))
      return json(answer.status, answer.body)
    })
    yield* router.add("POST", "/api/hooks/:id/:token", (request) => handler(request).pipe(Effect.annotateLogs({ module: "webhooks" })))
  }),
)

export const PluginRoutes = HttpRouter.use(
  Effect.fn(function* (router) {
    const plugins = yield* Plugins
    const identity = yield* Identity
    const token = Redacted.value(identity.token)
    for (const { plugin, route } of plugins.routes) {
      yield* router.add(route.method, `/plugins/${plugin}${route.path}`, (request) => {
        if (route.auth !== "public") {
          const given = bearer(request.headers["authorization"])
          if (given === null || !sameSecret(given, token)) return Effect.succeed(json(401, { error: "unauthorized" }))
        }
        return route.handle(request).pipe(Effect.annotateLogs({ module: "plugin", plugin }))
      })
    }
  }),
)
