import { Context, Effect, Layer, Queue, Schema, Stream } from "effect"
import type { Scope } from "effect"
import type { Interfaces } from "./dns.ts"

export interface UdpMessage {
  readonly data: Uint8Array
  readonly address: string
  readonly port: number
}
export interface UdpSocket {
  readonly port: number
  readonly messages: Stream.Stream<UdpMessage>
  readonly send: (data: Uint8Array, port: number, address: string) => Effect.Effect<void>
  readonly sendVia: (data: Uint8Array, port: number, group: string, via: string) => Effect.Effect<void>
  readonly join: (group: string, via: string) => Effect.Effect<void>
  readonly setMulticastTtl: (ttl: number) => Effect.Effect<void>
}

export class UdpBindFailed extends Schema.TaggedError<UdpBindFailed, { readonly brand: unique symbol }>()("UdpBindFailed", {
  port: Schema.Int,
  reason: Schema.String,
}) {}

export interface DgramSocket {
  bind(port: number, address: string | undefined, callback: () => void): unknown
  on(event: "message", listener: (msg: Uint8Array, from: { readonly address: string; readonly port: number }) => void): unknown
  on(event: "error", listener: (error: Error) => void): unknown
  once(event: "error", listener: (error: Error) => void): unknown
  off(event: "error", listener: (error: Error) => void): unknown
  send(msg: Uint8Array, port: number, address: string, callback: (error: Error | null) => void): void
  addMembership(group: string, via: string): void
  setMulticastInterface(via: string): void
  setMulticastTTL(ttl: number): unknown
  address(): { readonly port: number }
  close(): unknown
}
export interface NodeUdp {
  readonly createSocket: (options: { readonly type: "udp4"; readonly reuseAddr: boolean }) => DgramSocket
  readonly networkInterfaces: () => Interfaces
}

const sent = (go: (done: (error: Error | null) => void) => void, what: string) =>
  Effect.callback<void>((resume) => {
    try {
      go((error) => resume(error === null ? Effect.void : Effect.logDebug(`discovery: sending ${what}: ${error.message}`)))
    } catch (error) {
      resume(Effect.logDebug(`discovery: sending ${what}`, error))
    }
  })

export class Udp extends Context.Service<
  Udp,
  { readonly bind: (port: number, address?: string) => Effect.Effect<UdpSocket, UdpBindFailed, Scope.Scope>; readonly interfaces: Effect.Effect<Interfaces> }
>()("huntaway-server/hosts/discovery/Udp") {
  static readonly layerNode = (node: NodeUdp) =>
    Layer.succeed(
      Udp,
      Udp.of({
        interfaces: Effect.sync(node.networkInterfaces),
        bind: (port, address) =>
          Effect.gen(function* () {
            const socket = yield* Effect.acquireRelease(
              Effect.callback<DgramSocket, UdpBindFailed>((resume) => {
                const sock = node.createSocket({ type: "udp4", reuseAddr: true })
                const fail = (error: Error) => {
                  sock.close()
                  resume(Effect.fail(new UdpBindFailed({ port, reason: error.message })))
                }
                sock.once("error", fail)
                sock.bind(port, address, () => {
                  sock.off("error", fail)
                  resume(Effect.succeed(sock))
                })
              }),
              (sock) => Effect.sync(() => sock.close()),
            )
            const queue = yield* Queue.sliding<UdpMessage>(1024)
            socket.on("message", (data, from) => Queue.offerUnsafe(queue, { data, address: from.address, port: from.port }))
            socket.on("error", () => undefined)
            return {
              port: socket.address().port,
              messages: Stream.fromQueue(queue),
              send: (data, to, at) => sent((done) => socket.send(data, to, at, done), `to ${at}`),
              sendVia: (data, to, group, via) =>
                sent((done) => {
                  socket.setMulticastInterface(via)
                  socket.send(data, to, group, done)
                }, `out of ${via}`),
              join: (group, via) =>
                Effect.suspend(() => {
                  try {
                    socket.addMembership(group, via)
                    return Effect.void
                  } catch (error) {
                    return Effect.logDebug(`discovery: joining mDNS on ${via}`, error)
                  }
                }),
              setMulticastTtl: (ttl) => Effect.asVoid(Effect.sync(() => socket.setMulticastTTL(ttl))),
            } satisfies UdpSocket
          }),
      }),
    )
}
