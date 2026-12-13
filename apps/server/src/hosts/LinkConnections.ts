import {
  Clock,
  Context,
  Deferred,
  Duration,
  Effect,
  FiberMap,
  FiberSet,
  Latch,
  Layer,
  Option,
  Queue,
  Redacted,
  Ref,
  Schedule,
  Stream,
  SubscriptionRef,
} from "effect"
import type { Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { Hex } from "effect/encoding"
import { Headers } from "effect/http"
import { RpcClient, RpcMiddleware } from "effect/rpc"
import type { Rpc, RpcClientError, RpcGroup } from "effect/rpc"
import { Socket } from "effect/socket"
import {
  Auth,
  boardScopes,
  Capability,
  HostOffline,
  LinkId,
  LinkRefused,
  LINK_HEADER,
  PeerRpcs,
  PROTOCOL,
  RpcNdjson,
  SESSION_HEADER,
} from "@huntaway/contracts"
import type { AssertedSession, HostInfo, LinkHello, LinkStatus, OpenStream, SessionShape, Timestamp } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Events } from "../platform/Events.ts"
import { Identity } from "../platform/Identity.ts"
import { About } from "../settings/About.ts"
import { LinkRepo } from "./LinkRepo.ts"
import type { LinkRow } from "./LinkRepo.ts"
import { dial, layerRpcWebSocketConstructor, pipe, speaksRpc, SPLIT_AT } from "./pipe.ts"
import type { Pipeable } from "./pipe.ts"
import { SessionSeal } from "./SessionSeal.ts"
import { Ssh } from "./Ssh.ts"

export type PeerClient = RpcClient.RpcClient.Flat<RpcGroup.Rpcs<typeof PeerRpcs>, RpcClientError.RpcClientError>
export type Via = "dialled" | "dial-in" | "reverse" | "hub"
export type LinkView = {
  readonly status: LinkStatus
  readonly reason: string | null
  readonly hello: LinkHello | null
  readonly last_message_at: Timestamp | null
  readonly via: Via | null
}
export type Live = {
  readonly id: LinkId
  readonly hello: LinkHello
  readonly client: PeerClient
  readonly via: Via
  readonly open: (path: string, session: AssertedSession, compress?: boolean) => Effect.Effect<Pipeable, HostOffline, Scope.Scope>
}
type Registered = Live & { readonly drop: (reason: string) => Effect.Effect<void> }
export type Handoff = { readonly end: Pipeable; readonly done: Deferred.Deferred<void> }
export type PendingStream = { readonly handoff: Deferred.Deferred<Handoff>; readonly compress: boolean }

const initialView: LinkView = { status: "connecting", reason: null, hello: null, last_message_at: null, via: null }
export const without = <K, V>(all: ReadonlyMap<K, V>, key: K): ReadonlyMap<K, V> => new Map([...all].filter(([k]) => k !== key))

export const STREAM_PATH = /^\/api\/(rpc|(terminal|browser)\/[A-Za-z0-9_-]{1,200}|relay\/[0-9a-f]{64})$/
export const PING = "20 seconds"
export const SILENCE = "60 seconds"
const STREAM_TIMEOUT = "30 seconds"
const ATTACH_LASTED = Duration.toMillis(Duration.minutes(1))
const LINK_SESSION_MS = Duration.toMillis(Duration.days(7))

export const helloOf = (info: HostInfo): LinkHello => ({
  host_id: info.host_id,
  name: info.host_name,
  protocol: info.protocol,
  version: info.version,
  capabilities: info.capabilities,
  commit: info.commit,
  agents: info.agents,
  updates_from: info.updates_from,
  ...(info.role === undefined ? {} : { role: info.role }),
})
export const meshes = (hello: LinkHello): boolean => hello.protocol === PROTOCOL && hello.capabilities.includes(Capability.mesh)
export const dials = (link: Pick<LinkRow, "mode">): boolean => link.mode === "outbound" || link.mode === "ssh"
export const sharedWith = (live: Pick<Live, "via">, row: Pick<LinkRow, "mode" | "mesh"> | null | undefined): boolean =>
  live.via !== "dial-in" || (row?.mode === "inbound" && row.mesh)
export const wsUrl = (url: string, path: string) => `${url.replace(/\/+$/, "").replace(/^http/, "ws")}${path}`
export const linkSession = (now: number): AssertedSession => ({ kind: "link", scopes: [...boardScopes, "link"], device_id: null, exp: now + LINK_SESSION_MS })

export const authHeader = (token: string) =>
  RpcMiddleware.layerClient(Auth, ({ next, request }) => next({ ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${token}`) }))

export const backoffLoop = (run: Effect.Effect<boolean | void>, resetAfterMs?: number) =>
  Effect.gen(function* () {
    let backoff = Duration.seconds(1)
    for (;;) {
      const started = yield* Clock.currentTimeMillis
      const ok = yield* run
      const reset = resetAfterMs !== undefined ? (yield* Clock.currentTimeMillis) - started >= resetAfterMs : ok === true
      backoff = reset ? Duration.seconds(1) : Duration.min(Duration.times(backoff, 2), Duration.seconds(30))
      yield* Effect.sleep(backoff)
    }
  })

export const watchLinks = (
  changes: Stream.Stream<void>,
  pick: Effect.Effect<ReadonlyArray<Live>>,
  run: (live: Live) => Effect.Effect<void>,
  opts: { readonly initial?: boolean; readonly onStart?: Effect.Effect<void>; readonly onDrop?: (id: LinkId) => Effect.Effect<void> } = {},
) =>
  Effect.gen(function* () {
    const fibers = yield* FiberMap.make<LinkId>()
    const active = yield* Ref.make<ReadonlyMap<LinkId, Live>>(new Map())
    const sync = Effect.gen(function* () {
      const now = yield* pick
      const before = yield* Ref.get(active)
      for (const live of now)
        if (before.get(live.id) !== live) {
          yield* FiberMap.run(fibers, live.id, run(live))
          if (opts.onStart !== undefined) yield* opts.onStart
        }
      if (opts.onDrop !== undefined || opts.initial) {
        const ids = new Set(now.map((l) => l.id))
        for (const id of before.keys())
          if (!ids.has(id)) {
            yield* FiberMap.remove(fibers, id)
            if (opts.onDrop !== undefined) yield* opts.onDrop(id)
          }
      }
      yield* Ref.set(active, new Map(now.map((l) => [l.id, l])))
    })
    if (opts.initial) yield* sync
    yield* changes.pipe(
      Stream.runForEach(() => sync),
      Effect.forkScoped,
    )
  })

const clientOver = <E>(socket: Layer.Layer<Socket.Socket, E>, token: string, disconnected: Deferred.Deferred<void> | null) =>
  Effect.gen(function* () {
    const hooks = Layer.succeed(RpcClient.ConnectionHooks, {
      onConnect: Effect.void,
      onDisconnect: disconnected === null ? Effect.void : Effect.asVoid(Deferred.succeed(disconnected, undefined)),
    })
    const context = yield* Layer.build(
      Layer.mergeAll(
        RpcClient.layerProtocolSocket({ pingInterval: PING, pingTimeout: SILENCE, ...(disconnected === null ? {} : { retryPolicy: Schedule.recurs(0) }) }).pipe(
          Layer.provide(socket),
          Layer.provide(RpcNdjson),
          Layer.provide(hooks),
        ),
        authHeader(token),
      ),
    )
    return yield* RpcClient.make(PeerRpcs, { flatten: true }).pipe(Effect.provideContext(context))
  })

export const peerClient = (url: string, headers: Readonly<Record<string, string>>, token: string, disconnected: Deferred.Deferred<void>) =>
  clientOver(Socket.layerWebSocket(url, { headers, openTimeout: "30 seconds" }).pipe(Layer.provide(layerRpcWebSocketConstructor)), token, disconnected)

const socketError = (cause: unknown) => new Socket.SocketError({ reason: new Socket.SocketOpenError({ kind: "Unknown", cause }) })

const reopeningClient = (open: (path: string, session: AssertedSession) => Effect.Effect<Pipeable, HostOffline, Scope.Scope>) =>
  clientOver(
    Layer.effect(
      Socket.Socket,
      Effect.gen(function* () {
        const box: { current: Pipeable | undefined } = { current: undefined }
        const ready = yield* Latch.make(false)
        const current = Effect.flatMap(ready.await, () => (box.current === undefined ? Effect.fail(socketError("not connected")) : Effect.succeed(box.current)))
        return Socket.make({
          reader: Effect.gen(function* () {
            const end = yield* open("/api/rpc", linkSession(yield* Clock.currentTimeMillis)).pipe(Effect.mapError(socketError))
            const reader = yield* end.socket.reader
            box.current = end
            yield* ready.open
            yield* Effect.addFinalizer(() =>
              Effect.andThen(
                ready.close,
                Effect.sync(() => void (box.current = undefined)),
              ),
            )
            return reader
          }),
          writer: Effect.succeed({
            write: (chunk) => Effect.flatMap(current, (end) => Effect.scoped(Effect.flatMap(end.socket.writer, (w) => w.write(chunk)))),
            writeAll: (chunks) => Effect.flatMap(current, (end) => Effect.scoped(Effect.flatMap(end.socket.writer, (w) => w.writeAll(chunks)))),
          }),
        })
      }),
    ),
    "",
    null,
  )

export class LinkConnections extends Context.Service<LinkConnections>()("huntaway-server/hosts/LinkConnections", {
  make: Effect.gen(function* () {
    const repo = yield* LinkRepo
    const seal = yield* SessionSeal
    const about = yield* About
    const identity = yield* Identity
    const ssh = yield* Ssh
    const events = yield* Events
    const random = yield* SecureRandom.SecureRandom
    const fibers = yield* FiberMap.make<LinkId>()
    const views = yield* SubscriptionRef.make<ReadonlyMap<LinkId, LinkView>>(new Map())
    const lives = yield* Ref.make<ReadonlyMap<LinkId, Registered>>(new Map())
    const handoffs = yield* Ref.make<ReadonlyMap<string, PendingStream>>(new Map())
    const attachedOn = yield* Ref.make<ReadonlyMap<Rpc.ServerClient, Registered>>(new Map())
    const bumps = yield* SubscriptionRef.make(0)
    const local = yield* Deferred.make<string>()

    const setView = (id: LinkId, change: (view: LinkView) => LinkView) =>
      SubscriptionRef.update(views, (all) => new Map(all).set(id, change(all.get(id) ?? initialView)))
    const offline = (id: LinkId) => Effect.flatMap(repo.get(id), (row) => Effect.fail(new HostOffline({ host_id: id, host_name: row?.name ?? id })))
    const touch = SubscriptionRef.update(bumps, (n) => n + 1)

    const self = (path: string, session: AssertedSession, via: string) =>
      Effect.gen(function* () {
        if (!STREAM_PATH.test(path)) return yield* offline(LinkId.make(identity.hostId))
        const at = yield* Deferred.await(local).pipe(Effect.timeoutOption(STREAM_TIMEOUT))
        if (Option.isNone(at)) return yield* offline(LinkId.make(identity.hostId))
        const sealed = yield* seal.seal(identity.token, session)
        return yield* dial(wsUrl(at.value, path), { headers: { [LINK_HEADER]: via, [SESSION_HEADER]: sealed } })
      })

    const connectedView = (id: LinkId, hello: LinkHello, via: Via) =>
      Effect.gen(function* () {
        const heard = yield* nowTimestamp
        yield* setView(id, () => ({
          status: hello.protocol === PROTOCOL ? "connected" : "needs_update",
          reason: hello.protocol === PROTOCOL ? null : `it speaks protocol ${hello.protocol}, this hub ${PROTOCOL}`,
          hello,
          last_message_at: heard,
          via,
        }))
        yield* nowTimestamp.pipe(
          Effect.flatMap((at) => setView(id, (v) => ({ ...v, last_message_at: at }))),
          Effect.delay(PING),
          Effect.forever,
          Effect.forkScoped,
        )
      })

    const unregister = (live: Registered) =>
      Effect.gen(function* () {
        const was = yield* Ref.modify(lives, (all): [boolean, ReadonlyMap<LinkId, Registered>] =>
          all.get(live.id) === live ? [true, without(all, live.id)] : [false, all],
        )
        if (!was) return
        const view = (yield* SubscriptionRef.get(views)).get(live.id)
        if (view?.last_message_at) yield* repo.setLastSeen(live.id, view.last_message_at)
        yield* setView(live.id, (v) => ({ ...v, status: v.status === "refused" ? v.status : "offline", via: null }))
      })

    const dialled = (link: LinkRow, url: string, token: string) =>
      Effect.gen(function* () {
        const sealed = yield* seal.seal(Redacted.make(token), linkSession(yield* Clock.currentTimeMillis))
        const disconnected = yield* Deferred.make<void>()
        const client = yield* peerClient(wsUrl(url, "/api/rpc"), { [LINK_HEADER]: identity.hostId, [SESSION_HEADER]: sealed }, token, disconnected)
        const mine = helloOf(yield* about.info)
        const theirs = yield* client("link.hello", mine).pipe(Effect.timeoutOption("10 seconds"), Effect.result)
        if (theirs._tag === "Failure" || Option.isNone(theirs.success)) {
          const err = theirs._tag === "Failure" ? theirs.failure : null
          const reason =
            err === null
              ? "it didn't answer in time"
              : err._tag === "LinkRefused"
                ? err.reason
                : err._tag === "Unauthorized"
                  ? "it didn't accept this hub's token for it; link it again"
                  : "can't reach it"
          yield* setView(link.id, (v) => ({ ...v, status: err?._tag === "LinkRefused" || err?._tag === "Unauthorized" ? "refused" : "offline", reason }))
          return false
        }
        const hello = theirs.success.value
        if (String(hello.host_id) !== String(link.id)) {
          yield* setView(link.id, (v) => ({ ...v, status: "refused", reason: `it answers as another host (${hello.host_id})` }))
          return false
        }
        const live: Registered = {
          id: link.id,
          hello,
          client,
          via: "dialled",
          open: (path, session, compress) =>
            Effect.flatMap(seal.seal(Redacted.make(token), session), (value) =>
              dial(wsUrl(url, path), {
                headers: { [LINK_HEADER]: identity.hostId, [SESSION_HEADER]: value, authorization: `Bearer ${token}` },
                compress: compress ?? speaksRpc(path),
              }),
            ),
          drop: () => Effect.asVoid(Deferred.succeed(disconnected, undefined)),
        }
        const before = yield* Ref.modify(lives, (all): [Registered | undefined, ReadonlyMap<LinkId, Registered>] => [
          all.get(link.id),
          new Map(all).set(link.id, live),
        ])
        if (before !== undefined && before !== live) yield* before.drop(`${identity.hostName} dials ${link.name} itself again`)
        yield* Effect.addFinalizer(() => unregister(live))
        yield* connectedView(link.id, hello, "dialled")
        yield* Effect.logInfo(`connected to host ${link.name}`)
        if (link.mesh && meshes(hello)) {
          const answers = yield* FiberSet.make()
          yield* backoffLoop(
            client("link.attach", mine).pipe(
              Stream.runForEach((req) =>
                FiberSet.run(
                  answers,
                  Effect.gen(function* () {
                    const here = yield* self(req.path, req.session, link.id)
                    const there = yield* dial(wsUrl(url, `/api/link/stream/${req.id}`), {
                      headers: { authorization: `Bearer ${token}` },
                      compress: speaksRpc(req.path),
                    })
                    yield* pipe(there, here, speaksRpc(req.path) ? { split: SPLIT_AT } : {})
                  }).pipe(Effect.scoped, Effect.ignore),
                ),
              ),
              Effect.catchCause((cause) => Effect.logDebug(`host ${link.name} doesn't reach this host back`, cause)),
            ),
            ATTACH_LASTED,
          ).pipe(Effect.forkScoped)
        }
        yield* Deferred.await(disconnected)
        yield* Effect.logInfo(`lost host ${link.name}`)
        return true
      }).pipe(Effect.scoped)

    const attempt = (link: LinkRow): Effect.Effect<boolean> => {
      if (link.mode === "ssh") {
        if (link.ssh === null)
          return Effect.as(
            setView(link.id, (v) => ({ ...v, status: "refused", reason: "the link has no SSH target" })),
            false,
          )
        const target = link.ssh
        return Effect.gen(function* () {
          const details = yield* ssh.details(target, false)
          if (details.token !== link.token) yield* repo.setToken(link.id, details.token)
          const tunnel = yield* ssh.tunnel(target, details.port)
          return yield* Effect.raceFirst(dialled(link, `http://127.0.0.1:${tunnel.port}`, details.token), Effect.as(tunnel.exited, false))
        }).pipe(
          Effect.catchTag("Unavailable", (e) =>
            Effect.as(
              setView(link.id, (v) => ({ ...v, status: "offline", reason: e.reason })),
              false,
            ),
          ),
          Effect.scoped,
        )
      }
      if (link.url === null || link.token === null)
        return Effect.as(
          setView(link.id, (v) => ({ ...v, status: "refused", reason: "the link has no URL or token" })),
          false,
        )
      return dialled(link, link.url, link.token)
    }

    const start = Effect.fn("LinkConnections.start")(function* (link: LinkRow) {
      yield* setView(link.id, () => initialView)
      yield* FiberMap.run(
        fibers,
        link.id,
        backoffLoop(
          Effect.andThen(
            setView(link.id, (v) => ({ ...v, status: v.status === "refused" ? v.status : "connecting" })),
            attempt(link).pipe(Effect.catchCause((cause) => Effect.as(Effect.logDebug(`link ${link.name}`, cause), false))),
          ),
        ),
      )
    })

    const refusal = Effect.fn(function* (hello: LinkHello, session: SessionShape) {
      const reverse = session.kind === "link" && session.via_link !== null && String(session.via_link) === String(hello.host_id)
      if (session.kind !== "link" || (session.via_link !== null && !reverse)) return "a host dials in with the hub token"
      if (hello.host_id === identity.hostId) return "a host can't link to itself"
      const id = LinkId.make(hello.host_id)
      const existing = (yield* Ref.get(lives)).get(id)
      if (existing !== undefined && !(reverse && (existing.via === "reverse" || existing.via === "dial-in")))
        return `host ${hello.host_id} is already connected to this hub`
      const row = yield* repo.get(id)
      if (!reverse && row?.mode === "reverse")
        return `${row.name} links ${identity.hostName} itself, so a host that dials in under its id (${id}) with the hub token isn't taken for it`
      if (!reverse && row !== null && dials(row) && (yield* repo.assistantHosts).has(id))
        return `${identity.hostName} links assistant host ${row.name} itself, so a host that dials in under its id (${id}) isn't taken for it`
      return null
    })

    const watch = yield* events.watch(undefined)
    yield* watch.live.pipe(
      Stream.filter((event) => event.type === "profiles_changed"),
      Stream.runForEach(() =>
        Effect.gen(function* () {
          const assistants = yield* repo.assistantHosts
          for (const live of (yield* Ref.get(lives)).values()) {
            if (live.via !== "dial-in" || !assistants.has(live.id)) continue
            const row = yield* repo.get(live.id)
            if (row !== null && dials(row))
              yield* live.drop(`${identity.hostName} links assistant host ${row.name} itself, so a host that dials in under its id isn't taken for it`)
          }
        }),
      ),
      Effect.forkScoped,
    )

    for (const link of yield* repo.list) if (dials(link)) yield* start(link)

    return {
      listening: (at: string) => Effect.asVoid(Deferred.succeed(local, at)),
      self,
      start,
      stop: Effect.fn("LinkConnections.stop")(function* (id: LinkId) {
        yield* FiberMap.remove(fibers, id)
        const live = (yield* Ref.get(lives)).get(id)
        if (live !== undefined) yield* live.drop("removed from the hub")
        yield* Ref.update(lives, (all) => without(all, id))
        yield* SubscriptionRef.update(views, (all) => without(all, id))
      }),
      attach: (hello: LinkHello, session: SessionShape, over?: Rpc.ServerClient): Stream.Stream<OpenStream, LinkRefused> =>
        Stream.unwrap(
          Effect.gen(function* () {
            const refused = yield* refusal(hello, session)
            if (refused !== null) return yield* new LinkRefused({ reason: refused })
            const id = LinkId.make(hello.host_id)
            const via: Via = session.via_link === null ? "dial-in" : "reverse"
            yield* repo.upsert({
              id,
              name: hello.name,
              mode: via === "reverse" ? "reverse" : "inbound",
              url: null,
              token: null,
              ssh: null,
              now: yield* nowTimestamp,
            })
            const requests = yield* Queue.unbounded<OpenStream>()
            const dropped = yield* Deferred.make<string>()
            const open = (path: string, asserted: AssertedSession, compress?: boolean) =>
              Effect.gen(function* () {
                if (yield* Deferred.isDone(dropped)) return yield* offline(id)
                const streamId = Hex.encode(yield* random.randomBytes(24))
                const handoff = yield* Deferred.make<Handoff>()
                yield* Ref.update(handoffs, (all) => new Map(all).set(streamId, { handoff, compress: compress ?? speaksRpc(path) }))
                yield* Effect.addFinalizer(() => Ref.update(handoffs, (all) => without(all, streamId)))
                yield* Queue.offer(requests, { id: streamId, path, session: asserted })
                const arrived = yield* Deferred.await(handoff).pipe(Effect.timeoutOption(STREAM_TIMEOUT))
                if (Option.isNone(arrived)) return yield* offline(id)
                yield* Effect.addFinalizer(() => Deferred.succeed(arrived.value.done, undefined))
                return arrived.value.end
              })
            const live: Registered = { id, hello, client: yield* reopeningClient(open), via, open, drop: (r) => Effect.asVoid(Deferred.succeed(dropped, r)) }
            const before = yield* Ref.modify(
              lives,
              (all): [{ readonly ok: boolean; readonly old: Registered | undefined }, ReadonlyMap<LinkId, Registered>] => {
                const other = all.get(id)
                if (other !== undefined && !(via === "reverse" && (other.via === "reverse" || other.via === "dial-in")))
                  return [{ ok: false, old: undefined }, all]
                return [{ ok: true, old: other }, new Map(all).set(id, live)]
              },
            )
            if (!before.ok) return yield* new LinkRefused({ reason: `host ${hello.host_id} is already connected to this hub` })
            if (before.old !== undefined) yield* before.old.drop(`${hello.name} attached back again`)
            yield* Effect.addFinalizer(() => unregister(live))
            if (over !== undefined) {
              yield* Ref.update(attachedOn, (all) => new Map(all).set(over, live))
              yield* Effect.addFinalizer(() => Ref.update(attachedOn, (all) => without(all, over)))
            }
            yield* touch
            yield* connectedView(id, hello, via)
            yield* Effect.logInfo(via === "reverse" ? `host ${hello.name} lets this host reach it back` : `host ${hello.name} connected in`)
            return Stream.fromQueue(requests).pipe(
              Stream.interruptWhen(Effect.flatMap(Deferred.await(dropped), (reason) => Effect.fail(new LinkRefused({ reason })))),
            )
          }),
        ),
      viaHub: (url: string, hello: LinkHello, control: PeerClient) =>
        Effect.gen(function* () {
          const id = LinkId.make(hello.host_id)
          const row = hello.host_id === identity.hostId || !meshes(hello) ? { mode: "outbound" as const } : yield* repo.get(id)
          if (row !== null && dials(row)) return
          const dropped = yield* Deferred.make<string>()
          const open = (path: string, asserted: AssertedSession, compress?: boolean) =>
            Effect.gen(function* () {
              if (yield* Deferred.isDone(dropped)) return yield* offline(id)
              const { ticket } = yield* control("link.ticket", { path, session: asserted }).pipe(Effect.catch(() => offline(id)))
              return yield* dial(wsUrl(url, `/api/relay/${ticket}`), { compress: compress ?? speaksRpc(path) })
            })
          const lets = yield* control("link.ticket", { path: "/api/rpc", session: linkSession(yield* Clock.currentTimeMillis) }).pipe(
            Effect.retry({ schedule: Schedule.spaced("250 millis"), times: 20 }),
            Effect.option,
          )
          if (Option.isNone(lets)) {
            yield* Effect.logInfo(`hub ${hello.name} doesn't let this host reach it back`)
            return
          }
          const live: Registered = {
            id,
            hello,
            client: yield* reopeningClient(open),
            via: "hub",
            open,
            drop: (r) => Effect.asVoid(Deferred.succeed(dropped, r)),
          }
          yield* repo.upsert({ id, name: hello.name, mode: "hub", url, token: null, ssh: null, now: yield* nowTimestamp })
          const registered = yield* Ref.modify(lives, (all): [boolean, ReadonlyMap<LinkId, Registered>] =>
            all.has(id) ? [false, all] : [true, new Map(all).set(id, live)],
          )
          if (!registered) return
          yield* Effect.addFinalizer(() => Effect.andThen(Deferred.succeed(dropped, "gone"), unregister(live)))
          yield* touch
          yield* connectedView(id, hello, "hub")
          yield* Effect.logInfo(`hub ${hello.name} lets this host reach it back`)
        }),
      arrived: (id: string) =>
        Ref.modify(handoffs, (all): [Option.Option<PendingStream>, ReadonlyMap<string, PendingStream>] => {
          const found = all.get(id)
          return found === undefined ? [Option.none(), all] : [Option.some(found), without(all, id)]
        }),
      views: SubscriptionRef.get(views),
      changes: Stream.merge(SubscriptionRef.changes(views), SubscriptionRef.changes(bumps)).pipe(Stream.as(undefined)),
      touch,
      live: (id: LinkId) =>
        Effect.flatMap(Ref.get(lives), (all) => {
          const l = all.get(id)
          return l === undefined ? offline(id) : Effect.succeed<Live>(l)
        }),
      connected: Effect.map(Ref.get(lives), (all): ReadonlyArray<Live> => [...all.values()]),
      dialInOver: (over: Rpc.ServerClient) =>
        Effect.gen(function* () {
          const live = (yield* Ref.get(attachedOn)).get(over)
          return live !== undefined && (yield* Ref.get(lives)).get(live.id) === live ? Option.some<Live>(live) : Option.none<Live>()
        }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
