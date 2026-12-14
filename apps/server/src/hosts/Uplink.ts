import { Context, Deferred, Effect, Layer, Option, Queue, Ref, Stream } from "effect"
import { LinkRefused, PROTOCOL } from "@huntaway/contracts"
import type { LinkHello, RemoteToolCall, SessionShape, ToolOutcome, UpCall, UpCallResult } from "@huntaway/contracts"
import { OtherHosts } from "../mcp/OtherHosts.ts"
import type { OtherHost } from "../mcp/OtherHosts.ts"
import { Identity } from "../platform/Identity.ts"
import { Hubs } from "./Hubs.ts"
import { LinkConnections, without } from "./LinkConnections.ts"
import type { PeerClient } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"

export const CALL_TIMEOUT = "300 seconds"
const maybe = (what: string, tool: string) =>
  `${what}: this ${tool} call may or may not have taken effect there. Check (with get_task or list_tasks, say) before you call it again.`
const err = (message: string): ToolOutcome => ({ _tag: "Err", message, not_found: false })
const hopsOf = (call: RemoteToolCall) => ({
  ...(call.hops === undefined ? {} : { hops: call.hops }),
  ...(call.unlimited_hops === undefined ? {} : { unlimited_hops: call.unlimited_hops }),
})

const viaClient =
  (client: PeerClient, name: string, up: boolean) =>
  (call: RemoteToolCall): Effect.Effect<ToolOutcome> =>
    client("tools.call", { profile: call.profile, tool: call.tool, args: call.args, call_id: call.call_id, ...hopsOf(call), up }).pipe(
      Effect.timeoutOption(CALL_TIMEOUT),
      Effect.map(Option.getOrElse(() => err(up ? maybe(`${name} didn't answer in time`, call.tool) : `${name} didn't answer in time`))),
      Effect.catch((e) =>
        Effect.succeed(
          err(
            up
              ? maybe(`lost the link to ${name} before it answered`, call.tool)
              : `couldn't reach ${name} (${e._tag}), so this ${call.tool} call wasn't run there`,
          ),
        ),
      ),
    )

type Holder = {
  readonly hello: LinkHello
  readonly calls: Queue.Queue<UpCall>
  readonly pending: Ref.Ref<ReadonlyMap<number, Deferred.Deferred<ToolOutcome | null>>>
}

export class Uplink extends Context.Service<Uplink>()("huntaway-server/hosts/Uplink", {
  make: Effect.gen(function* () {
    const identity = yield* Identity
    const holders = yield* Ref.make<ReadonlyMap<string, Holder>>(new Map())
    const counter = yield* Ref.make(0)

    const callOn = (holder: Holder) =>
      Effect.fnUntraced(function* (call: RemoteToolCall) {
        const name = holder.hello.name
        const id = yield* Ref.updateAndGet(counter, (n) => n + 1)
        const answered = yield* Deferred.make<ToolOutcome | null>()
        yield* Ref.update(holder.pending, (all) => new Map(all).set(id, answered))
        return yield* Effect.gen(function* () {
          const offered = yield* Queue.offer(holder.calls, {
            id,
            profile: call.profile,
            tool: call.tool,
            args: call.args,
            call_id: call.call_id ?? `${id}`,
            ...hopsOf(call),
          })
          if (!offered) return err(`lost the link to ${name}, so this ${call.tool} call wasn't sent there`)
          const answer = yield* Deferred.await(answered).pipe(Effect.timeoutOption(CALL_TIMEOUT))
          if (Option.isNone(answer)) return err(maybe(`${name} didn't answer in time`, call.tool))
          return answer.value ?? err(maybe(`lost the link to ${name} before it answered`, call.tool))
        }).pipe(Effect.ensuring(Ref.update(holder.pending, (all) => without(all, id))))
      })

    const drop = (holder: Holder) =>
      Effect.gen(function* () {
        yield* Ref.update(holders, (all) => (all.get(holder.hello.host_id) === holder ? without(all, holder.hello.host_id) : all))
        yield* Queue.shutdown(holder.calls)
        yield* Effect.forEach((yield* Ref.getAndSet(holder.pending, new Map())).values(), (d) => Deferred.succeed(d, null), { concurrency: 1, discard: true })
      })

    return {
      offer: (hello: LinkHello, session: SessionShape): Stream.Stream<UpCall, LinkRefused> =>
        Stream.unwrap(
          Effect.gen(function* () {
            if (session.kind !== "link" || session.via_link === null || String(session.via_link) !== String(hello.host_id))
              return yield* new LinkRefused({ reason: "board tool calls go up only to a hub on its own connection" })
            if (hello.host_id === identity.hostId) return yield* new LinkRefused({ reason: "that's this host" })
            const holder: Holder = {
              hello,
              calls: yield* Queue.unbounded<UpCall>(),
              pending: yield* Ref.make<ReadonlyMap<number, Deferred.Deferred<ToolOutcome | null>>>(new Map()),
            }
            const before = yield* Ref.modify(holders, (all): [Holder | undefined, ReadonlyMap<string, Holder>] => [
              all.get(hello.host_id),
              new Map(all).set(hello.host_id, holder),
            ])
            if (before !== undefined) yield* drop(before)
            yield* Effect.addFinalizer(() => drop(holder))
            yield* Effect.logInfo(`hub ${hello.name} takes this host's board tool calls`)
            return Stream.fromQueue(holder.calls)
          }),
        ),
      answer: Effect.fn("Uplink.answer")(function* (session: SessionShape, result: UpCallResult) {
        if (session.kind !== "link" || session.via_link === null) return
        const holder = (yield* Ref.get(holders)).get(session.via_link)
        const waiting = holder === undefined ? undefined : (yield* Ref.get(holder.pending)).get(result.id)
        if (waiting !== undefined) yield* Deferred.succeed(waiting, result.outcome)
      }),
      holders: Effect.map(Ref.get(holders), (all) =>
        [...all.values()].map((holder): OtherHost => ({ id: holder.hello.host_id, name: holder.hello.name, call: callOn(holder) })),
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly otherHosts = Layer.effect(
    OtherHosts,
    Effect.gen(function* () {
      const connections = yield* LinkConnections
      const hubs = yield* Hubs
      const uplink = yield* Uplink
      const repo = yield* LinkRepo
      const toolLinks = Effect.map(connections.connected, (all) => all.filter((live) => live.via === "dialled" || live.via === "dial-in"))
      return OtherHosts.of({
        links: Effect.gen(function* () {
          const rows = new Map((yield* repo.list).map((row) => [row.id, row.name]))
          return (yield* toolLinks)
            .filter((live) => live.hello.protocol === PROTOCOL)
            .map((live): OtherHost => {
              const name = rows.get(live.id) ?? live.hello.name
              return { id: live.id, name, call: viaClient(live.client, name, false) }
            })
        }),
        hubs: Effect.gen(function* () {
          const linked = new Set((yield* toolLinks).map((live) => String(live.id)))
          const out = new Map<string, OtherHost>()
          for (const hub of yield* hubs.connected)
            if (!linked.has(hub.hello.host_id) && !out.has(hub.hello.host_id))
              out.set(hub.hello.host_id, { id: hub.hello.host_id, name: hub.hello.name, call: viaClient(hub.client, hub.hello.name, true) })
          for (const holder of yield* uplink.holders) if (!linked.has(holder.id) && !out.has(holder.id)) out.set(holder.id, holder)
          return [...out.values()].toSorted((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
        }),
      })
    }),
  )
}
