import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { RpcTest } from "effect/rpc"
import { PublicRpcs } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { PublicHandlers } from "./public.ts"

// `public.openToken` (huntaway's serve.ts `open_token` and `loopback_host`, serve.test.ts): the board token for any
// browser that asks, only with `--open-token`, and on a loopback-only server only for a loopback `Host` header, so a page
// on another site that rebinds its name to 127.0.0.1 can't read it.

/**
 * What `public.openToken` answers a request with `Host: host` (none for undefined), for each of `hosts`, on one server
 * started with `config`: one board for them all, as a board takes a while to make (its migrations) and a test that made
 * one for each of 40 questions ran past its time on a busy CI runner.
 */
const askAll = (config: Partial<ServerConfigShape>, hosts: ReadonlyArray<string | undefined>) =>
  Effect.gen(function* () {
    const client = yield* RpcTest.makeClient(PublicRpcs)
    return yield* Effect.forEach(hosts, (host) =>
      client["public.openToken"](undefined, { headers: host === undefined ? {} : { host } }).pipe(
        Effect.map((r): string | null => r.token),
        Effect.catchTag("NotFound", () => Effect.succeed(null)),
      ),
    )
  }).pipe(Effect.scoped, Effect.provide(PublicHandlers.pipe(Layer.provideMerge(TestBoard(config)))))

/** What `public.openToken` answers a request with `Host: host` on a server started with `config`. */
const ask = (config: Partial<ServerConfigShape>, host: string | undefined) => askAll(config, [host]).pipe(Effect.map(([token]) => token))

describe("public.openToken", () => {
  it.effect("is not there without --open-token", () =>
    Effect.gen(function* () {
      assert.isNull(yield* ask({ openToken: false, host: "0.0.0.0" }, "example.com"))
      assert.isNull(yield* ask({ openToken: false }, "127.0.0.1:7879"))
    }),
  )

  it.effect("gives the token to any Host on a server that listens beyond this machine", () =>
    Effect.gen(function* () {
      assert.strictEqual(yield* ask({ openToken: true, host: "0.0.0.0" }, "preview.example.com"), "test-token")
      assert.strictEqual(yield* ask({ openToken: true, host: "0.0.0.0" }, undefined), "test-token")
    }),
  )

  it.effect("on a loopback-only server, gives it only for a loopback Host header", () =>
    Effect.gen(function* () {
      const loopback = ["127.0.0.1:7878", "localhost:80", "LOCALHOST", "[::1]:9", "127.0.0.1"]
      const others = ["attacker.example:7878", "127.0.0.1.evil.test", "localhost.evil.test:1", "", undefined]
      for (const bind of ["127.0.0.1", "localhost", "::1", "127.0.0.2"]) {
        const tokens = yield* askAll({ openToken: true, host: bind }, [...loopback, ...others])
        loopback.forEach((host, i) => assert.strictEqual(tokens[i], "test-token", `${bind} ${host}`))
        others.forEach((host, i) => assert.isNull(tokens[loopback.length + i], `${bind} ${host}`))
      }
    }),
  )
})
