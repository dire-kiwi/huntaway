import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { assert, describe, it } from "@effect/vitest"
import { Deferred, Effect, Layer, Ref } from "effect"
import { HttpRouter, HttpServer, HttpServerResponse } from "effect/http"
import { RpcSerialization } from "effect/rpc"
import { createServer } from "node:http"
import { websocketOptions } from "../http/websocket.ts"
import { accept, acceptWith, dial, pipe, speaksRpc, SPLIT_AT, splitFrame } from "./pipe.ts"
import type { Pipeable, Transport } from "./pipe.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const [CHUNK, CHUNKS, MOST_BUFFERED, CONTROL_CHUNKS] = [64 * 1024, 1536, 1024 * 1024, 256]
const TOTAL = CHUNK * CHUNKS

const NOISE = (() => {
  const b = new Uint8Array(CHUNK)
  for (let i = 0, x = 2463534242; i < CHUNK; i++) {
    x ^= x << 13
    x ^= x >>> 17
    x ^= x << 5
    b[i] = x & 0xff
  }
  return b
})()

const frame = (i: number) => {
  const b = NOISE.slice()
  b[0] = b[CHUNK - 1] = i % 251
  return b
}
const sendLoad = (ws: NodeWS.WebSocket, chunks = CHUNKS) => {
  for (let i = 0; i < chunks; i++) {
    ws.send(frame(i))
    if (i % 100 === 99) ws.send(`{"type":"ping","n":${i}}`)
  }
}
const receiveLoad = (ws: NodeWS.WebSocket) =>
  Effect.callback<number, string>((resume) => {
    let [next, bytes] = [0, 0]
    ws.on("message", (data: Uint8Array, binary: boolean) => {
      if (!binary) {
        if (data.toString() !== `{"type":"ping","n":${next - 1}}`) resume(Effect.fail(`text frame out of order at ${next}`))
        return
      }
      if (data.byteLength !== CHUNK || data[0] !== next % 251 || data[CHUNK - 1] !== next % 251 || data[CHUNK / 2] !== NOISE[CHUNK / 2])
        resume(Effect.fail(`frame ${next} wrong`))
      next++
      bytes += data.byteLength
      if (next === CHUNKS) resume(Effect.succeed(bytes))
    })
  })
const opened = (ws: NodeWS.WebSocket) =>
  Effect.callback<void, string>((resume) => {
    if (ws.readyState === 1) return resume(Effect.void)
    ws.once("open", () => resume(Effect.void))
    ws.once("error", (e) => resume(Effect.fail(e.message)))
  })
const hostServer = (paused: boolean) =>
  Effect.gen(function* () {
    const connected = yield* Deferred.make<NodeWS.WebSocket>()
    const server = yield* Effect.acquireRelease(
      Effect.callback<NodeWS.WebSocketServer>((resume) => {
        const made = new NodeWS.WebSocketServer({ ...websocketOptions, port: 0, host: "127.0.0.1" })
        made.once("listening", () => resume(Effect.succeed(made)))
      }),
      (made) =>
        Effect.sync(() => {
          for (const s of made.clients) s.terminate()
          made.close()
        }),
    )
    server.on("connection", (ws) => {
      if (paused) ws.pause()
      Deferred.doneUnsafe(connected, Effect.succeed(ws))
    })
    const address = server.address()
    return { url: `ws://127.0.0.1:${address !== null && typeof address === "object" ? address.port : 0}`, connected: Deferred.await(connected) }
  })

const makeWatch = Effect.all(
  { written: Ref.make(0), mostBuffered: Effect.sync(() => ({ current: 0 })), senderPaused: Deferred.make<void>(), allWritten: Deferred.make<void>() },
  { concurrency: 1 },
)
type Watch = Effect.Success<typeof makeWatch>
const measured = (end: Pipeable, watch: Watch): Pipeable => ({
  socket: end.socket,
  ...(end.writeFlushed === undefined ? {} : { writeFlushed: end.writeFlushed }),
  transport: () => {
    const inner = end.transport()
    if (inner !== undefined) watch.mostBuffered.current = Math.max(watch.mostBuffered.current, inner.writableLength)
    return inner
  },
})
const onPause = (watch: Watch) => (t: Transport) => t.once("pause", () => Deferred.doneUnsafe(watch.senderPaused, Effect.void))
const onWrite =
  (watch: Watch, all = TOTAL) =>
  (n: number) =>
    Effect.flatMap(
      Ref.updateAndGet(watch.written, (total) => total + n),
      (total) => (total >= all ? Deferred.succeed(watch.allWritten, undefined) : Effect.void),
    )

const hub = (hostUrl: string, sender: "client" | "host", watch: Watch, naive = false, compress = false) =>
  HttpRouter.serve(
    HttpRouter.use((router) =>
      router.add(
        "GET",
        "/relay",
        Effect.gen(function* () {
          const client = yield* compress ? acceptWith({ compress: true }) : accept
          const clientTransport = client.transport()
          if (sender === "client" && clientTransport !== undefined) onPause(watch)(clientTransport)
          const host = yield* dial(hostUrl, { ...(sender === "host" ? { onOpen: onPause(watch) } : {}), compress })
          if (naive) {
            yield* Effect.scoped(
              Effect.gen(function* () {
                const [reader, writer] = [yield* host.socket.reader, yield* client.socket.writer]
                yield* (yield* client.socket.reader).pull.pipe(Effect.forkScoped)
                for (;;) {
                  const frames = yield* reader.pull
                  yield* writer.writeAll(frames)
                  measured(client, watch).transport()
                  yield* onWrite(watch, CONTROL_CHUNKS * CHUNK)(frames.reduce((n, f) => n + (typeof f === "string" ? 0 : f.byteLength), 0))
                }
              }),
            ).pipe(Effect.ignore)
          } else {
            yield* pipe(sender === "host" ? measured(client, watch) : client, sender === "client" ? measured(host, watch) : host, { onWrite: onWrite(watch) })
          }
          return HttpServerResponse.empty()
        }).pipe(Effect.orDie),
      ),
    ),
    { disableListenLog: true, disableLogger: true },
  ).pipe(Layer.provideMerge(NodeHttpServer.layer(createServer, { port: 0, host: "127.0.0.1", websocket: websocketOptions })))

const hubUrl = Effect.map(HttpServer.HttpServer, (s) => (s.address._tag === "UnixPathAddress" ? "" : `ws://127.0.0.1:${s.address.port}/relay`))
const client = (url: string) =>
  Effect.acquireRelease(
    Effect.sync(() => new NodeWS.WebSocket(url)),
    (ws) => Effect.sync(() => ws.terminate()),
  )

const runPipe = (sender: "host" | "client", opts: { readonly compress?: boolean; readonly naive?: boolean } = {}) =>
  Effect.gen(function* () {
    const [compress, naive] = [opts.compress ?? false, opts.naive ?? false]
    const [host, watch] = [yield* hostServer(sender === "client"), yield* makeWatch]
    yield* Effect.gen(function* () {
      const ws = yield* client(yield* hubUrl)
      yield* opened(ws)
      if (sender === "host") ws.pause()
      const hostSide = yield* host.connected
      if (compress) {
        assert.include(ws.extensions, "permessage-deflate")
        assert.include(hostSide.extensions, "permessage-deflate")
      } else eq([ws.extensions, hostSide.extensions], ["", ""])
      const [from, to] = sender === "host" ? [hostSide, ws] : [ws, hostSide]
      if (naive) {
        sendLoad(from, CONTROL_CHUNKS)
        yield* Deferred.await(watch.allWritten)
        assert.isAbove(watch.mostBuffered.current, (CONTROL_CHUNKS * CHUNK) / 2)
        assert.isFalse(yield* Deferred.isDone(watch.senderPaused))
        ws.terminate()
        hostSide.terminate()
        return
      }
      sendLoad(from)
      yield* Deferred.await(watch.senderPaused)
      assert.isBelow(yield* Ref.get(watch.written), TOTAL / 2)
      if (!compress) assert.isAbove(from.bufferedAmount, TOTAL / 2)
      const arrived = receiveLoad(to)
      to.resume()
      is(yield* arrived, TOTAL)
      assert.isAtMost(watch.mostBuffered.current, MOST_BUFFERED)
    }).pipe(Effect.provide(hub(host.url, sender, watch, naive, compress)))
  }).pipe(Effect.scoped)

describe("two piped websockets (7.0)", () => {
  it.live("a client that does not read stops the hub reading the host; then everything arrives, in order", () => runPipe("host"), 60_000)
  it.live("a host that does not read stops the hub reading the client; then everything arrives, in order", () => runPipe("client"), 60_000)
  it.live(
    "the control: Effect's reader into its writer alone reads the whole load while the client reads nothing",
    () => runPipe("host", { naive: true }),
    60_000,
  )
})

describe("a pipe that splits an RPC socket's frames (HE-104)", () => {
  it("cuts strings between surrogate pairs and bytes anywhere; NDJSON joins the parts", () => {
    const line = `{"text":"${"a😀".repeat(5)}"}\n`
    const parts = splitFrame(line, 3)
    assert.isAbove(parts.length, 1)
    is(parts.join(""), line)
    for (const part of parts) {
      assert.isString(part)
      if (typeof part === "string") assert.isFalse(/[\uD800-\uDBFF]$/.test(part))
    }
    const [p1, p2] = [RpcSerialization.makeNdjson().makeUnsafe(), RpcSerialization.makeNdjson().makeUnsafe()]
    eq(
      [parts.flatMap((p) => p1.decode(p)), splitFrame(new TextEncoder().encode(line), 5).flatMap((p) => p2.decode(p)), splitFrame("short", 10)],
      [[{ text: "a😀".repeat(5) }], [{ text: "a😀".repeat(5) }], ["short"]],
    )
  })
  it.live(
    "a 20 MiB message reaches a listener that takes 16 MiB, in parts that join to it",
    () =>
      Effect.gen(function* () {
        const [sender, receiver] = [yield* hostServer(false), yield* hostServer(false)]
        const line = `{"snapshot":"${"x".repeat(20 * 1024 * 1024)}"}\n`
        yield* pipe(yield* dial(sender.url), yield* dial(receiver.url), { split: SPLIT_AT }).pipe(Effect.forkScoped)
        const [from, to] = [yield* sender.connected, yield* receiver.connected]
        const joined = Effect.callback<string, string>((resume) => {
          let got = ""
          to.on("message", (d: Uint8Array) => {
            got += d.toString()
            if (got.length >= line.length) resume(Effect.succeed(got))
          })
          to.once("close", (code: number) => resume(Effect.fail(`closed with ${code}`)))
        })
        from.send(line)
        is(yield* joined, line)
      }).pipe(Effect.scoped),
    60_000,
  )
  it("speaksRpc: the RPC, not a relay's socket (a hop's ticket may be a browser's), a terminal's or a browser's", () => {
    eq(["/api/rpc", `/api/relay/${"a".repeat(64)}`, "/api/terminal/t1", "/api/browser/b1"].map(speaksRpc), [true, false, false, false])
  })
})

describe("compressed RPC pipes keep back-pressure in both directions (HE-159)", () => {
  it.live(
    "with compress: true on both ends, permessage-deflate is negotiated and back-pressure holds host -> client",
    () => runPipe("host", { compress: true }),
    60_000,
  )
  it.live("with compress: true on both ends, back-pressure holds client -> host", () => runPipe("client", { compress: true }), 60_000)
})
