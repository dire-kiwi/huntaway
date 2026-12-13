import * as NodeHttpServerRequest from "@effect/platform-node/NodeHttpServerRequest"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { Array as Arr, Deferred, Effect, Layer } from "effect"
import type { Duration } from "effect"
import { RPC_MAX_MESSAGE } from "@huntaway/contracts"
import { HttpServerRequest } from "effect/http"
import type { HttpServerError } from "effect/http"
import { Socket } from "effect/socket"

export const layerRpcWebSocketConstructor: Layer.Layer<Socket.WebSocketConstructor> = Layer.succeed(Socket.WebSocketConstructor)((url, options) =>
  options === undefined || typeof options === "string" || Array.isArray(options)
    ? new NodeWS.WebSocket(url, options, { maxPayload: RPC_MAX_MESSAGE })
    : new NodeWS.WebSocket(url, options.protocols, { headers: options.headers, maxPayload: RPC_MAX_MESSAGE }),
)

export const speaksRpc = (path: string): boolean => path === "/api/rpc"
export const SPLIT_AT = 4 * 1024 * 1024
const frameLen = (frame: string | Uint8Array) => (typeof frame === "string" ? frame.length : frame.byteLength)

export const splitFrame = (frame: string | Uint8Array, max: number = SPLIT_AT): Arr.NonEmptyReadonlyArray<string | Uint8Array> => {
  const length = frameLen(frame)
  if (length <= max) return [frame]
  const parts: Array<string | Uint8Array> = []
  for (let start = 0; start < length;) {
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

export interface Transport {
  readonly writableNeedDrain: boolean
  readonly writableLength: number
  readonly destroyed: boolean
  once(event: "drain" | "close" | "pause", listener: () => void): unknown
  off(event: "drain" | "close" | "pause", listener: () => void): unknown
}

export type Pipeable = {
  readonly socket: Socket.Socket
  readonly transport: () => Transport | undefined
  readonly writeFlushed?: (frames: ReadonlyArray<string | Uint8Array>) => Effect.Effect<void, Socket.SocketError>
}
export type Ended = { readonly code: number; readonly reason: string }

const drained = (transport: Transport | undefined): Effect.Effect<void> =>
  transport === undefined || transport.destroyed || !transport.writableNeedDrain
    ? Effect.void
    : Effect.callback<void>((resume) => {
        const stop = () => (transport.off("drain", done), transport.off("close", done))
        const done = () => (stop(), resume(Effect.void))
        transport.once("drain", done)
        transport.once("close", done)
        return Effect.sync(stop)
      })

const writeError = (cause: unknown) => new Socket.SocketError({ reason: new Socket.SocketWriteError({ cause }) })

export const acceptWith = (
  options: { readonly compress?: boolean } = {},
): Effect.Effect<Pipeable, HttpServerError.HttpServerError, HttpServerRequest.HttpServerRequest> =>
  Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest
    const incoming = NodeHttpServerRequest.toIncomingMessage(request)
    const compress = options.compress === true
    if (!compress) delete incoming.headers["sec-websocket-extensions"]
    const ext = incoming.headers["sec-websocket-extensions"]
    const socket = yield* request.upgrade
    if (!compress || typeof ext !== "string" || !ext.includes("permessage-deflate")) return { socket, transport: () => incoming.socket }

    const raw = incoming.socket
    let flushed = 0
    let waiter: (() => void) | undefined
    const wake = () => {
      const fn = waiter
      waiter = undefined
      fn?.()
    }
    const rawUncork = raw.uncork.bind(raw)
    raw.uncork = () => (rawUncork(), (flushed += 1), wake())
    raw.once("close", wake)
    const waitFlushed = (target: number): Effect.Effect<void> =>
      flushed >= target || raw.destroyed
        ? Effect.void
        : Effect.callback<void>((resume) => {
            const check = () => (flushed >= target || raw.destroyed ? resume(Effect.void) : (waiter = check))
            waiter = check
            return Effect.sync(() => {
              if (waiter === check) waiter = undefined
            })
          })

    return {
      socket,
      transport: () => raw,
      writeFlushed: (frames) =>
        Effect.scoped(
          Effect.gen(function* () {
            const writer = yield* socket.writer
            const expected = flushed + frames.filter((f) => frameLen(f) > 0).length
            if (Arr.isReadonlyArrayNonEmpty(frames)) yield* writer.writeAll(frames)
            yield* waitFlushed(expected)
          }),
        ),
    }
  })

export const accept = acceptWith()

const sendFrame = (ws: NodeWS.WebSocket, frame: string | Uint8Array) =>
  Effect.callback<void, Socket.SocketError>((resume) => {
    const sendNow = () =>
      ws.readyState !== 1
        ? resume(Effect.fail(writeError("socket closed")))
        : ws.send(frame, (err) => resume(err == null ? Effect.void : Effect.fail(writeError(err))))
    if (ws.readyState >= 2) return resume(Effect.fail(writeError("socket closed")))
    if (ws.readyState === 1) return sendNow()
    const off = () => (ws.off("open", onOpen), ws.off("close", onClose), ws.off("error", onErr))
    const onOpen = () => (off(), sendNow())
    const onClose = () => (off(), resume(Effect.fail(writeError("socket closed before open"))))
    const onErr = (err: Error) => (off(), resume(Effect.fail(writeError(err))))
    ws.once("open", onOpen)
    ws.once("close", onClose)
    ws.once("error", onErr)
    return Effect.sync(off)
  })

export const dial = (
  url: string,
  options: {
    readonly headers?: Readonly<Record<string, string>>
    readonly protocols?: ReadonlyArray<string>
    readonly openTimeout?: Duration.Input
    readonly onOpen?: (transport: Transport) => void
    readonly compress?: boolean
  } = {},
) =>
  Effect.gen(function* () {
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
          ws.on("error", () => undefined)
          return ws
        }),
        (ws) => Effect.sync(() => ws.close(1000)),
      ),
      { openTimeout: options.openTimeout ?? "30 seconds" },
    )
    const writeFlushed = compress
      ? (frames: ReadonlyArray<string | Uint8Array>) =>
          Effect.flatMap(Deferred.await(readyWs), (ws) => Effect.forEach(frames, (frame) => sendFrame(ws, frame), { concurrency: 1, discard: true }))
      : undefined
    return { socket, transport: () => under.current, ...(writeFlushed === undefined ? {} : { writeFlushed }) } satisfies Pipeable
  })

const sendable = (code: number) =>
  code === 1000 || (code >= 1001 && code <= 1014 && code !== 1005 && code !== 1006) || (code >= 3000 && code <= 4999) ? code : 1011
const endedBy = (error: Socket.SocketError): Ended =>
  error.reason._tag === "SocketCloseError"
    ? { code: error.reason.code, reason: error.reason.closeReason ?? "" }
    : { code: 1011, reason: error.reason._tag === "SocketOpenError" ? "could not connect" : "connection lost" }

const forward = (from: Pipeable, to: Pipeable, onWrite: (bytes: number) => Effect.Effect<void>, split: number | undefined): Effect.Effect<Ended> =>
  Effect.gen(function* () {
    const reader = yield* from.socket.reader
    const writer = yield* to.socket.writer
    const ended = yield* Effect.gen(function* () {
      for (;;) {
        const pulled = yield* reader.pull
        const frames = split === undefined ? pulled : Arr.flatMap(pulled, (frame) => splitFrame(frame, split))
        yield* to.writeFlushed !== undefined ? to.writeFlushed(frames) : writer.writeAll(frames)
        yield* onWrite(frames.reduce((n, frame) => n + frameLen(frame), 0))
        yield* drained(to.transport())
      }
    }).pipe(Effect.catch((error) => Effect.succeed(endedBy(error))))
    yield* writer.write(new Socket.CloseEvent(sendable(ended.code), ended.reason.slice(0, 120))).pipe(Effect.ignore)
    return ended
  }).pipe(
    Effect.catch((error) => Effect.succeed(endedBy(error))),
    Effect.scoped,
  )

export const pipe = (
  a: Pipeable,
  b: Pipeable,
  options: { readonly onWrite?: (bytes: number) => Effect.Effect<void>; readonly split?: number } = {},
): Effect.Effect<Ended> => {
  const onWrite = options.onWrite ?? (() => Effect.void)
  return Effect.raceFirst(forward(a, b, onWrite, options.split), forward(b, a, onWrite, options.split))
}
