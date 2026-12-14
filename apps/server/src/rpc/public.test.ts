import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { RpcTest } from "effect/rpc"
import { PublicRpcs } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { PublicHandlers } from "./public.ts"

const askEach = (config: Partial<ServerConfigShape>, hosts: ReadonlyArray<string | undefined>) =>
  Effect.gen(function* () {
    const client = yield* RpcTest.makeClient(PublicRpcs)
    return yield* Effect.forEach(
      hosts,
      (host) =>
        client["public.openToken"](undefined, { headers: host === undefined ? {} : { host } }).pipe(
          Effect.map((r) => r.token),
          Effect.catchTag("NotFound", () => Effect.succeed(null)),
        ),
      { concurrency: 1 },
    )
  }).pipe(Effect.scoped, Effect.provide(PublicHandlers.pipe(Layer.provideMerge(TestBoard(config)))))

describe("public.openToken", () => {
  it.effect("off without --open-token, open to any Host on 0.0.0.0, and loopback-only on loopback binds", () =>
    Effect.gen(function* () {
      assert.deepStrictEqual(yield* askEach({ openToken: false, host: "0.0.0.0" }, ["example.com"]), [null])
      assert.deepStrictEqual(yield* askEach({ openToken: false }, ["127.0.0.1:7879"]), [null])
      assert.deepStrictEqual(yield* askEach({ openToken: true, host: "0.0.0.0" }, ["preview.example.com", undefined]), ["test-token", "test-token"])
      const loopback = ["127.0.0.1:7878", "localhost:80", "LOCALHOST", "[::1]:9", "127.0.0.1"]
      const others = ["attacker.example:7878", "127.0.0.1.evil.test", "localhost.evil.test:1", "", undefined]
      for (const bind of ["127.0.0.1", "localhost", "::1", "127.0.0.2"]) {
        assert.deepStrictEqual(
          yield* askEach({ openToken: true, host: bind }, [...loopback, ...others]),
          [...loopback.map(() => "test-token"), ...others.map(() => null)],
          bind,
        )
      }
    }),
  )
})
