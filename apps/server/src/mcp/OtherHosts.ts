import { Context, Effect, Layer } from "effect"
import type { RemoteToolCall, ToolOutcome } from "@huntaway/contracts"

export interface OtherHost {
  readonly id: string
  readonly name: string
  readonly call: (call: RemoteToolCall) => Effect.Effect<ToolOutcome>
}

export class OtherHosts extends Context.Service<
  OtherHosts,
  { readonly links: Effect.Effect<ReadonlyArray<OtherHost>>; readonly hubs: Effect.Effect<ReadonlyArray<OtherHost>> }
>()("huntaway-server/mcp/OtherHosts") {
  static readonly layerNone = Layer.succeed(OtherHosts, OtherHosts.of({ links: Effect.succeed([]), hubs: Effect.succeed([]) }))
}
