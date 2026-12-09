import { ByteSize, Config, Effect, FileSystem, Layer, Path } from "effect"
import { HttpIncomingMessage, HttpRouter, type HttpServerError, HttpServerRequest, HttpServerResponse, HttpStaticServer } from "effect/http"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { About } from "../settings/About.ts"

/** `GET /api/health`: `{ ok, host_id, version, protocol, capabilities, commit }`, with no token. */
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

/** Anything else under `/api` is not a route: a JSON 404, never the UI. */
export const ApiNotFound = HttpRouter.use(
  Effect.fn(function* (router) {
    yield* router.add("*", "/api/*", (request) =>
      Effect.succeed(HttpServerResponse.jsonUnsafe({ error: `no such API route: ${request.method} ${request.url}` }, { status: 404 })),
    )
  }),
)

/** The built UI of this checkout, beside the server: `apps/web/dist`. */
const checkoutUi = new URL("../../../web/dist/", import.meta.url)
/** G6.3: the GPUI web build of this checkout (rust/web/build.sh): `rust/web/dist`. */
const checkoutWeb = new URL("../../../../rust/web/dist/", import.meta.url)

/**
 * G6.3 (docs/plan/rust/06-switch.md): the cookie that picks the UI a browser gets, for the one release the React app
 * is kept as the way back: `react` for the React app, `gpui` for the GPUI one.
 */
export const UI_COOKIE = "huntaway_ui"

export type UiBuild = "react" | "gpui"

/** The UI a request's `Cookie` header asks for with `huntaway_ui`, if it does. */
export const cookieUi = (header: string | undefined): UiBuild | undefined => {
  for (const part of (header ?? "").split(";")) {
    const at = part.indexOf("=")
    if (at === -1 || part.slice(0, at).trim() !== UI_COOKIE) continue
    const value = part.slice(at + 1).trim()
    if (value === "react" || value === "gpui") return value
  }
  return undefined
}

/**
 * The GPUI build's policy: the page talks to this host only, whatever its `?server=` says, so it can't hand the board's
 * token to another (rust/client's `auth::PageServer`). `'self'` and this host's `ws(s)://` (by its `Host` header, where
 * that is a plain host), for a browser whose `'self'` doesn't cover websockets. Not in the page's own `<meta>`:
 * scripts/ui-compare.mjs serves the build itself and points it at a test server. rust/server/src/ui.rs `web_csp`.
 */
export const webCsp = (host: string | undefined): string =>
  host !== undefined && /^[A-Za-z0-9.:[\]-]+$/.test(host) ? `connect-src 'self' ws://${host} wss://${host}` : "connect-src 'self'"

/**
 * The built UI for everything not under `/api`, with the single-page fallback (docs/plan/inventory/07-server-root-api.md,
 * 7.4). `/assets/*` is immutable; everything else is `no-cache`. Files never leave the UI folder. With no UI folder,
 * a 404.
 *
 * G6.3: two builds, the React app (`--ui-dir`, else apps/web/dist; a release's `ui/`) and the GPUI web build
 * (`HUNTAWAY_WEB_DIR`, else the `web/` beside a given UI folder, as a release has it, else this checkout's
 * rust/web/dist). A page gets the GPUI build unless its `huntaway_ui` cookie says `react` (`HUNTAWAY_UI=react` makes
 * the React app the default); a build that isn't there gives way to the other. A file the chosen build doesn't have is
 * looked for in the other, so a page loaded before a switch still gets its own files.
 */
export const StaticUi = Layer.unwrap(
  Effect.gen(function* () {
    const config = yield* ServerConfig
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const webDir = yield* Config.String("HUNTAWAY_WEB_DIR").pipe(Config.withDefault(""))
    const defaultUi: UiBuild = (yield* Config.String("HUNTAWAY_UI").pipe(Config.withDefault(""))) === "react" ? "react" : "gpui"
    const reactRoot = config.uiDir ?? (yield* path.fromFileUrl(checkoutUi).pipe(Effect.orDie))
    const webRoot =
      webDir !== "" ? webDir : config.uiDir !== null ? path.join(path.dirname(config.uiDir), "web") : yield* path.fromFileUrl(checkoutWeb).pipe(Effect.orDie)
    const built = (root: string) => fs.exists(path.join(root, "index.html")).pipe(Effect.orElseSucceed(() => false))
    const hasReact = yield* built(reactRoot)
    const hasWeb = yield* built(webRoot)
    if (!hasReact && !hasWeb) {
      yield* Effect.logWarning(`no built UI in ${reactRoot}: run pnpm build, or give --ui-dir`)
      return HttpRouter.use(
        Effect.fn(function* (router) {
          yield* router.add("GET", "/*", HttpServerResponse.text("no UI here: run pnpm build", { status: 404 }))
        }),
      )
    }
    const builds = [...(hasReact ? ["react"] : []), ...(hasWeb ? ["gpui"] : [])].join(",")
    return HttpRouter.use(
      Effect.fn(function* (router) {
        const react = hasReact ? [{ serve: yield* HttpStaticServer.make({ root: reactRoot, spa: true }), web: false }] : []
        const web = hasWeb ? [{ serve: yield* HttpStaticServer.make({ root: webRoot, spa: true }), web: true }] : []
        yield* router.add("GET", "/*", (request) =>
          Effect.gen(function* () {
            const wanted = cookieUi(request.headers["cookie"]) ?? defaultUi
            const [first, ...rest] = wanted === "react" ? [...react, ...web] : [...web, ...react]
            if (first === undefined) return HttpServerResponse.text("no UI here: run pnpm build", { status: 404 })
            // The GPUI build's answers carry its policy: it talks to this host only.
            const serve = (build: (typeof rest)[number]) =>
              build.web
                ? servePrecompressed(build.serve, request).pipe(
                    Effect.map((r) => HttpServerResponse.setHeader(r, "content-security-policy", webCsp(request.headers["host"]))),
                  )
                : servePrecompressed(build.serve, request)
            const response = yield* rest.reduce((served, other) => served.pipe(Effect.catchIf(isNotFound, () => serve(other))), serve(first))
            const immutable = request.url.startsWith("/assets/") && !request.url.endsWith(".html")
            const vary = response.headers["vary"]
            return HttpServerResponse.setHeaders(response, {
              "cache-control": immutable ? "public, max-age=31536000, immutable" : "no-cache",
              // Which build answers depends on the cookie.
              vary: vary === undefined ? "Cookie" : `${vary}, Cookie`,
              // The builds this server has, for a page's "Use the new UI" switch (apps/web/src/state/uiBuild.ts).
              "x-huntaway-ui-builds": builds,
            })
          }).pipe(Effect.catch((e) => Effect.succeed(HttpServerResponse.text(e.message, { status: 404 })))),
        )
      }),
    )
  }),
)

/**
 * The types of the files the build compresses (apps/web/vite.config.ts, `precompress`), as `HttpStaticServer` gives
 * them: a compressed variant's own name (`.br`, `.gz`) says nothing of what it holds.
 */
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

/** The variants the build writes beside a file, in the order the server prefers them. */
const encodings = [
  { name: "br", suffix: ".br" },
  { name: "gzip", suffix: ".gz" },
] as const

/** Whether `Accept-Encoding` takes `name`: listed, or covered by `*`, with a q-value above 0 (RFC 9110, 12.5.3). */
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

/**
 * Serves a file of the UI as the build's `.br` or `.gz` beside it when the browser accepts that encoding, else as it is
 * (docs/plan/09-frontend.md, The bundle). A variant is served by the same static server under its own name, so its
 * ETag, its 304s and its ranges are its own; this puts back the file's type and says how it is encoded. With no
 * variant on disk (a build from before, a file too small to compress), the file itself.
 */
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
  // Every answer for a file that has variants depends on what the browser accepts, its 304s included.
  return Effect.map(chosen, (response) => HttpServerResponse.setHeader(response, "vary", "Accept-Encoding"))
}

/**
 * The largest request body read: an attachment's 10 MiB as base64 in one RPC, with room (docs/plan/inventory/
 * 07-server-root-api.md, 7.3). A larger one is answered 413 without being kept in memory; the RPC's own framing
 * refuses messages over 16 MiB anyway.
 */
export const MAX_BODY = ByteSize.mebibytes(16)

export const BodyLimit = HttpRouter.middleware((app) => Effect.provideService(app, HttpIncomingMessage.MaxBodySize, MAX_BODY), { global: true })
