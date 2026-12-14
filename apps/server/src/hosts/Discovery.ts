import { Context, Duration, Effect, Layer, Option, Schema } from "effect"
import { HttpClient, HttpClientRequest, HttpServer } from "effect/http"
import { PROTOCOL } from "@huntaway/contracts"
import type { FoundHost, Host } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import type { Found } from "./discovery/dns.ts"
import { browse, respond } from "./discovery/mdns.ts"
import type { Probed } from "./discovery/mdns.ts"
import { Tailscale } from "./discovery/Tailscale.ts"
import { Udp } from "./discovery/Udp.ts"
import { LinkConnections } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"
import type { LinkRow } from "./LinkRepo.ts"

export const MESH_TIMEOUT = Duration.seconds(4)
const decodeHealth = Schema.decodeUnknownEffect(
  Schema.fromJsonString(
    Schema.Struct({
      ok: Schema.Literal(true),
      host_id: Schema.optional(Schema.NullOr(Schema.String)),
      version: Schema.optional(Schema.NullOr(Schema.String)),
      protocol: Schema.optional(Schema.NullOr(Schema.Int)),
      capabilities: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
    }),
  ),
)
const bare = (url: string) => url.replace(/\/+$/, "")

export const markDiscovered = (me: string, links: ReadonlyArray<LinkRow>, hosts: ReadonlyArray<Found>): Array<FoundHost> => {
  const ids = new Set<string>(links.map((l) => l.id))
  const urls = new Set(links.flatMap((l) => (l.url === null ? [] : [bare(l.url)])))
  return hosts
    .filter((h) => h.host_id !== me)
    .map((h): FoundHost => Object.assign({}, h, { linked: (h.host_id !== null && ids.has(h.host_id)) || urls.has(h.url) }))
}

export const meshCandidates = (
  me: string,
  linked: ReadonlySet<string>,
  lists: ReadonlyArray<{ readonly through: string; readonly hosts: ReadonlyArray<Host> }>,
): Array<{ readonly through: string; readonly host: Host; readonly url: string }> => {
  const seen = new Set<string>()
  const out: Array<{ readonly through: string; readonly host: Host; readonly url: string }> = []
  for (const { through, hosts } of lists) {
    for (const host of hosts) {
      if (host.local || host.url === null || host.id === me || linked.has(host.id) || seen.has(host.id) || !/^https?:\/\/[^/]/.test(host.url)) continue
      seen.add(host.id)
      out.push({ through, host, url: bare(host.url) })
    }
  }
  return out
}

export class Discovery extends Context.Service<Discovery>()("huntaway-server/hosts/Discovery", {
  make: Effect.gen(function* () {
    const udp = yield* Udp
    const tailscale = yield* Tailscale
    const http = yield* HttpClient.HttpClient
    const connections = yield* LinkConnections
    const repo = yield* LinkRepo
    const me: string = (yield* Identity).hostId
    const config = yield* ServerConfig

    const probe = (url: string, timeout: Duration.Input) =>
      http.execute(HttpClientRequest.get(`${bare(url)}/api/health`)).pipe(
        Effect.flatMap((res) => (res.status === 200 ? res.text : Effect.succeed(""))),
        Effect.flatMap(decodeHealth),
        Effect.map((h): Probed => ({
          host_id: h.host_id ?? null,
          version: h.version ?? null,
          protocol: h.protocol ?? null,
          capabilities: h.capabilities ?? [],
        })),
        Effect.timeoutOption(timeout),
        Effect.map(Option.getOrNull),
        Effect.orElseSucceed(() => null),
      )

    const throughLinks = Effect.gen(function* () {
      const names = new Map<string, string>((yield* repo.list).map((r) => [r.id, r.name]))
      const lives = (yield* connections.connected).filter((live) => live.hello.protocol === PROTOCOL)
      const lists = yield* Effect.forEach(
        lives,
        (live) =>
          live.client("hub.hosts.list", undefined).pipe(
            Effect.timeoutOption(MESH_TIMEOUT),
            Effect.map((hosts) => ({ through: names.get(live.id) ?? live.hello.name, hosts: Option.getOrElse(hosts, () => []) })),
            Effect.orElseSucceed(() => ({ through: live.hello.name, hosts: [] })),
          ),
        { concurrency: "unbounded" },
      )
      const found = yield* Effect.forEach(
        meshCandidates(me, new Set(names.keys()), lists),
        ({ through, host, url }) =>
          Effect.map(probe(url, MESH_TIMEOUT), (p): Array<Found> =>
            p === null || p.host_id !== host.id
              ? []
              : [{ host_id: host.id, name: host.name, url, via: "mesh", through, version: host.version, protocol: p.protocol, capabilities: p.capabilities }],
          ),
        { concurrency: "unbounded" },
      )
      return found.flat()
    })

    const nearby = config.noDiscovery
      ? Effect.succeed({ hosts: [] as ReadonlyArray<Found>, tailscale: false })
      : Effect.flatMap(tailscale.peers, (peers) => browse({ httpPort: config.port === 0 ? 7879 : config.port, peers, probe })).pipe(
          Effect.provideService(Udp, udp),
        )

    return {
      discover: Effect.gen(function* () {
        const [{ hosts, tailscale: up }, meshed] = yield* Effect.all([nearby, throughLinks], { concurrency: 2 })
        const ids = new Set(hosts.flatMap((h) => (h.host_id === null ? [] : [h.host_id])))
        const urls = new Set(hosts.map((h) => h.url))
        const all = [...hosts, ...meshed.filter((h) => !(h.host_id !== null && ids.has(h.host_id)) && !urls.has(h.url))]
        return { tailscale: up, hosts: markDiscovered(me, yield* repo.list, all) }
      }).pipe(Effect.withSpan("Discovery.discover")),
      probe,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly responder = Layer.effectDiscard(
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const identity = yield* Identity
      const server = yield* HttpServer.HttpServer
      const loopbackOnly = ["127.0.0.1", "::1", "localhost"].includes(config.host) || config.host.startsWith("127.")
      if (config.noDiscovery || loopbackOnly || server.address._tag === "UnixPathAddress") return
      const address = /^\d+\.\d+\.\d+\.\d+$/.test(config.host) && config.host !== "0.0.0.0" ? config.host : undefined
      const started = yield* respond(
        Effect.succeed({
          host_id: identity.hostId,
          host_name: identity.hostName,
          port: server.address.port,
          address,
          version: config.version,
          protocol: PROTOCOL,
        }),
      )
      if (started === null) yield* Effect.logWarning("discovery: can't answer on UDP 5353; other hosts won't find this one")
    }),
  )
}
