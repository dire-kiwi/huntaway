import { Effect } from "effect"
import type { Scope } from "effect"
import { HttpClient } from "effect/http"
import type { buildConnector } from "undici"
import { Invalid } from "@huntaway/contracts"

const SOCKS_PORT = "1080"
const SCHEMES: ReadonlySet<string> = new Set(["socks5:", "socks5h:", "socks:"])
const refuse = (reason: string) => Effect.fail(new Invalid({ field: "socks_proxy", reason }))

export const checkSocksProxy = (given: string): Effect.Effect<string | null, Invalid> => {
  const text = given.trim()
  if (text === "") return Effect.succeed(null)
  const url = URL.parse(text)
  if (url === null || !SCHEMES.has(url.protocol) || url.hostname === "") return refuse("give a SOCKS5 proxy's address, like socks5://127.0.0.1:1080")
  if (url.username !== "" || url.password !== "") return refuse("no user or password: the browser can't sign in to a SOCKS proxy")
  if ((url.pathname !== "" && url.pathname !== "/") || url.search !== "" || url.hash !== "") return refuse("a host and port only, like socks5://127.0.0.1:1080")
  return Effect.succeed(`socks5://${url.hostname}:${url.port === "" ? SOCKS_PORT : url.port}`)
}

const bare = (hostname: string) => hostname.replace(/^\[(.*)\]$/u, "$1")

export const isLoopback = (hostname: string): boolean => {
  const h = bare(hostname.toLowerCase())
  return h === "localhost" || h.endsWith(".localhost") || h === "::1" || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/u.test(h)
}

export const proxiedTo = (proxy: string | null | undefined, url: string): proxy is string => {
  if (proxy == null) return false
  const to = URL.parse(url)
  return to !== null && !isLoopback(to.hostname)
}

const toProxy = (build: typeof buildConnector): buildConnector.connector => {
  const connect = build({ timeout: 5000 })
  return (options, callback) =>
    connect({ ...options, hostname: bare(options.hostname), ...(options.host === undefined ? {} : { host: bare(options.host) }) }, callback)
}

/** Lazy-loads undici/NodeHttpClient on first proxied request. */
export const socksClient = (proxy: string): Effect.Effect<HttpClient.HttpClient, never, Scope.Scope> =>
  Effect.gen(function* () {
    const [{ buildConnector, Socks5ProxyAgent }, NodeHttpClient] = yield* Effect.promise(() =>
      Promise.all([import("undici"), import("@effect/platform-node/NodeHttpClient")]),
    )
    const agent = yield* Effect.acquireRelease(
      Effect.sync(() => new Socks5ProxyAgent(proxy, { connect: toProxy(buildConnector) })),
      (made) => Effect.promise(() => made.destroy().catch(() => undefined)),
    )
    return HttpClient.followRedirects(yield* Effect.provideService(NodeHttpClient.makeUndici, NodeHttpClient.Dispatcher, agent), 20)
  })

export const chromeProxyArgs = (proxy: string | null): ReadonlyArray<string> => (proxy === null ? [] : [`--proxy-server=${proxy}`])
