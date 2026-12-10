import { Context, Effect, Layer, Ref } from "effect"
import type { ProfileId } from "@huntaway/contracts"
import type { Repick } from "./assistantStart.ts"

// HE-162: the profile's threads that haven't started a conversation follow its picks (the old `api/profiles.ts
// repick_threads`). What a thread starts with is decided in `runs/` (`LaunchFacts.threadStart`), which sits above
// profiles, so `runs/ThreadRepicks.ts` registers the re-pick here when it is built; `Profiles.update`, a config's deletion and
// settings sync ask for it when they change what the assistant's or the pens' threads start with. Only then: a config
// picked on a thread itself (its Details) stands until its profile's pick changes. Until it registers (and on the
// read-only server), nothing is re-picked.

export interface ThreadRepickShape {
  /** The runs area's re-pick, from now on. */
  readonly register: (repick: (profile: ProfileId, which: Repick) => Effect.Effect<void>) => Effect.Effect<void>
  /** The profile's threads with no conversation, not running, of the kinds in `which`, start on its picks now. */
  readonly repick: (profile: ProfileId, which: Repick) => Effect.Effect<void>
}

export class ThreadRepick extends Context.Service<ThreadRepick, ThreadRepickShape>()("huntaway-server/profiles/ThreadRepick") {
  static readonly layer = Layer.effect(
    ThreadRepick,
    Effect.gen(function* () {
      const registered = yield* Ref.make<(profile: ProfileId, which: Repick) => Effect.Effect<void>>(() => Effect.void)
      return ThreadRepick.of({
        register: (repick) => Ref.set(registered, repick),
        repick: (profile, which) => (which.assistant || which.threads ? Effect.flatMap(Ref.get(registered), (f) => f(profile, which)) : Effect.void),
      })
    }),
  )
}
