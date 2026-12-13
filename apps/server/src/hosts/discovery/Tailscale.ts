import { Context, Effect, Layer } from "effect"
import { Proc } from "../../platform/Proc.ts"
import { parseTailscaleStatus } from "./dns.ts"
import type { Peer } from "./dns.ts"

export class Tailscale extends Context.Service<Tailscale, { readonly peers: Effect.Effect<ReadonlyArray<Peer> | null> }>()(
  "huntaway-server/hosts/discovery/Tailscale",
) {
  static readonly layer = Layer.effect(
    Tailscale,
    Effect.map(Proc, (proc) =>
      Tailscale.of({
        peers: proc.run("tailscale", ["status", "--json"], { timeout: "3 seconds" }).pipe(
          Effect.map((r) => (r.code === 0 ? parseTailscaleStatus(r.stdout) : null)),
          Effect.orElseSucceed(() => null),
        ),
      }),
    ),
  )
  static readonly layerTest = (peers: ReadonlyArray<Peer> | null) => Layer.succeed(Tailscale, Tailscale.of({ peers: Effect.succeed(peers) }))
}
