import * as NodeHttpServerRequest from "@effect/platform-node/NodeHttpServerRequest"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { Array as Arr, Deferred, Effect, Layer } from "effect"
import type { Duration } from "effect"
import { RPC_MAX_MESSAGE } from "@huntaway/contracts"
import { HttpServerRequest } from "effect/http"
import type { HttpServerError } from "effect/http"
import { Socket } from "effect/socket"

// Two websockets piped frame for frame, for the relay (docs/plan/08-hosts.md, Relay). Checked in 7.0
// (`pipe.test.ts`): Effect's websocket `Reader` stops reading a peer (pauses it) while its frames wait unread, but its
// `Writer` hands a frame to `ws.send` and returns, so a pipe of `reader.pull` into `writer.writeAll` alone reads a fast
// peer as fast as it sends and keeps whatever the slow side has not taken in memory. Here each write also waits for the
// connection under the slow side to drain, so a slow reader slows the sender, in both directions.
//
// A piped socket is uncompressed by default (`accept`, `dial`), keeping binary/media streams (terminals, JPEG browser
// frames) free of zlib overhead. For RPC sockets (`compress: true`, `speaksRpc`), `permessage-deflate` IS negotiated on
// both ends: `dial` awaits `ws.send(frame, cb)` and `acceptWith({ compress: true })` awaits the server socket's `uncork`
// after each deflated frame lands on the TCP transport, before checking `writableNeedDrain`, so back-pressure still
// bounds memory across both zlib's queue and the TCP send buffer (HE-159).
//
// A listener takes a message of at most 16 MiB (`http/websocket.ts`), but an RPC answer can be far longer (a big
// board's snapshot). A pipe into a peer's listener (an answer to its request for a socket) is told to `split` an RPC
// socket's frames: RPC's NDJSON joins the parts of a line however it is cut (`splitFrame`). `dial` takes a message as
// long as RPC does, for the same answers coming the other way.

/**
 * `NodeWS.layerWebSocketConstructor` taking a message as long as RPC does: `ws`'s own limit is 100 MiB, less than RPC's
 * (`RPC_MAX_MESSAGE`). For the RPC clients of links (`LinkConnections`, `Hubs`).
 */
export const layerRpcWebSocketConstructor: Layer.Layer<Socket.WebSocketConstructor> = Layer.succeed(Socket.WebSocketConstructor)((url, options) =>
  options === undefined || typeof options === "string" || Array.isArray(options)
    ? new NodeWS.WebSocket(url, options, { maxPayload: RPC_MAX_MESSAGE })
    : new NodeWS.WebSocket(url, options.protocols, { headers: options.headers, maxPayload: RPC_MAX_MESSAGE }),
)

/**
 * Whether the socket at `path` speaks RPC, so its frames may be cut anywhere: see `splitFrame`. Not a relay's
 * (`/api/relay/<ticket>`, a mesh hop): its ticket may be for a terminal's or a browser's socket, whose frames are
 * messages.
 */
export const speaksRpc = (path: string): boolean => path === "/api/rpc"

/**
 * The longest frame a splitting pipe passes on whole: 4 Mi string code units, at most 12 MiB as UTF-8, or 4 MiB of
 * bytes. Within a listener's 16 MiB.
 */
export const SPLIT_AT = 4 * 1024 * 1024

/**
 * `frame` cut in parts of at most `max` code units (a string, never between the two halves of a surrogate pair) or bytes,
 * for an RPC socket: its NDJSON joins the parts of a line, and decodes bytes as one stream.
 */
export const splitFrame = (frame: string | Uint8Array, max: number = SPLIT_AT): Arr.NonEmptyReadonlyArray<string | Uint8Array> => {
  const length = typeof frame === "string" ? frame.length : frame.byteLength
  if (length <= max) return [frame]
  const parts: Array<string | Uint8Array> = []
  let start = 0
  while (start < length) {
    let end = Math.min(start + max, length)
    if (typeof frame === "string") {
      const last = frame.charCodeAt(end - 1)
      if (end < length && last >= 0xd800 && last <= 0xdbff) end -= 1
      parts.push(frame.slice(start, end))
    } else parts.push(frame.subarray(start, end))
    start = end
  }
  return Arr.isArrayNonEmpty(parts) ? parts : [frame]
}
/** The connection under a websocket: what a write waits on to drain. A Node `net.Socket` is one. */
export interface Transport {
  readonly writableNeedDrain: boolean
  readonly writableLength: number
  readonly destroyed: boolean
  once(event: "drain" | "close" | "pause", listener: () => void): unknown
  off(event: "drain" | "close" | "pause", listener: () => void): unknown
}

/** One end of a pipe: the socket, the connection under it once it is open, and an optional flush-aware writer. */
export interface Pipeable {
  readonly socket: Socket.Socket
  readonly transport: () => Transport | undefined
  /**
   * Writes `frames` and waits until every frame has cleared any permessage-deflate queue onto the underlying transport,
   * so `drained(transport())` sees the real TCP buffer. Undefined for uncompressed sockets, which use `socket.writer`.
   */
  readonly writeFlushed?: (frames: ReadonlyArray<string | Uint8Array>) => Effect.Effect<void, Socket.SocketError>
}

/** Waits until `transport` has room again (or has closed). */
const drained = (transport: Transport | undefined): Effect.Effect<void> =>
  transport === undefined || transport.destroyed || !transport.writableNeedDrain
    ? Effect.void
    : Effect.callback<void>((resume) => {
        const stop = () => {
          transport.off("drain", done)
          transport.off("close", done)
        }
        const done = () => {
          stop()
          resume(Effect.void)
        }
        transport.once("drain", done)
        transport.once("close", done)
        return Effect.sync(stop)
      })

const writeError = (cause: unknown) => new Socket.SocketError({ reason: new Socket.SocketWriteError({ cause }) })

/**
 * The websocket this request upgrades to, as one end of a pipe. Uncompressed by default; with `compress: true` (for
 * RPC streams), keeps `sec-websocket-extensions` so `permessage-deflate` is negotiated and waits for each deflated
 * frame to hit the TCP socket (`uncork`) before pulling the next batch.
 */
export const acceptWith = (
  options: { readonly compress?: boolean } = {},
): Effect.Effect<Pipeable, HttpServerError.HttpServerError, HttpServerRequest.HttpServerRequest> =>
  Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest
    const incoming = NodeHttpServerRequest.toIncomingMessage(request)
    const compress = options.compress === true
    if (!compress) {
      // `ws` negotiates from the headers of the request it is given, as the upgrade happens.
      delete incoming.headers["sec-websocket-extensions"]
    }
    const offeredDeflate =
      compress &&
      typeof incoming.headers["sec-websocket-extensions"] === "string" &&
      incoming.headers["sec-websocket-extensions"].includes("permessage-deflate")
    const socket = yield* request.upgrade
    if (!offeredDeflate) return { socket, transport: () => incoming.socket }

    // Server frames with a non-empty payload are unmasked (`[header, payload]`), so `ws`'s `Sender.sendFrame` always
    // calls `cork` -> `write(header)` -> `write(payload)` -> `uncork` once zlib finishes deflating each frame.
    const rawSocket = incoming.socket
    let flushed = 0
    let waiter: (() => void) | undefined
    const wake = () => {
      const fn = waiter
      waiter = undefined
      fn?.()
    }
    const rawUncork = rawSocket.uncork.bind(rawSocket)
    rawSocket.uncork = () => {
      rawUncork()
      flushed += 1
      wake()
    }
    rawSocket.once("close", wake)

    const waitFlushed = (target: number): Effect.Effect<void> =>
      flushed >= target || rawSocket.destroyed
        ? Effect.void
        : Effect.callback<void>((resume) => {
            const check = () => {
              if (flushed >= target || rawSocket.destroyed) resume(Effect.void)
              else waiter = check
            }
            waiter = check
            return Effect.sync(() => {
              if (waiter === check) waiter = undefined
            })
          })

    const writeFlushed = (frames: ReadonlyArray<string | Uint8Array>): Effect.Effect<void, Socket.SocketError> =>
      Effect.scoped(
        Effect.gen(function* () {
          const writer = yield* socket.writer
          let expected = flushed
          for (const frame of frames) {
            const len = typeof frame === "string" ? frame.length : frame.byteLength
            if (len > 0) expected += 1
          }
          if (Arr.isReadonlyArrayNonEmpty(frames)) yield* writer.writeAll(frames)
          yield* waitFlushed(expected)
        }),
      )

    return { socket, transport: () => rawSocket, writeFlushed }
  })

/** The websocket this request upgrades to, uncompressed, as one end of a pipe. */
export const accept: Effect.Effect<Pipeable, HttpServerError.HttpServerError, HttpServerRequest.HttpServerRequest> = acceptWith()

/**
 * A websocket to `url` with `headers` on its upgrade request, as one end of a pipe. It connects when the pipe first
 * reads it, within `openTimeout`; `onOpen` is given the connection under it. With `compress: true` (for RPC streams),
 * negotiates `permessage-deflate` and awaits `ws.send(frame, cb)` so back-pressure covers zlib's queue too.
 */
export const dial = (
  url: string,
  options: {
    readonly headers?: Readonly<Record<string, string>>
    /** Subprotocols to ask for (a Space's media socket's `rcdp.v2`). */
    readonly protocols?: ReadonlyArray<string>
    readonly openTimeout?: Duration.Input
    readonly onOpen?: (transport: Transport) => void
    /** Negotiate `permessage-deflate` (matching the listeners' 1 KiB threshold) with callback-paced back-pressure. */
    readonly compress?: boolean
  } = {},
) =>
  Effect.gen(function* () {
    // Set by `ws` once the upgrade is answered; read by the writes after.
    const under: { current: Transport | undefined } = { current: undefined }
    const readyWs = yield* Deferred.make<NodeWS.WebSocket>()
    const compress = options.compress === true
    const socket = yield* Socket.fromWebSocket(
      Effect.acquireRelease(
        Effect.sync(() => {
          const ws = new NodeWS.WebSocket(url, [...(options.protocols ?? [])], {
            headers: { ...options.headers },
            perMessageDeflate: compress ? { threshold: 1024 } : false,
            maxPayload: RPC_MAX_MESSAGE,
          })
          Deferred.doneUnsafe(readyWs, Effect.succeed(ws))
          ws.once("upgrade", (response) => {
            under.current = response.socket
            options.onOpen?.(response.socket)
          })
          // An error before open is the reader's to report; this keeps a late one from being unhandled.
          ws.on("error", () => undefined)
          return ws
        }),
        (ws) => Effect.sync(() => ws.close(1000)),
      ),
      { openTimeout: options.openTimeout ?? "30 seconds" },
    )
    const writeFlushed = compress
      ? (frames: ReadonlyArray<string | Uint8Array>): Effect.Effect<void, Socket.SocketError> =>
          Effect.flatMap(Deferred.await(readyWs), (ws) =>
            Effect.forEach(
              frames,
              (frame) =>
                Effect.callback<void, Socket.SocketError>((resume) => {
                  const sendNow = () => {
                    if (ws.readyState !== 1) return resume(Effect.fail(writeError("socket closed")))
                    ws.send(frame, (err) => {
                      if (err !== undefined && err !== null) resume(Effect.fail(writeError(err)))
                      else resume(Effect.void)
                    })
                  }
                  if (ws.readyState >= 2) return resume(Effect.fail(writeError("socket closed")))
                  if (ws.readyState === 1) return sendNow()
                  const onOpen = () => {
                    ws.off("close", onClose)
                    ws.off("error", onErr)
                    sendNow()
                  }
                  const onClose = () => {
                    ws.off("open", onOpen)
                    ws.off("error", onErr)
                    resume(Effect.fail(writeError("socket closed before open")))
                  }
                  const onErr = (err: Error) => {
                    ws.off("open", onOpen)
                    ws.off("close", onClose)
                    resume(Effect.fail(writeError(err)))
                  }
                  ws.once("open", onOpen)
                  ws.once("close", onClose)
                  ws.once("error", onErr)
                  return Effect.sync(() => {
                    ws.off("open", onOpen)
                    ws.off("close", onClose)
                    ws.off("error", onErr)
                  })
                }),
              { concurrency: 1, discard: true },
            ),
          )
      : undefined
    return { socket, transport: () => under.current, ...(writeFlushed === undefined ? {} : { writeFlushed }) } satisfies Pipeable
  })

/** How a pipe ended: the close code and reason one side gave, passed on to the other. */
export interface Ended {
  readonly code: number
  readonly reason: string
}

/** A code a peer may be sent: 1005, 1006 and 1015 are only ever reported, never sent. */
const sendable = (code: number): number =>
  code === 1000 || (code >= 1001 && code <= 1014 && code !== 1005 && code !== 1006) || (code >= 3000 && code <= 4999) ? code : 1011

const endedBy = (error: Socket.SocketError): Ended =>
  error.reason._tag === "SocketCloseError"
    ? { code: error.reason.code, reason: error.reason.closeReason ?? "" }
    : { code: 1011, reason: error.reason._tag === "SocketOpenError" ? "could not connect" : "connection lost" }

/**
 * Copies `from`'s frames to `to` until `from` ends, then closes `to` as `from` was closed. With `split`, frames longer
 * than it are cut (`splitFrame`).
 */
const forward = (from: Pipeable, to: Pipeable, onWrite: (bytes: number) => Effect.Effect<void>, split: number | undefined): Effect.Effect<Ended> =>
  Effect.gen(function* () {
    const reader = yield* from.socket.reader
    const writer = yield* to.socket.writer
    const ended = yield* Effect.gen(function* () {
      for (;;) {
        const pulled = yield* reader.pull
        const frames = split === undefined ? pulled : Arr.flatMap(pulled, (frame) => splitFrame(frame, split))
        if (to.writeFlushed !== undefined) yield* to.writeFlushed(frames)
        else yield* writer.writeAll(frames)
        yield* onWrite(frames.reduce((n, frame) => n + (typeof frame === "string" ? frame.length : frame.byteLength), 0))
        yield* drained(to.transport())
      }
    }).pipe(Effect.catch((error) => Effect.succeed(endedBy(error))))
    yield* writer.write(new Socket.CloseEvent(sendable(ended.code), ended.reason.slice(0, 120))).pipe(Effect.ignore)
    return ended
  }).pipe(
    Effect.catch((error) => Effect.succeed(endedBy(error))),
    Effect.scoped,
  )

/**
 * Pipes `a` and `b` both ways until either closes, then closes the other with the same code and reason. `onWrite` is
 * told the size of each batch written (tests watch it). `split` cuts longer frames (`splitFrame`): only for RPC.
 */
export const pipe = (
  a: Pipeable,
  b: Pipeable,
  options: { readonly onWrite?: (bytes: number) => Effect.Effect<void>; readonly split?: number } = {},
): Effect.Effect<Ended> => {
  const onWrite = options.onWrite ?? (() => Effect.void)
  return Effect.raceFirst(forward(a, b, onWrite, options.split), forward(b, a, onWrite, options.split))
}
