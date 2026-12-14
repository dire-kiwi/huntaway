import { Context, Effect, Layer, Ref } from "effect"
import type { ProfileId } from "@huntaway/contracts"
import type { Repick } from "./assistantStart.ts"

export class ThreadRepick extends Context.Service<ThreadRepick>()("huntaway-server/profiles/ThreadRepick", {
  make: Effect.gen(function* () {
    const registered = yield* Ref.make<(profile: ProfileId, which: Repick) => Effect.Effect<void>>(() => Effect.void)
    return {
      register: (repick: (profile: ProfileId, which: Repick) => Effect.Effect<void>) => Ref.set(registered, repick),
      repick: (profile: ProfileId, which: Repick) =>
        which.assistant || which.threads ? Effect.flatMap(Ref.get(registered), (f) => f(profile, which)) : Effect.void,
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
