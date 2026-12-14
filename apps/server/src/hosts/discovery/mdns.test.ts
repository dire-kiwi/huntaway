import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, Fiber, Layer, Option, Queue, Ref, Scope, Stream, SubscriptionRef } from "effect"
import { TestClock } from "effect/testing"
import { createSocket } from "node:dgram"
import { HostId } from "@huntaway/contracts"
import { MDNS_PORT, parse, query, response } from "./dns.ts"
import type { Ad, Interfaces } from "./dns.ts"
import { browse, respond, sendOut, WAIT } from "./mdns.ts"
import type { Probed } from "./mdns.ts"
import { Udp } from "./Udp.ts"
import type { UdpMessage, UdpSocket } from "./Udp.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const ad = (hostId: string, port: number): Ad => ({ host_id: hostId, host_name: `name-${hostId}`, port, version: "1.2.3", protocol: 1 })
const LOOPBACK = "127.0.0.1"
const refuse = (what: string) => Effect.die(`a test tried ${what}`)
const noProbe = () => Effect.succeed(null)

const loopbackUdp = Effect.gen(function* () {
  const arrived = yield* Queue.unbounded<UdpMessage & { readonly to: number }>()
  const node = yield* Udp.pipe(Effect.provide(Udp.layerNode({ createSocket, networkInterfaces: (): Interfaces => ({}) })))
  const guarded = (sock: UdpSocket): UdpSocket => ({
    port: sock.port,
    messages: sock.messages.pipe(Stream.tap((m) => Queue.offer(arrived, { ...m, to: sock.port }))),
    send: (data, port, address) => (port === MDNS_PORT || address !== LOOPBACK ? refuse(`to send to ${address}:${port}`) : sock.send(data, port, address)),
    sendVia: () => refuse("a multicast send"),
    join: () => refuse("to join a multicast group"),
    setMulticastTtl: () => refuse("to set a multicast TTL"),
  })
  const udp = Udp.of({
    interfaces: Effect.succeed({}),
    bind: (port, address) =>
      port === MDNS_PORT || (port !== 0 && address !== LOOPBACK)
        ? refuse(`to bind ${address ?? "every address"}:${port}`)
        : Effect.map(node.bind(port, address), guarded),
  })
  return { layer: Layer.succeed(Udp, udp), arrived }
})

const arrivals = (arrived: Queue.Queue<UdpMessage & { readonly to: number }>, n: number, not: number) =>
  Stream.fromQueue(arrived).pipe(
    Stream.filter((m) => m.to !== not),
    Stream.take(n),
    Stream.runCollect,
  )
const startResponder = (layer: Layer.Layer<Udp>, id: string, port: number) =>
  Effect.map(respond(Effect.succeed(ad(id, port)), { port: 0, address: LOOPBACK }).pipe(Effect.provide(layer)), (r) => Option.getOrThrow(Option.fromNullOr(r)))
const mdnsTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Scope.Scope>, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped))

describe("the mDNS responder and browser, on loopback", () => {
  mdnsTest("a query on localhost finds the host answering there, once however often it answers", function* () {
    const { layer, arrived } = yield* loopbackUdp
    const r = yield* startResponder(layer, "h1", 7999)
    const browser = yield* browse({ port: r.port, httpPort: 1, targets: [LOOPBACK, LOOPBACK], peers: null, probe: noProbe }).pipe(
      Effect.provide(layer),
      Effect.forkChild,
    )
    yield* arrivals(arrived, 2, r.port)
    yield* TestClock.adjust(WAIT)
    const found = yield* Fiber.join(browser)
    eq(found.tailscale, false)
    eq(found.hosts, [
      { host_id: HostId.make("h1"), name: "name-h1", url: "http://127.0.0.1:7999", via: "lan", version: "1.2.3", protocol: 1, capabilities: null },
    ])
  })
  mdnsTest("queries for other services, responses and nonsense get no answer", function* () {
    const { layer, arrived } = yield* loopbackUdp
    const r = yield* startResponder(layer, "h1", 7999)
    const q = yield* Effect.flatMap(Udp, (udp) => udp.bind(0, LOOPBACK)).pipe(Effect.provide(layer), Effect.orDie)
    yield* q.messages.pipe(Stream.runDrain, Effect.forkScoped)
    const other = query()
    other.set(new TextEncoder().encode("_otherone"), new TextDecoder().decode(other).indexOf("_huntaway"))
    for (const m of [other, response(ad("x", 1), []), new TextEncoder().encode("x".repeat(600))]) yield* q.send(m, r.port, LOOPBACK)
    yield* q.send(query(7), r.port, LOOPBACK)
    const [first] = yield* arrivals(arrived, 1, r.port)
    assert.strictEqual(first === undefined ? null : parse(first.data)?.id, 7)
  })
  mdnsTest("a Tailscale peer that doesn't answer mDNS is found on its HTTP port's health", function* () {
    const { layer } = yield* loopbackUdp
    const quiet = yield* Effect.flatMap(Udp, (udp) => udp.bind(0, LOOPBACK)).pipe(Effect.provide(layer), Effect.orDie)
    const asked = yield* Ref.make<ReadonlyArray<string>>([])
    const health: Probed = { host_id: "h9", version: "0.1.0", protocol: 1, capabilities: [] }
    const probe = (url: string) =>
      Effect.as(
        Ref.update(asked, (a) => [...a, url]),
        health,
      )
    const browser = yield* browse({ port: quiet.port, httpPort: 7123, targets: [], peers: [{ name: "box", ip: LOOPBACK }], probe }).pipe(
      Effect.provide(layer),
      Effect.forkChild,
    )
    yield* TestClock.adjust(WAIT)
    const found = yield* Fiber.join(browser)
    eq([found.tailscale, yield* Ref.get(asked)], [true, ["http://127.0.0.1:7123"]])
    eq(found.hosts, [
      { host_id: HostId.make("h9"), name: "box", url: "http://127.0.0.1:7123", via: "tailscale", version: "0.1.0", protocol: 1, capabilities: [] },
    ])
  })
  mdnsTest("a Tailscale peer that answers mDNS isn't listed again from its HTTP port", function* () {
    const { layer, arrived } = yield* loopbackUdp
    const r = yield* startResponder(layer, "h3", 7000)
    const health: Probed = { host_id: "h3", version: "1.2.3", protocol: 1, capabilities: [] }
    const browser = yield* browse({
      port: r.port,
      httpPort: 7123,
      targets: [],
      peers: [{ name: "box", ip: LOOPBACK }],
      probe: () => Effect.succeed(health),
    }).pipe(Effect.provide(layer), Effect.forkChild)
    yield* arrivals(arrived, 1, r.port)
    yield* TestClock.adjust(WAIT)
    eq(
      (yield* Fiber.join(browser)).hosts.map((h) => [h.host_id, h.url, h.via]),
      [["h3", "http://127.0.0.1:7000", "tailscale"]],
    )
  })
  mdnsTest("a responder renews its socket every so often, on the same port, and answers all along", function* () {
    const { layer, arrived } = yield* loopbackUdp
    const scope = yield* Scope.make()
    const r = yield* startResponder(layer, "h4", 7004).pipe(Scope.provide(scope))
    const find = (wait: boolean) =>
      Effect.gen(function* () {
        const browser = yield* browse({ port: r.port, httpPort: 1, targets: [LOOPBACK], peers: null, probe: noProbe }).pipe(
          Effect.provide(layer),
          Effect.forkChild,
        )
        if (wait) yield* arrivals(arrived, 1, r.port)
        yield* TestClock.adjust(WAIT)
        return (yield* Fiber.join(browser)).hosts.map((h) => h.url)
      })
    for (let i = 1; i <= 3; i++) {
      const renewed = yield* SubscriptionRef.changes(r.renewed).pipe(
        Stream.filter((n) => n >= i),
        Stream.runHead,
        Effect.forkChild,
      )
      yield* TestClock.adjust("30 seconds")
      yield* Fiber.join(renewed)
      eq(yield* find(true), ["http://127.0.0.1:7004"])
    }
    yield* Scope.close(scope, Exit.void)
    eq(yield* find(false), [])
  })
})

const fakeSocket = (incoming: Queue.Queue<UdpMessage>, out: Queue.Queue<string>): UdpSocket => {
  let iface = ""
  return {
    port: MDNS_PORT,
    messages: Stream.fromQueue(incoming),
    send: () => Effect.void,
    sendVia: (_d, _p, _g, via) =>
      Effect.andThen(
        Effect.sync(() => {
          iface = via
        }),
        Effect.andThen(
          Effect.yieldNow,
          Effect.suspend(() => Queue.offer(out, iface)),
        ),
      ),
    join: () => Effect.void,
    setMulticastTtl: () => Effect.void,
  }
}
const iface = (address: string) => ({ address, family: "IPv4", internal: false })

describe("multicast, on a fake socket", () => {
  mdnsTest("multicast goes out of each network in turn, not all of it out of the last", function* () {
    const out = yield* Queue.unbounded<string>()
    yield* sendOut(fakeSocket(yield* Queue.unbounded<UdpMessage>(), out), query(), ["10.9.0.1", "10.9.1.1"])
    eq(yield* Queue.clear(out), ["10.9.0.1", "10.9.1.1"])
  })
  mdnsTest("a responder's answers to queries that come together don't interleave", function* () {
    const [out, incoming] = [yield* Queue.unbounded<string>(), yield* Queue.unbounded<UdpMessage>()]
    const udp = Udp.of({
      interfaces: Effect.succeed({ eth0: [iface("10.9.0.1")], eth1: [iface("10.9.1.1")] }),
      bind: () => Effect.succeed(fakeSocket(incoming, out)),
    })
    yield* respond(Effect.succeed(ad("h5", 7005))).pipe(Effect.provideService(Udp, udp))
    for (let i = 0; i < 2; i++) yield* Queue.offer(incoming, { data: query(), address: "10.9.0.7", port: MDNS_PORT })
    eq(yield* Stream.fromQueue(out).pipe(Stream.take(4), Stream.runCollect), ["10.9.0.1", "10.9.1.1", "10.9.0.1", "10.9.1.1"])
  })
})
