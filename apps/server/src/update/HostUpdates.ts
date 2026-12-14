import { Context, Effect, Layer } from "effect"
import { Invalid, Unavailable } from "@huntaway/contracts"
import type { LinkId } from "@huntaway/contracts"
import { LinkConnections } from "../hosts/LinkConnections.ts"
import { Identity } from "../platform/Identity.ts"
import { Updater } from "./Updater.ts"

export class HostUpdates extends Context.Service<HostUpdates>()("huntaway-server/update/HostUpdates", {
  make: Effect.gen(function* () {
    const connections = yield* LinkConnections
    const updater = yield* Updater
    const identity = yield* Identity
    const push = Effect.fn("HostUpdates.push")(function* (id: LinkId) {
      if (String(id) === String(identity.hostId)) return yield* new Invalid({ field: "id", reason: "use Rebuild & restart for this host" })
      const live = yield* connections.live(id)
      const fail = (reason: string) => Effect.fail(new Unavailable({ what: `host ${live.hello.name}`, reason }))
      return yield* live.client("admin.update", yield* updater.bodyFor(live.hello.commit)).pipe(
        Effect.catchTags({
          RpcClientError: () => fail("the connection to it broke during the update"),
          Unauthorized: () => fail("it didn't accept this hub's token for it; link it again"),
          Forbidden: () => fail("it didn't let this hub update it"),
        }),
      )
    })
    return { push }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
