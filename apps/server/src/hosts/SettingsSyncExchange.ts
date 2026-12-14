import { Context, Duration, Effect, Layer, Queue, Schema, Stream } from "effect"
import type { Scope } from "effect"
import { Capability, PROTOCOL } from "@huntaway/contracts"
import type { Invalid, LinkHello, SettingsSyncStatus, SyncEntry, Unavailable } from "@huntaway/contracts"
import { Events } from "../platform/Events.ts"
import { LinkConnections, sharedWith, watchLinks } from "./LinkConnections.ts"
import type { Live } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"
import { SettingsSync } from "./SettingsSync.ts"
import type { SettingsSyncShape } from "./SettingsSync.ts"
import { mergeEntry, parseEntries } from "./settingsSync/merge.ts"

export const DELAY = Duration.millis(200)
const SYNCED = new Set(["settings_changed", "profiles_changed", "approval_rules", "agent_tools_changed"])

export class PeerFailed extends Schema.TaggedError<PeerFailed, { readonly brand: unique symbol }>()("PeerFailed", { reason: Schema.String }) {}
export type SyncPeer = {
  readonly id: string
  readonly name: string
  readonly get: Effect.Effect<SettingsSyncStatus, PeerFailed>
  readonly merge: (entries: ReadonlyArray<SyncEntry>) => Effect.Effect<void, PeerFailed>
}

const failed = (e: { readonly _tag: string; readonly message: string }) => new PeerFailed({ reason: e.message || e._tag })
const warnOf = (what: string) => (error: PeerFailed | Invalid | Unavailable) => Effect.logWarning(`settings sync: ${what}: ${error.message}`)

export const takesPart = (hello: LinkHello): boolean => hello.protocol === PROTOCOL && hello.capabilities.includes(Capability.settingsSync)

export const peerOf = (live: Live): SyncPeer | null =>
  takesPart(live.hello)
    ? {
        id: live.id,
        name: live.hello.name,
        get: live.client("settingsSync.get", undefined).pipe(Effect.mapError(failed)),
        merge: (entries) => live.client("settingsSync.merge", { entries }).pipe(Effect.asVoid, Effect.mapError(failed)),
      }
    : null

export const exchangeWith = (sync: SettingsSyncShape, peers: ReadonlyArray<SyncPeer>) =>
  Effect.gen(function* () {
    if (!(yield* sync.enabled)) return
    const theirs = new Map<SyncPeer, Map<string, SyncEntry>>()
    for (const peer of peers) {
      const read = yield* peer.get.pipe(
        Effect.flatMap((got) => (got.enabled ? parseEntries(got.entries) : Effect.succeed(null))),
        Effect.tapError(warnOf(`reading ${peer.name}'s settings`)),
        Effect.option,
      )
      if (read._tag === "None" || read.value === null) continue
      theirs.set(peer, new Map(read.value.map((e) => [e.name, e])))
      yield* sync.merge(read.value).pipe(Effect.catch(warnOf(`merging ${peer.name}'s settings`)))
    }
    if (theirs.size === 0) return
    const mine = yield* sync.entries
    for (const [peer, have] of theirs) {
      const news = mine.filter((e) => mergeEntry(have.get(e.name) ?? null, e) !== (have.get(e.name) ?? null))
      if (news.length > 0) yield* peer.merge(news).pipe(Effect.catch(warnOf(`sending settings to ${peer.name}`)))
    }
  })

export const coalesced = (run: Effect.Effect<void>, delay: Duration.Input): Effect.Effect<Effect.Effect<void>, never, Scope.Scope> =>
  Effect.flatMap(Queue.dropping<void>(1), (pending) =>
    Queue.take(pending).pipe(
      Effect.andThen(Effect.sleep(delay)),
      Effect.andThen(Queue.clear(pending)),
      Effect.andThen(run),
      Effect.forever,
      Effect.forkScoped,
      Effect.as(Effect.asVoid(Queue.offer(pending, undefined))),
    ),
  )

export class SettingsSyncExchange extends Context.Service<SettingsSyncExchange>()("huntaway-server/hosts/SettingsSyncExchange", {
  make: Effect.gen(function* () {
    const sync = yield* SettingsSync
    const connections = yield* LinkConnections
    const events = yield* Events
    const repo = yield* LinkRepo

    const taking = Effect.gen(function* () {
      const rows = new Map((yield* repo.list).map((r) => [r.id, r]))
      return (yield* connections.connected).filter((live) => peerOf(live) !== null && sharedWith(live, rows.get(live.id)))
    })
    const exchange = Effect.flatMap(taking, (lives) =>
      exchangeWith(
        sync,
        lives.flatMap((l) => peerOf(l) ?? []),
      ),
    ).pipe(
      Effect.catchCause((cause) => Effect.logWarning("settings sync: exchanging", cause)),
      Effect.withSpan("SettingsSyncExchange.exchange"),
    )
    const schedule = yield* coalesced(exchange, DELAY)

    yield* Effect.gen(function* () {
      const watch = yield* events.watch(undefined)
      yield* watch.live.pipe(
        Stream.filter((e) => SYNCED.has(e.type)),
        Stream.runForEach(() => schedule),
      )
    }).pipe(Effect.scoped, Effect.forever, Effect.forkScoped)

    yield* watchLinks(
      connections.changes,
      taking,
      (live) =>
        live.client("board.watch", { events_only: true }).pipe(
          Stream.filter((m) => SYNCED.has(m.type)),
          Stream.runForEach(() => schedule),
          Effect.catchCause((cause) => Effect.logDebug(`settings sync: watching ${live.hello.name}`, cause)),
          Effect.andThen(Effect.sleep("1 second")),
          Effect.forever,
        ),
      { initial: true, onStart: schedule },
    )

    return { exchange, schedule }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
