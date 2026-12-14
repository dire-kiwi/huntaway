import { Context, Effect, Layer, Option } from "effect"
import { Conflict, HostId, LinkId, NotFound, PROTOCOL, Unavailable } from "@huntaway/contracts"
import type { AssistantTask, ProfileId, Task } from "@huntaway/contracts"
import { Assistant } from "../assistant/Assistant.ts"
import type { Owner } from "../assistant/Assistant.ts"
import { Identity } from "../platform/Identity.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { LinkConnections } from "./LinkConnections.ts"
import { LinkRepo } from "./LinkRepo.ts"

export class AssistantHost extends Context.Service<AssistantHost>()("huntaway-server/hosts/AssistantHost", {
  make: Effect.gen(function* () {
    const assistant = yield* Assistant
    const profiles = yield* ProfileRepo
    const links = yield* LinkRepo
    const connections = yield* LinkConnections
    const identity = yield* Identity

    const mine = (task: Task): AssistantTask => Object.assign({ host_id: HostId.make(identity.hostId) }, task)

    const elsewhere = Effect.fnUntraced(function* (profile: ProfileId) {
      const found = yield* profiles.get(profile)
      if (Option.isNone(found)) return yield* new NotFound({ what: "profile", id: profile })
      const p = found.value
      if (p.assistant_host === null || String(p.assistant_host) === String(identity.hostId)) return null
      const host = LinkId.make(p.assistant_host)
      const name = (yield* links.get(host))?.name ?? host
      const live = yield* connections
        .live(host)
        .pipe(Effect.mapError(() => new Unavailable({ what: "assistant host", reason: `${p.name}'s assistant runs on ${name}, which is offline` })))
      if (live.hello.protocol !== PROTOCOL)
        return yield* new Unavailable({ what: "assistant host", reason: `${p.name}'s assistant runs on ${name}, which needs an update` })
      const unreachable = (e: { readonly _tag: string }) =>
        new Unavailable({ what: "assistant host", reason: `${p.name}'s assistant runs on ${name}, which couldn't be reached (${e._tag})` })
      const there = (yield* live.client("profiles.list", undefined).pipe(Effect.mapError(unreachable))).find((q) => q.name === p.name)
      if (there === undefined)
        return yield* new Conflict({ reason: "no_profile", detail: `${name} has no profile named ${p.name}, for its assistant; add one there` })
      return { live, profile: there.id, unreachable }
    })

    return {
      get: Effect.fn("AssistantHost.get")(function* (owner: Owner, here: boolean) {
        const there = here || typeof owner !== "string" ? null : yield* elsewhere(owner)
        if (there === null) return mine(yield* assistant.get(owner, true))
        return yield* there.live
          .client("assistant.get", { profile_id: there.profile, here: true })
          .pipe(Effect.mapError((e) => (e._tag === "RpcClientError" || e._tag === "Unauthorized" || e._tag === "Forbidden" ? there.unreachable(e) : e)))
      }),
      send: Effect.fn("AssistantHost.send")(function* (owner: Owner, text: string, here: boolean) {
        const there = here || typeof owner !== "string" ? null : yield* elsewhere(owner)
        if (there === null) return mine(yield* assistant.send(owner, text, true))
        return yield* there.live
          .client("assistant.send", { profile_id: there.profile, text, here: true })
          .pipe(Effect.mapError((e) => (e._tag === "RpcClientError" || e._tag === "Unauthorized" || e._tag === "Forbidden" ? there.unreachable(e) : e)))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
