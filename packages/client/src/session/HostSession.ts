import { Clock, Context, Effect, Latch, Layer, SubscriptionRef } from "effect"
import type { HostInfo } from "@huntaway/contracts"

export type SessionState =
  | { readonly _tag: "connecting" }
  | { readonly _tag: "live" }
  | { readonly _tag: "offline"; readonly since: number; readonly error: string }
  | { readonly _tag: "unauthorized" }
  | { readonly _tag: "needs_update"; readonly protocol: number }

export interface SessionView {
  readonly state: SessionState
  readonly info: HostInfo | null
}

export const connecting: SessionView = { state: { _tag: "connecting" }, info: null }

export class HostSession extends Context.Service<
  HostSession,
  {
    readonly view: SubscriptionRef.SubscriptionRef<SessionView>
    readonly connected: Latch.Latch
  }
>()("@huntaway/client/session/HostSession") {
  static readonly layer = (open: boolean): Layer.Layer<HostSession> =>
    Layer.effect(
      HostSession,
      Effect.gen(function* () {
        return { view: yield* SubscriptionRef.make(connecting), connected: yield* Latch.make(open) }
      }),
    )
}

export const setState = (session: HostSession["Service"], state: SessionState): Effect.Effect<void> =>
  SubscriptionRef.update(session.view, (view) => ({ ...view, state }))

export const setOffline = (session: HostSession["Service"], error: string): Effect.Effect<void> =>
  Effect.flatMap(Clock.currentTimeMillis, (since) => setState(session, { _tag: "offline", since, error }))
