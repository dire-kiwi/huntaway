import { Context, Effect, Layer, Schema, Stream, SubscriptionRef } from "effect"
import { Host, HostId, LinkId } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { LinkConnections, meshes, sharedWith, watchLinks, without } from "./LinkConnections.ts"
import type { Live } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"

export const MAX_HOPS = 8
export const sameHosts = Schema.toEquivalence(Schema.Array(Host))

export const meshEntries = (
  me: string,
  linked: ReadonlySet<string>,
  lists: ReadonlyArray<readonly [LinkId, ReadonlyArray<Host>]>,
  names: ReadonlyMap<string, string> = new Map(),
): Array<Host> => {
  const best = new Map<string, Host>()
  for (const [via, hosts] of lists) {
    for (const h of hosts) {
      if (h.local || !h.connected || h.id === me || linked.has(h.id) || String(h.id) === String(via)) continue
      const route = [HostId.make(via), ...(h.route ?? [])]
      if (route.includes(HostId.make(me)) || route.includes(h.id) || route.length > MAX_HOPS) continue
      const had = best.get(h.id)
      if (had !== undefined && (had.route?.length ?? 0) <= route.length) continue
      best.set(h.id, {
        id: h.id,
        name: h.name,
        local: false,
        connected: true,
        mode: "mesh",
        agents: h.agents,
        url: h.url,
        version: h.version,
        protocol: h.protocol,
        capabilities: h.capabilities,
        commit: h.commit,
        updates_from: h.updates_from,
        last_seen: null,
        last_message_at: h.last_message_at,
        uplink: false,
        through: HostId.make(via),
        route,
        status: "connected",
        status_reason: names.has(via) ? `through ${names.get(via)}` : null,
        ...(h.role === undefined ? {} : { role: h.role }),
      })
    }
  }
  return [...best.values()].toSorted((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
}

export class Mesh extends Context.Service<Mesh>()("huntaway-server/hosts/Mesh", {
  make: Effect.gen(function* () {
    const connections = yield* LinkConnections
    const repo = yield* LinkRepo
    const identity = yield* Identity
    const lists = yield* SubscriptionRef.make<ReadonlyMap<LinkId, ReadonlyArray<Host>>>(new Map())
    const forget = (id: LinkId) => SubscriptionRef.update(lists, (all) => (all.has(id) ? without(all, id) : all))

    const watch = (live: Live) =>
      live.client("hub.hosts.watch", undefined).pipe(
        Stream.runForEach((hosts) =>
          SubscriptionRef.update(lists, (all) => {
            const had = all.get(live.id)
            return had !== undefined && sameHosts(had, hosts) ? all : new Map(all).set(live.id, hosts)
          }),
        ),
        Effect.catchCause((cause) => Effect.logDebug(`mesh: ${live.hello.name}'s directory`, cause)),
        Effect.andThen(forget(live.id)),
        Effect.andThen(Effect.sleep("1 second")),
        Effect.forever,
        Effect.ensuring(forget(live.id)),
      )

    const pick = Effect.gen(function* () {
      const rows = new Map((yield* repo.list).map((r) => [r.id, r]))
      return (yield* connections.connected).filter((live) => meshes(live.hello) && sharedWith(live, rows.get(live.id)))
    })
    yield* watchLinks(connections.changes, pick, watch, { initial: true, onDrop: forget })

    const entries = Effect.gen(function* () {
      const rows = yield* repo.list
      return meshEntries(
        identity.hostId,
        new Set(rows.map((r) => String(r.id))),
        [...(yield* SubscriptionRef.get(lists))],
        new Map(rows.map((r) => [String(r.id), r.name])),
      )
    })

    return {
      entries,
      changes: SubscriptionRef.changes(lists).pipe(Stream.as(undefined)),
      through: (host: HostId) =>
        Effect.map(entries, (all) => {
          const found = all.find((h) => h.id === host)
          return found?.through == null ? null : LinkId.make(found.through)
        }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
