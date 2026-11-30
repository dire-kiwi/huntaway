import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Layer, Result, Schema } from "effect"
import { Base64 } from "effect/encoding"
import { FetchHttpClient } from "effect/http"
import { PluginError } from "@huntaway/plugin"
import { gateOnly } from "../tests/plugins.ts"
import { makeHandle } from "./Plugins.ts"
import { Board } from "./wire.ts"

// HE-141, R7.13: the plugin host runs the route the Rust server matched and authorised, and no other. The server sends
// the route (its plugin, its place in the plugin's routes) with the request; a URL that route doesn't match is a 404,
// never another route of the plugin's (a board-only one, behind a public one the server matched).

/** The server's side of the wire: what the `gate` plugin asks as it starts (`importable`: nothing), and nothing else. */
const board = Layer.succeed(Board, {
  ask: (method, _params, schema) =>
    method === "importable"
      ? Schema.decodeEffect(schema)([]).pipe(Effect.mapError((e) => PluginError.invalid(e.message)))
      : Effect.fail(PluginError.unavailable(`no ${method} here`)),
  serve: () => Effect.void,
})

const Answer = Schema.Struct({ status: Schema.Int, body: Schema.String })

describe("routes", () => {
  it.effect("run the route the server matched and no other", () =>
    Effect.gen(function* () {
      const root = yield* (yield* FileSystem.FileSystem).makeTempDirectoryScoped()
      const handle = yield* makeHandle(gateOnly)
      yield* handle("start", { root, host_id: "host", host_name: "test" })
      const ask = (route: number, path: string, headers: ReadonlyArray<readonly [string, string]> = []) =>
        Effect.gen(function* () {
          const answer = yield* Effect.flatMap(
            handle("route", { plugin: "gate", route, url: `http://127.0.0.1${path}`, method: "POST", headers, body: "" }),
            Schema.decodeUnknownEffect(Answer),
          )
          const body = Base64.decode(answer.body)
          return [answer.status, body._tag === "Success" ? new TextDecoder().decode(body.success) : "?"] as const
        })

      assert.deepStrictEqual(yield* ask(0, "/plugins/gate/open/x"), [200, "open x"])
      assert.deepStrictEqual(yield* ask(2, "/plugins/gate/secret"), [200, "secret"])
      // A Host header is a header: the URL is the server's.
      assert.deepStrictEqual(yield* ask(0, "/plugins/gate/open/x", [["host", "127.0.0.1:1/plugins/gate/secret#"]]), [200, "open x"])
      // The public wildcard, on a path URL parsing makes the board-only route's: that route doesn't match it.
      for (const path of ["/plugins/gate/files/../secret", "/plugins/gate/files/%2e%2e/secret"]) {
        assert.deepStrictEqual((yield* ask(1, path))[0], 404, path)
      }
      // The public route asked for the board-only route's path, and a route the plugin doesn't have.
      assert.deepStrictEqual((yield* ask(0, "/plugins/gate/secret"))[0], 404)
      const none = yield* Effect.result(
        handle("route", { plugin: "gate", route: 9, url: "http://127.0.0.1/plugins/gate/open/x", method: "POST", headers: [], body: "" }),
      )
      assert.isTrue(Result.isFailure(none) && none.failure.reason === "not_found")
    }).pipe(Effect.scoped, Effect.provide(Layer.mergeAll(board, NodeServices.layer, FetchHttpClient.layer))),
  )
})
