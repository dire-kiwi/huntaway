import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, Layer, Redacted } from "effect"
import { RpcMiddleware, RpcTest } from "effect/rpc"
import { Auth, SettingsSyncRpcs } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { Identity } from "../platform/Identity.ts"
import { AuthLive } from "./AuthLive.ts"
import { SettingsSyncHandlers } from "./settingsSync.ts"

const AsGiven = RpcMiddleware.layerClient(Auth, ({ next, request }) => next(request))
const as = (token: Redacted.Redacted) => ({ headers: { authorization: `Bearer ${Redacted.value(token)}` } })
const errorTag = <A, E extends { readonly _tag: string }>(exit: Exit.Exit<A, E>) =>
  Exit.isFailure(exit) ? Exit.findErrorOption(exit).pipe((e) => (e._tag === "Some" ? e.value._tag : "defect")) : "ok"

describe("settingsSync.merge", () => {
  it.effect("is Forbidden with the hub token, and taken with the board token", () =>
    Effect.gen(function* () {
      const identity = yield* Identity
      const client = yield* RpcTest.makeClient(SettingsSyncRpcs)
      const hub = yield* Effect.exit(client["settingsSync.merge"]({ entries: [] }, as(identity.hubToken)))
      assert.isTrue(Exit.isFailure(hub))
      assert.strictEqual(errorTag(hub), "Forbidden")
      const board = yield* Effect.exit(client["settingsSync.merge"]({ entries: [] }, as(identity.token)))
      assert.notInclude(["Forbidden", "Unauthorized"], errorTag(board))
    }).pipe(Effect.scoped, Effect.provide(Layer.mergeAll(SettingsSyncHandlers, AuthLive, AsGiven).pipe(Layer.provideMerge(TestBoard())))),
  )
})
