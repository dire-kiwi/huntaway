import { Clock, Context, Duration, Effect, Layer, Option, Ref, Stream } from "effect"
import type { Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { Hex } from "effect/encoding"
import type { Rpc } from "effect/rpc"
import { boardScopes, Conflict, HostOffline, Invalid, LinkId, LinkRefused, NotFound } from "@huntaway/contracts"
import type { AssertedSession, DeviceId, HostId, Scope as SessionScope, SessionShape } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { Devices } from "./Devices.ts"
import { LinkConnections, sharedWith, STREAM_PATH, without } from "./LinkConnections.ts"
import type { Live } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"
import { Mesh } from "./Mesh.ts"
import { speaksRpc } from "./pipe.ts"
import type { Pipeable } from "./pipe.ts"

export const TICKET_LIFE = Duration.minutes(1)
export const RELAYED = Duration.hours(12)
const LINKED_MS = Duration.toMillis(Duration.days(7))
const PATH = /^\/api\/(rpc|(terminal|browser|lsp)\/[A-Za-z0-9_-]{1,200})$/

type Target =
  | { readonly _tag: "Link"; readonly host: LinkId }
  | { readonly _tag: "Mesh"; readonly host: HostId; readonly hop: LinkId }
  | { readonly _tag: "Self"; readonly via: LinkId }
type Guard = { readonly link: LinkId; readonly live: Live }
type Ticket = {
  readonly target: Target
  readonly path: string
  readonly session: AssertedSession
  readonly expires: number
  readonly guard: Guard | null
  readonly device: DeviceId | null
}
export type Opened = {
  readonly end: Effect.Effect<Pipeable, HostOffline, Scope.Scope>
  readonly compress: boolean
  readonly expires: number
  readonly revoked: Effect.Effect<void>
}
export type RelayedFor = { readonly kind: "board" | "device"; readonly scopes: ReadonlyArray<SessionScope>; readonly device_id: DeviceId | null }

export const assertedFor = (session: SessionShape, as: RelayedFor | undefined, exp: number): AssertedSession => {
  const own = { kind: session.kind, scopes: [...session.scopes], device_id: session.device_id }
  const who = session.kind === "device" ? { ...own, scopes: as?.scopes ?? own.scopes } : (as ?? own)
  return {
    kind: who.kind === "link" ? "board" : who.kind,
    scopes: who.scopes.filter((scope) => scope !== "link" && session.scopes.has(scope)),
    device_id: who.kind === "device" ? who.device_id : null,
    exp,
  }
}

export class Relay extends Context.Service<Relay>()("huntaway-server/hosts/Relay", {
  make: Effect.gen(function* () {
    const connections = yield* LinkConnections
    const repo = yield* LinkRepo
    const mesh = yield* Mesh
    const identity = yield* Identity
    const devices = yield* Devices
    const random = yield* SecureRandom.SecureRandom
    const tickets = yield* Ref.make<ReadonlyMap<string, Ticket>>(new Map())

    const issue = (target: Target, path: string, session: AssertedSession, guard: Guard | null, device: DeviceId | null = null) =>
      Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis
        const ticket = Hex.encode(yield* random.randomBytes(32))
        yield* Ref.update(tickets, (all) =>
          new Map([...all].filter(([, t]) => t.expires > now)).set(ticket, {
            target,
            path,
            session,
            expires: now + Duration.toMillis(TICKET_LIFE),
            guard,
            device,
          }),
        )
        return ticket
      })

    const holds = (guard: Guard) =>
      Effect.gen(function* () {
        const now = yield* Effect.option(connections.live(guard.link))
        return Option.isSome(now) && now.value === guard.live && sharedWith(guard.live, yield* repo.get(guard.link))
      })

    const revoked = (guard: Guard | null): Effect.Effect<void> =>
      guard === null
        ? Effect.never
        : connections.changes.pipe(
            Stream.mapEffect(() => holds(guard), { concurrency: 1 }),
            Stream.filter((h) => !h),
            Stream.runHead,
            Effect.asVoid,
          )

    const guardOf = (session: SessionShape) =>
      Effect.gen(function* () {
        if (session.via_link === null) return null
        const live = yield* Effect.option(connections.live(session.via_link))
        const row = yield* repo.get(session.via_link)
        if (row?.mode === "inbound" && (Option.isNone(live) || !sharedWith(live.value, row))) return yield* new NotFound({ what: "host", id: session.via_link })
        return Option.isNone(live) ? null : { link: session.via_link, live: live.value }
      })

    const throughHop = (t: Ticket, host: HostId, hop: LinkId) =>
      Effect.gen(function* () {
        const live = yield* connections.live(hop)
        const as: RelayedFor = { kind: t.session.kind === "device" ? "device" : "board", scopes: t.session.scopes, device_id: t.session.device_id }
        const { ticket } = yield* live
          .client("hub.hosts.openRelay", { host_id: host, path: t.path, as })
          .pipe(Effect.mapError(() => new HostOffline({ host_id: host, host_name: host })))
        return yield* live.open(`/api/relay/${ticket}`, t.session, speaksRpc(t.path))
      })

    return {
      open: Effect.fn("Relay.open")(function* (session: SessionShape, host: HostId, path: string, as?: RelayedFor) {
        if (host === identity.hostId) return yield* new Invalid({ field: "host_id", reason: "this host is reached directly, not through the relay" })
        if (!PATH.test(path))
          return yield* new Invalid({ field: "path", reason: "only a host's /api/rpc, a terminal, a task's browser or a language server can be relayed" })
        if (session.kind === "link" && as === undefined)
          return yield* new Conflict({ reason: "in_use", detail: "a host's own connection is relayed further only for a client of its own" })
        const asserted = assertedFor(session, as, (yield* Clock.currentTimeMillis) + Duration.toMillis(RELAYED))
        const guard = yield* guardOf(session)
        const device = session.kind === "device" && session.via_link === null ? session.device_id : null
        const id = LinkId.make(host)
        if ((yield* repo.get(id)) !== null) return yield* issue({ _tag: "Link", host: (yield* connections.live(id)).id }, path, asserted, guard, device)
        const hop = yield* mesh.through(host)
        if (hop === null) return yield* new NotFound({ what: "host", id: host })
        yield* connections.live(hop)
        return yield* issue({ _tag: "Mesh", host, hop }, path, asserted, guard, device)
      }),
      forDialIn: Effect.fn("Relay.forDialIn")(function* (over: Rpc.ServerClient, path: string, session: AssertedSession) {
        const live = yield* connections.dialInOver(over)
        if (Option.isNone(live) || live.value.via !== "dial-in")
          return yield* new LinkRefused({ reason: `${identity.hostName} gives tickets only to a host that dialled in, on the connection it attached on` })
        const row = yield* repo.get(live.value.id)
        if (row === null || row.mode !== "inbound" || !row.mesh)
          return yield* new LinkRefused({ reason: `${identity.hostName} doesn't let this host reach it back` })
        if (!STREAM_PATH.test(path)) return yield* new LinkRefused({ reason: `${path} isn't something a host is asked for` })
        const kind = session.kind === "device" ? "device" : "board"
        return yield* issue(
          { _tag: "Self", via: live.value.id },
          path,
          {
            kind,
            scopes: session.scopes.filter((scope) => boardScopes.has(scope) && (kind === "board" || scope === "read" || scope === "operate")),
            device_id: kind === "device" ? session.device_id : null,
            exp: Math.min(session.exp, (yield* Clock.currentTimeMillis) + LINKED_MS),
          },
          { link: live.value.id, live: live.value },
        )
      }),
      take: Effect.fn("Relay.take")(function* (ticket: string) {
        const now = yield* Clock.currentTimeMillis
        const found = yield* Ref.modify(tickets, (all): [Ticket | undefined, ReadonlyMap<string, Ticket>] => {
          const t = all.get(ticket)
          return t === undefined ? [undefined, all] : [t, without(all, ticket)]
        })
        if (found === undefined || found.expires <= now || (found.guard !== null && !(yield* holds(found.guard)))) return Option.none<Opened>()
        const compress = speaksRpc(found.path)
        const ends = found.device === null ? revoked(found.guard) : Effect.raceFirst(revoked(found.guard), devices.revoked(found.device))
        const opened = (end: Opened["end"]) => Option.some<Opened>({ end, compress, expires: found.session.exp, revoked: ends })
        if (found.target._tag === "Link") return opened((yield* connections.live(found.target.host)).open(found.path, found.session, compress))
        if (found.target._tag === "Mesh") {
          yield* connections.live(found.target.hop)
          return opened(throughHop(found, found.target.host, found.target.hop))
        }
        return opened(connections.self(found.path, found.session, found.target.via))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
