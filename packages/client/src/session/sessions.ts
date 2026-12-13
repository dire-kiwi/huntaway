import { Cause, Context, Effect, Exit, Layer, Option, Predicate, Queue, Schedule, Stream } from "effect"
import { Headers } from "effect/http"
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity"
import { RpcClient, RpcMiddleware } from "effect/rpc"
import { Socket } from "effect/socket"
import { Auth, type Host, type HostId, PROTOCOL, RpcNdjson, Unavailable } from "@huntaway/contracts"
import { ClientRpcs, HostClient } from "./HostClient.ts"
import { connecting, HostSession, type SessionView } from "./HostSession.ts"

export type Transport = (host: HostId | null) => Layer.Layer<HostClient | HostSession, Unavailable>

export const socketSession = <E, R>(socket: Layer.Layer<Socket.Socket, E, R>, token: string | null): Layer.Layer<HostClient | HostSession, E, R> => {
  const hooks = Layer.effect(
    RpcClient.ConnectionHooks,
    HostSession.use(({ connected }) => Effect.succeed({ onConnect: Effect.asVoid(connected.open), onDisconnect: Effect.asVoid(connected.close) })),
  )
  const protocol = RpcClient.layerProtocolSocket({ retryTransientErrors: true }).pipe(Layer.provide(socket), Layer.provide(RpcNdjson), Layer.provide(hooks))
  const auth = RpcMiddleware.layerClient(Auth, ({ next, request }) =>
    next(token === null ? request : { ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${token}`) }),
  )
  return Layer.effect(HostClient, RpcClient.make(ClientRpcs, { flatten: true })).pipe(
    Layer.provide(protocol),
    Layer.provide(auth),
    Layer.provideMerge(HostSession.layer(false)),
  )
}

export const relayUrl = (serverUrl: string, ticket: string): string => `${serverUrl.replace(/\/api\/rpc\/?$/, "")}/api/relay/${encodeURIComponent(ticket)}`

const openError = (cause: unknown) => new Socket.SocketError({ reason: new Socket.SocketOpenError({ kind: "Unknown", cause }) })

export const relaySocket = <E, R>(
  serverUrl: string,
  ticket: Effect.Effect<string, E, R>,
): Effect.Effect<Socket.Socket, never, Socket.WebSocketConstructor | R> =>
  Effect.gen(function* () {
    const makeWs = yield* Socket.WebSocketConstructor
    return yield* Socket.fromWebSocket(
      Effect.acquireRelease(
        Effect.interruptible(ticket).pipe(
          Effect.mapError(openError),
          Effect.flatMap((t) => Effect.try({ try: () => makeWs(relayUrl(serverUrl, t)), catch: openError })),
        ),
        (ws) => Effect.sync(() => ws.close(1000)),
      ),
    )
  })

export const serverUrlAtom: Atom.Writable<string> = Atom.make("").pipe(Atom.keepAlive)
export const tokenAtom: Atom.Writable<string | null> = Atom.make<string | null>(null).pipe(Atom.keepAlive)
export const tokenPendingAtom: Atom.Writable<boolean> = Atom.make(false).pipe(Atom.keepAlive)
export const transportAtom: Atom.Writable<Transport | null> = Atom.make<Transport | null>(null).pipe(Atom.keepAlive)

const ownLayerAtom: Atom.Atom<Layer.Layer<HostClient | HostSession, Unavailable>> = Atom.make((get) => {
  const transport = get(transportAtom)
  if (transport) return transport(null)
  return socketSession(Socket.layerWebSocket(get(serverUrlAtom)).pipe(Layer.provide(Socket.layerWebSocketConstructorGlobal)), get(tokenAtom))
}).pipe(Atom.keepAlive)

export const hubRuntime: Atom.AtomRuntime<HostClient | HostSession, Unavailable> = Atom.runtime((get) => get(ownLayerAtom))

export const hubHealthAtom = hubRuntime
  .atom(HostClient.use((c) => c("public.health", undefined).pipe(Effect.retry({ schedule: Schedule.spaced("1 second") }))))
  .pipe(Atom.keepAlive)

export const localHostIdAtom: Atom.Atom<HostId | null> = Atom.make((get) => {
  const health = get(hubHealthAtom)
  return AsyncResult.isSuccess(health) ? health.value.host_id : null
}).pipe(Atom.keepAlive)

const watchHosts: Stream.Stream<ReadonlyArray<Host>, never, HostClient | HostSession> = Stream.callback<ReadonlyArray<Host>, never, HostClient | HostSession>(
  (queue) =>
    Effect.gen(function* () {
      const client = yield* HostClient
      const session = yield* HostSession
      yield* Effect.yieldNow
      while (true) {
        let heard = false
        const exit = yield* client("hub.hosts.watch", undefined).pipe(
          Stream.runForEach((hosts) => {
            heard = true
            return Queue.offer(queue, hosts)
          }),
          Effect.exit,
        )
        if (Exit.isFailure(exit)) {
          if (Cause.hasInterruptsOnly(exit.cause)) return yield* Effect.interrupt
          if (Predicate.isTagged(Option.getOrUndefined(Cause.findErrorOption(exit.cause)), "Unauthorized")) return yield* Effect.void
        }
        yield* session.connected.await
        if (!heard) yield* Effect.sleep("1 second")
      }
    }),
  { bufferSize: 1, strategy: "sliding" },
)

export const hubHostsAtom: Atom.Atom<AsyncResult.AsyncResult<ReadonlyArray<Host>, Unavailable | Cause.NoSuchElementError>> = hubRuntime
  .atom(watchHosts)
  .pipe(Atom.keepAlive)

const noHosts: ReadonlyArray<Host> = []
export const hubHostListAtom: Atom.Atom<ReadonlyArray<Host>> = Atom.make((get) => AsyncResult.getOrElse(get(hubHostsAtom), () => noHosts)).pipe(Atom.keepAlive)

const needsUpdate = (h: Pick<Host, "local" | "protocol" | "status">): boolean =>
  !h.local && (h.status === "needs_update" || (h.protocol !== null && h.protocol !== PROTOCOL))

const requestRelayTicket = (host: HostId, path?: string): Effect.Effect<string, Unavailable, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const hub = yield* Atom.getResult(hubRuntime, { suspendOnWaiting: true })
    const { ticket } = yield* Context.get(hub, HostClient)("hub.hosts.openRelay", path === undefined ? { host_id: host } : { host_id: host, path }).pipe(
      Effect.mapError((e) => new Unavailable({ what: `host ${host}`, reason: `the hub gave no relay ticket (${e._tag})` })),
    )
    return ticket
  })

const openRelay = (host: HostId): Effect.Effect<string, Unavailable, AtomRegistry.AtomRegistry> =>
  Atom.toStream(hubHostListAtom).pipe(
    Stream.filter((hosts) => hosts.some((h) => h.id === host && h.connected)),
    Stream.runHead,
    Effect.andThen(requestRelayTicket(host)),
  )

export const hostRuntime: (host: HostId) => Atom.AtomRuntime<HostClient | HostSession, Unavailable> = Atom.family((host: HostId) =>
  Atom.runtime((get): Layer.Layer<HostClient | HostSession, Unavailable, AtomRegistry.AtomRegistry> => {
    if (host === get.once(localHostIdAtom)) return get(ownLayerAtom)
    const transport = get(transportAtom)
    if (transport) return transport(host)
    return socketSession(
      Layer.effect(Socket.Socket, relaySocket(get(serverUrlAtom), openRelay(host))).pipe(Layer.provide(Socket.layerWebSocketConstructorGlobal)),
      null,
    )
  }),
)

const sessionRef = Atom.family((host: HostId) => hostRuntime(host).subscriptionRef(HostSession.use((s) => Effect.succeed(s.view))))

const needsUpdateEntry = Atom.family((host: HostId) => Atom.make((get) => get(hubHostListAtom).find((h) => h.id === host && needsUpdate(h))))

export const hostSessionAtom: (host: HostId) => Atom.Atom<SessionView> = Atom.family((host: HostId) =>
  Atom.make((get): SessionView => {
    const outdated = get(needsUpdateEntry(host))
    if (outdated) return { state: { _tag: "needs_update", protocol: outdated.protocol ?? 0 }, info: null }
    return AsyncResult.getOrElse(get(sessionRef(host)), () => connecting)
  }).pipe(Atom.keepAlive),
)

export const hostSocketUrl = (host: HostId, path: string, search = ""): Effect.Effect<string, Unavailable, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const server = yield* Atom.get(serverUrlAtom)
    const local = yield* Atom.get(localHostIdAtom)
    if (local === null || local === host) return `${server.replace(/\/api\/rpc\/?$/, "")}${path}${search}`
    return relayUrl(server, yield* requestRelayTicket(host, path))
  })

export const hubSshKeyAtom = hubRuntime.atom(HostClient.use((c) => c("hub.hosts.sshKey", undefined)))
export const hubJoinAtom = Atom.family((url: string) => hubRuntime.atom(HostClient.use((c) => c("hub.hosts.join", { url }))))
export const nearbyHostsAtom = hubRuntime.atom(HostClient.use((c) => c("hub.hosts.discover", undefined)))
