import { Duration, Effect, Exit, Fiber, Scope, Stream, SubscriptionRef } from "effect"
import { HostId } from "@huntaway/contracts"
import { asksForUs, hostsHeard, isPrivate, isTailscale, lanAddresses, MDNS_GROUP, MDNS_PORT, parse, query, response } from "./dns.ts"
import type { Ad, Found, Peer } from "./dns.ts"
import { Udp } from "./Udp.ts"
import type { UdpMessage, UdpSocket } from "./Udp.ts"

export const RENEW = Duration.seconds(30)
export const WAIT = Duration.millis(1500)

export interface Responder {
  readonly port: number
  readonly renewed: SubscriptionRef.SubscriptionRef<number>
}
export interface RespondOptions {
  readonly port?: number
  readonly address?: string
  readonly renew?: Duration.Input
}
export interface Probed {
  readonly host_id: string | null
  readonly version: string | null
  readonly protocol: number | null
  readonly capabilities: ReadonlyArray<string>
}
export interface BrowseOptions {
  readonly port?: number
  readonly httpPort: number
  readonly wait?: Duration.Input
  readonly targets?: ReadonlyArray<string>
  readonly peers: ReadonlyArray<Peer> | null
  readonly probe: (url: string, timeout: Duration.Input) => Effect.Effect<Probed | null>
}

export const sendOut = (sock: UdpSocket, msg: Uint8Array, ips: ReadonlyArray<string>, port = MDNS_PORT, group = MDNS_GROUP) =>
  Effect.forEach(ips, (ip) => sock.sendVia(msg, port, group, ip), { concurrency: 1, discard: true })

const answerOn = (ad: Effect.Effect<Ad>, port: number, address: string | undefined) =>
  Effect.gen(function* () {
    const udp = yield* Udp
    const sock = yield* udp.bind(port, address)
    const lan = Effect.map(udp.interfaces, lanAddresses)
    if (address === undefined) {
      yield* sock.setMulticastTtl(255)
      for (const ip of yield* lan) yield* sock.join(MDNS_GROUP, ip)
    }
    yield* sock.messages.pipe(
      Stream.runForEach((m: UdpMessage) =>
        Effect.gen(function* () {
          const p = parse(m.data)
          if (p === null || !asksForUs(p)) return
          const ips = yield* lan
          if (m.port !== MDNS_PORT) {
            if (isPrivate(m.address)) yield* sock.send(response(yield* ad, ips, p.id), m.port, m.address)
            return
          }
          yield* sendOut(sock, response(yield* ad, ips), ips)
        }),
      ),
      Effect.forkScoped,
    )
    return sock
  })

export const respond = (ad: Effect.Effect<Ad>, options: RespondOptions = {}) =>
  Effect.gen(function* () {
    const outer = yield* Effect.scope
    const openOn = (port: number) =>
      Effect.gen(function* () {
        const scope = yield* Scope.fork(outer)
        const sock = yield* answerOn(ad, port, options.address).pipe(
          Scope.provide(scope),
          Effect.onError(() => Scope.close(scope, Exit.void)),
        )
        return { sock, scope }
      })
    const first = yield* Effect.option(openOn(options.port ?? MDNS_PORT))
    if (first._tag === "None") return null
    const port = first.value.sock.port
    let current = first.value.scope
    const renewed = yield* SubscriptionRef.make(0)
    yield* Effect.gen(function* () {
      const next = yield* Effect.option(openOn(port))
      if (next._tag === "None") return
      yield* Scope.close(current, Exit.void)
      current = next.value.scope
      yield* SubscriptionRef.update(renewed, (n) => n + 1)
    }).pipe(Effect.delay(options.renew ?? RENEW), Effect.forever, Effect.forkScoped)
    return { port, renewed } satisfies Responder
  })

export const browse = (o: BrowseOptions) =>
  Effect.gen(function* () {
    const udp = yield* Udp
    const [port, wait] = [o.port ?? MDNS_PORT, o.wait ?? WAIT]
    const peerIps = new Set((o.peers ?? []).map((p) => p.ip))
    const found = new Map<string, Found>()
    const answered = new Set<string>()
    const listen = (sock: UdpSocket) =>
      sock.messages.pipe(
        Stream.runForEach((m: UdpMessage) =>
          Effect.sync(() => {
            for (const { ip, host: h } of hostsHeard(m.data, m.address)) {
              answered.add(m.address)
              const via = peerIps.has(ip) || isTailscale(ip) ? "tailscale" : "lan"
              const key = `${h.host_id} ${via}`
              if (!found.has(key)) found.set(key, { ...h, via })
            }
          }),
        ),
        Effect.forkScoped,
      )
    const probing = yield* Effect.forEach(o.peers ?? [], (p) => Effect.map(o.probe(`http://${p.ip}:${o.httpPort}`, wait), (h) => [p, h] as const), {
      concurrency: "unbounded",
    }).pipe(Effect.forkChild)
    yield* Effect.scoped(
      Effect.gen(function* () {
        if (o.targets === undefined) {
          const group = yield* Effect.option(udp.bind(MDNS_PORT))
          if (group._tag === "Some") {
            const ips = lanAddresses(yield* udp.interfaces)
            yield* listen(group.value)
            for (const ip of ips) yield* group.value.join(MDNS_GROUP, ip)
            yield* group.value.setMulticastTtl(255)
            yield* sendOut(group.value, query(), ips)
          }
        }
        const direct = yield* Effect.option(udp.bind(0))
        if (direct._tag === "Some") {
          yield* listen(direct.value)
          for (const t of [...(o.targets ?? []), ...peerIps]) yield* direct.value.send(query(1), port, t)
        }
        yield* Effect.sleep(wait)
      }),
    ).pipe(Effect.ignore)
    for (const [p, h] of yield* Fiber.join(probing)) {
      if (h === null || answered.has(p.ip)) continue
      const url = `http://${p.ip}:${o.httpPort}`
      found.set(url, {
        host_id: h.host_id === null ? null : HostId.make(h.host_id),
        name: p.name,
        url,
        via: "tailscale",
        version: h.version,
        protocol: h.protocol,
        capabilities: h.capabilities,
      })
    }
    return { hosts: [...found.values()], tailscale: o.peers !== null }
  })
