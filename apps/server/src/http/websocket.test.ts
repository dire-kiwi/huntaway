import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Layer } from "effect"
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http"
import { RpcSerialization } from "effect/rpc"
import { createServer } from "node:http"
import { MAX_MESSAGE, RpcNdjsonServer, websocketOptions } from "./websocket.ts"

const served = (received: Deferred.Deferred<number>) =>
  HttpRouter.serve(
    HttpRouter.use((r) =>
      r.add(
        "GET",
        "/ws",
        Effect.gen(function* () {
          const frames = yield* (yield* (yield* (yield* HttpServerRequest.HttpServerRequest).upgrade).reader).pull
          yield* Deferred.succeed(
            received,
            frames.reduce((n, f) => n + (typeof f === "string" ? f.length : f.byteLength), 0),
          )
          return HttpServerResponse.empty()
        }).pipe(
          Effect.scoped,
          Effect.orElseSucceed(() => HttpServerResponse.empty()),
        ),
      ),
    ),
    { disableListenLog: true, disableLogger: true },
  ).pipe(Layer.provideMerge(NodeHttpServer.layer(createServer, { port: 0, host: "127.0.0.1", websocket: websocketOptions })))

const client = Effect.gen(function* () {
  const server = yield* HttpServer.HttpServer
  const ws = yield* Effect.acquireRelease(
    Effect.sync(() => new NodeWS.WebSocket(`ws://127.0.0.1:${server.address._tag === "UnixPathAddress" ? 0 : server.address.port}/ws`)),
    (made) => Effect.sync(() => made.terminate()),
  )
  const closed = Effect.callback<number>((resume) => {
    ws.once("close", (code) => resume(Effect.succeed(code)))
  })
  yield* Effect.callback<void, string>((resume) => {
    ws.once("open", () => resume(Effect.void))
    ws.once("error", (e) => resume(Effect.fail(e.message)))
  })
  return { ws, closed }
})

const withWs = (
  f: (
    received: Deferred.Deferred<number>,
    c: { readonly ws: NodeWS.WebSocket; readonly closed: Effect.Effect<number> },
  ) => Generator<Effect.Effect<unknown, object | string>, void, never>,
) =>
  Effect.flatMap(Deferred.make<number>(), (received) =>
    Effect.flatMap(client, (c) => Effect.gen(() => f(received, c))).pipe(Effect.provide(served(received))),
  ).pipe(Effect.scoped)

describe("websocket & RpcNdjsonServer", () => {
  it.live("enforces MAX_MESSAGE on deflated websocket frames (1009 over limit, accepted at limit)", () =>
    Effect.andThen(
      withWs(function* (received, { ws, closed }) {
        assert.strictEqual(ws.extensions, "permessage-deflate")
        ws.send(new Uint8Array(MAX_MESSAGE + 1))
        assert.deepStrictEqual([yield* closed, yield* Deferred.isDone(received)], [1009, false])
      }),
      withWs(function* (received, { ws }) {
        ws.send(new Uint8Array(MAX_MESSAGE))
        assert.strictEqual(yield* Deferred.await(received), MAX_MESSAGE)
      }),
    ),
  )

  it.effect("refuses a request line longer than MAX_MESSAGE, sent in parts", () =>
    Effect.map(RpcSerialization.RpcSerialization, (s) => {
      const parser = s.makeUnsafe()
      const part = "x".repeat(MAX_MESSAGE / 2)
      parser.decode(`{"a":"${part}`)
      assert.throws(() => parser.decode(`${part}"}\n`))
      assert.deepStrictEqual(parser.decode('{"a":1}\n'), [{ a: 1 }])
    }).pipe(Effect.provide(RpcNdjsonServer)),
  )
})
