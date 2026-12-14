import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { HostId } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Identity } from "../platform/Identity.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { CopyConfig } from "./CopyConfig.ts"

const reason = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) => Effect.map(Effect.flip(eff), (e) => e._tag)

describe("CopyConfig", () => {
  it.effect("refuses one host twice, no config, a profile, an unknown host and a config the source hasn't", () =>
    Effect.gen(function* () {
      const [copy, me, other] = [yield* CopyConfig, (yield* Identity).hostId, HostId.make("elsewhere")]
      yield* Effect.orDie((yield* AgentConfigs).create({ name: "work", config_dir: "/claude/work" }))
      const cases = [
        [{ from_host: me, to_host: me, config: "work" }, "Invalid"],
        [{ from_host: me, to_host: other }, "Invalid"],
        [{ from_host: me, to_host: other, profile: "work" }, "Invalid"],
        [{ from_host: me, to_host: other, config: "work" }, "HostOffline"],
        [{ from_host: other, to_host: me, config: "work" }, "HostOffline"],
      ] as const
      for (const [req, want] of cases) assert.strictEqual(yield* reason(copy.copy(req)), want)
    }).pipe(Effect.provide(TestBoard())),
  )
})
