import { Context, Deferred, Duration, Effect, FiberSet, Layer, Redacted, Ref, Stream } from "effect"
import { HttpServer } from "effect/http"
import { LINK_HEADER, SESSION_HEADER } from "@huntaway/contracts"
import type { LinkHello, OpenStream } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { About } from "../settings/About.ts"
import { backoffLoop, helloOf, LinkConnections, peerClient, STREAM_PATH, without, wsUrl } from "./LinkConnections.ts"
import type { PeerClient } from "./LinkConnections.ts"
import { dial, pipe, speaksRpc, SPLIT_AT } from "./pipe.ts"
import { SessionSeal } from "./SessionSeal.ts"

export type Hub = { readonly url: string; readonly hello: LinkHello; readonly client: PeerClient }

export class Hubs extends Context.Service<Hubs>()("huntaway-server/hosts/Hubs", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const identity = yield* Identity
    const about = yield* About
    const seal = yield* SessionSeal
    const connections = yield* LinkConnections
    const hubs = yield* Ref.make<ReadonlyMap<string, Hub>>(new Map())
    const hubToken = config.hubToken === null ? null : Redacted.value(config.hubToken)

    const answer = (local: string, url: string, hub: LinkHello, req: OpenStream) =>
      Effect.gen(function* () {
        if (!STREAM_PATH.test(req.path) || hubToken === null) return
        const sealed = yield* seal.seal(identity.token, req.session)
        const here = yield* dial(wsUrl(local, req.path), { headers: { [LINK_HEADER]: hub.host_id, [SESSION_HEADER]: sealed } })
        const there = yield* dial(wsUrl(url, `/api/link/stream/${req.id}`), { headers: { authorization: `Bearer ${hubToken}` }, compress: speaksRpc(req.path) })
        yield* pipe(there, here, speaksRpc(req.path) ? { split: SPLIT_AT } : {})
      })

    const attempt = (local: string, url: string, token: string) =>
      Effect.gen(function* () {
        const disconnected = yield* Deferred.make<void>()
        const client = yield* peerClient(wsUrl(url, "/api/rpc"), {}, token, disconnected)
        const mine = helloOf(yield* about.info)
        const theirs = yield* client("link.hello", mine).pipe(Effect.timeout("10 seconds"))
        yield* Ref.update(hubs, (all) => new Map(all).set(url, { url, hello: theirs, client }))
        yield* Effect.addFinalizer(() => Ref.update(hubs, (all) => without(all, url)))
        const answers = yield* FiberSet.make()
        yield* Effect.logInfo(`dialled in to hub ${theirs.name} at ${url}`)
        yield* Effect.forkScoped(connections.viaHub(url, theirs, client))
        yield* Effect.raceFirst(
          client("link.attach", mine).pipe(Stream.runForEach((req) => FiberSet.run(answers, answer(local, url, theirs, req).pipe(Effect.ignore)))),
          Deferred.await(disconnected),
        )
      }).pipe(Effect.scoped)

    return {
      connected: Effect.map(Ref.get(hubs), (all) => [...all.values()]),
      start: Effect.fn("Hubs.start")(function* (local: string) {
        if (hubToken === null) {
          if (config.hubs.length > 0) yield* Effect.logWarning("--hub is given without --hub-token: not dialling in")
          return
        }
        for (const url of config.hubs)
          yield* backoffLoop(
            attempt(local, url, hubToken).pipe(
              Effect.catchTag("LinkRefused", (e) => Effect.logWarning(`hub ${url} refused this host: ${e.reason}`)),
              Effect.catch((e) => Effect.logInfo(`hub ${url}: ${e._tag === "TimeoutError" ? "no answer" : "can't reach it"}`)),
            ),
            Duration.toMillis(Duration.minutes(1)),
          ).pipe(Effect.forkScoped)
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly dialIn = Layer.effectDiscard(
    Effect.gen(function* () {
      const hubs = yield* Hubs
      const connections = yield* LinkConnections
      const address = (yield* HttpServer.HttpServer).address
      if (address._tag === "UnixPathAddress") return
      const local = HttpServer.formatAddress(address).replace("//0.0.0.0:", "//127.0.0.1:").replace("//[::]:", "//[::1]:")
      yield* connections.listening(local)
      yield* hubs.start(local)
    }),
  )
}
