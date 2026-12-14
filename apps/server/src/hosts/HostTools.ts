import { Context, Effect, Layer, Stream } from "effect"
import type { Rpc } from "effect/rpc"
import type { LinkId, RemoteToolCall, SessionShape, ToolOutcome, UpCall } from "@huntaway/contracts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Identity } from "../platform/Identity.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { About } from "../settings/About.ts"
import { dials, helloOf, LinkConnections, watchLinks } from "./LinkConnections.ts"
import type { Via } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"

const off = (why: string | null): ToolOutcome => ({ _tag: "Off", why })

export class HostTools extends Context.Service<HostTools>()("huntaway-server/hosts/HostTools", {
  make: Effect.gen(function* () {
    const toolCalls = yield* ToolCalls
    const connections = yield* LinkConnections
    const repo = yield* LinkRepo
    const profiles = yield* ProfileRepo
    const { hostName } = yield* Identity

    const takeUp = Effect.fn("HostTools.takeUp")(function* (host: LinkId, via: Via, call: RemoteToolCall & { readonly call_id: string }) {
      const link = yield* repo.get(host)
      if (link === null || !link.uplink) return off(null)
      if (!(via === "dial-in" ? link.mode === "inbound" : dials(link)))
        return off(
          `${hostName} links ${link.name} ${link.mode === "inbound" ? "as a host that dials in" : "itself"}, and this call came another way, so it isn't taken`,
        )
      if (!(yield* profiles.list).some((p) => p.name === call.profile && p.assistant_host === host))
        return off(
          `${hostName} lets ${link.name}'s agents use its board only in the profiles whose assistant runs on ${link.name}, and ${call.profile} isn't one; ` +
            `the user can pick ${link.name} as the profile's Assistant host in Settings → Profiles there`,
        )
      return yield* toolCalls.upCall({
        host,
        call_id: call.call_id,
        profile: call.profile,
        tool: call.tool,
        args: call.args,
        hops: call.hops ?? 0,
        unlimited_hops: call.unlimited_hops ?? false,
      })
    })

    return {
      call: Effect.fn("HostTools.call")(function* (payload: RemoteToolCall & { readonly up: boolean }, session: SessionShape, over: Rpc.ServerClient) {
        const { up, ...remote } = payload
        if (!up) return session.via_link === null ? off("a call down a link comes from the hub on its own connection") : yield* toolCalls.remote(remote)
        const live = session.via_link === null ? yield* connections.dialInOver(over) : undefined
        if (live === undefined || live._tag === "None")
          return off(`${hostName} takes board tool calls up only from a host connected to it, on its own connection`)
        if (remote.call_id === null) return { _tag: "Err", message: "a call up a link needs its call id", not_found: false } satisfies ToolOutcome
        return yield* takeUp(live.value.id, "dial-in", { ...remote, call_id: remote.call_id })
      }),
      takeUp,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly served = Layer.effectDiscard(
    Effect.gen(function* () {
      const tools = yield* HostTools
      const connections = yield* LinkConnections
      const about = yield* About
      yield* watchLinks(
        connections.changes,
        Effect.map(connections.connected, (all) => all.filter((l) => l.via === "dialled")),
        (live) =>
          Effect.flatMap(about.info, (info) =>
            live.client("link.upcalls", helloOf(info)).pipe(
              Stream.mapEffect(
                (call: UpCall) =>
                  Effect.flatMap(tools.takeUp(live.id, "dialled", call), (outcome) => live.client("link.upcallResult", { id: call.id, outcome })).pipe(
                    Effect.ignore,
                  ),
                { concurrency: "unbounded" },
              ),
              Stream.runDrain,
              Effect.catchCause((cause) => Effect.logDebug(`host ${live.hello.name} passes no board tool calls up`, cause)),
            ),
          ),
      )
    }),
  )
}
