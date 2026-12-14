import { describe, expect, it } from "@effect/vitest"
import { Context, Deferred, Effect, Exit, Layer, Ref, SubscriptionRef } from "effect"
import { AtomRegistry } from "effect/reactivity"
import { Socket } from "effect/socket"
import { HostId, ProjectId, PROTOCOL, TaskId } from "@huntaway/contracts"
import { boardAtom, HostClient, hostSessionAtom, hostSocketUrl, localHostIdAtom, relaySocket, relayUrl, serverUrlAtom, socketSession } from "../src/index.ts"
import type { HostSession } from "../src/index.ts"
import { fakeHost } from "./fakeHost.ts"
import { hostEntry, project, snapshot, task } from "./fixtures.ts"
import { registryFor, until } from "./registry.ts"

const linked = (id: string, name: string) =>
  Effect.gen(function* () {
    const host = yield* fakeHost(id)
    const projectId = ProjectId.make(`project-${id}`)
    host.snapshot = snapshot({
      projects: [project({ id: projectId, name })],
      tasks: [task({ id: TaskId.make(`task-${id}`), project_id: projectId, title: `${name}'s task` })],
    })
    return host
  })

const setup = Effect.gen(function* () {
  const hub = yield* fakeHost("hub")
  const b = yield* linked("b", "Bravo")
  const c = yield* linked("c", "Charlie")
  const local = hostEntry("hub", { name: "hub's machine", local: true, mode: "local", url: null })
  return { hub, b, c, local }
})

const titles = (board: { readonly tasks: Readonly<Record<string, { readonly title: string }>> }) => Object.values(board.tasks).map((t) => t.title)

describe("linked hosts", () => {
  it.effect("merges linked hosts, tracks additions/removals, drops/reconnects, and skips outdated protocol hosts", () =>
    Effect.gen(function* () {
      const { hub, b, c, local } = yield* setup
      yield* SubscriptionRef.set(hub.hosts, [local, hostEntry("b", { name: "Build box", uplink: true }), hostEntry("c", { mode: "ssh", url: "ssh://me@c" })])
      const registry = yield* registryFor(hub, b, c)
      const board = yield* until(registry, boardAtom, (x) => x.loaded && x.hosts.filter((h) => h.connected).length === 3 && Object.keys(x.tasks).length === 3)
      expect(board.hosts.map((h) => [h.id, h.name, h.local, h.mode])).toEqual([
        ["hub", "hub's machine", true, "local"],
        ["b", "Build box", false, "outbound"],
        ["c", "c link", false, "ssh"],
      ])
      expect([board.hosts.find((h) => h.id === "b")?.uplink, board.hosts.find((h) => h.id === "c")?.url, board.tasks["task-b"]?.host_id]).toEqual([
        true,
        "ssh://me@c",
        "b",
      ])
      expect(titles(board).toSorted()).toEqual(["A task", "Bravo's task", "Charlie's task"])
      expect(board.projects.map((p) => [p.host_id, p.name])).toEqual([
        ["b", "Bravo"],
        ["c", "Charlie"],
        ["hub", "Demo"],
      ])
      expect([hub.builds(), b.builds(), c.builds()]).toEqual([1, 1, 1])

      yield* b.drop
      yield* SubscriptionRef.set(hub.hosts, [
        local,
        hostEntry("b", { connected: false, status: "offline", status_reason: "connection refused" }),
        hostEntry("c"),
      ])
      const offline = yield* until(registry, boardAtom, (x) => x.hosts.find((h) => h.id === "b")?.status === "offline")
      expect([offline.hosts.find((h) => h.id === "b")?.connected, offline.tasks["task-b"]?.title, registry.get(hostSessionAtom(b.id)).state._tag]).toEqual([
        false,
        "Bravo's task",
        "offline",
      ])
      yield* b.reconnect
      yield* until(registry, boardAtom, (x) => x.hosts.find((h) => h.id === "b")?.connected === true)
      expect(b.subscriptions.at(-1)).toEqual({ boot: "boot-1", seq: 1 })

      yield* SubscriptionRef.set(hub.hosts, [local, hostEntry("c", { mode: "ssh" })])
      const forgotten = yield* until(registry, boardAtom, (x) => x.hosts.length === 2)
      expect(titles(forgotten).toSorted()).toEqual(["A task", "Charlie's task"])
    }).pipe(Effect.scoped),
  )

  it.effect("marks a linked host with another protocol needs_update without subscribing", () =>
    Effect.gen(function* () {
      const { hub, b, c, local } = yield* setup
      yield* SubscriptionRef.set(hub.hosts, [local, hostEntry("b"), hostEntry("c", { connected: false, protocol: PROTOCOL + 1, status: "needs_update" })])
      const registry = yield* registryFor(hub, b, c)
      const board = yield* until(registry, boardAtom, (x) => Object.keys(x.tasks).length === 2 && x.hosts.length === 3)
      expect(board.hosts.find((h) => h.id === "c")).toMatchObject({ connected: false, status: "needs_update" })
      expect(registry.get(hostSessionAtom(c.id)).state).toEqual({ _tag: "needs_update", protocol: PROTOCOL + 1 })
      expect([c.builds(), c.subscriptions.length]).toEqual([0, 0])
      expect(titles(board).toSorted()).toEqual(["A task", "Bravo's task"])
    }).pipe(Effect.scoped),
  )
})

const frameText = (chunk: unknown) => (typeof chunk === "string" ? chunk : chunk instanceof Uint8Array ? String.fromCharCode(...chunk) : "")

const framesOf = (session: (socket: Layer.Layer<Socket.Socket>) => Layer.Layer<HostClient | HostSession>) =>
  Effect.gen(function* () {
    const written = yield* Ref.make<ReadonlyArray<string>>([])
    const sent = yield* Deferred.make<void>()
    const record = (chunks: ReadonlyArray<unknown>) =>
      Effect.andThen(
        Ref.update(written, (all) => [...all, ...chunks.map(frameText)]),
        Effect.flatMap(Ref.get(written), (all) => (all.some((f) => f.includes("host.info")) ? Deferred.succeed(sent, undefined) : Effect.void)),
      )
    const socket = Layer.succeed(
      Socket.Socket,
      Socket.make({
        reader: Effect.succeed({ pull: Effect.never, upgrade: Socket.SocketUpgradeError.unsupported }),
        writer: Effect.succeed({ write: (chunk) => record([chunk]), writeAll: (chunks) => record(chunks) }),
      }),
    )
    const context = yield* Layer.build(session(socket))
    yield* Effect.forkScoped(Context.get(context, HostClient)("host.info", undefined))
    yield* Deferred.await(sent)
    return (yield* Ref.get(written)).join("\n")
  }).pipe(Effect.scoped)

describe("relay socket & session headers", () => {
  it.effect("routes local sockets directly, linked sockets via relay, and requests fresh tickets", () =>
    Effect.gen(function* () {
      expect(relayUrl("ws://hub:7878/api/rpc", "abc")).toBe("ws://hub:7878/api/relay/abc")
      expect(relayUrl("wss://board.example/api/rpc", "a/b")).toBe("wss://board.example/api/relay/a%2Fb")

      const { hub, b, local } = yield* setup
      yield* SubscriptionRef.set(hub.hosts, [local, hostEntry("b")])
      hub.on("hub.hosts.openRelay", () => Effect.succeed({ ticket: "relay-1" }))
      const registry = yield* registryFor(hub, b)
      registry.set(serverUrlAtom, "wss://board.example/api/rpc")
      registry.mount(localHostIdAtom)
      yield* until(registry, localHostIdAtom, (id) => id !== null)
      const url = (host: string) =>
        hostSocketUrl(HostId.make(host), "/api/terminal/t1", "?cols=80&rows=24").pipe(Effect.provideService(AtomRegistry.AtomRegistry, registry))
      expect(yield* url("hub")).toBe("wss://board.example/api/terminal/t1?cols=80&rows=24")
      expect(hub.calls.some(([m]) => m === "hub.hosts.openRelay")).toBe(false)
      expect(yield* url("b")).toBe("wss://board.example/api/relay/relay-1")
      expect(hub.calls.find(([m]) => m === "hub.hosts.openRelay")?.[1]).toEqual({ host_id: "b", path: "/api/terminal/t1" })

      const opened: Array<string> = []
      const closed = Layer.succeed(Socket.WebSocketConstructor)((u) => {
        opened.push(u)
        return { readyState: 3, addEventListener: () => {}, removeEventListener: () => {}, close: () => {}, send: () => {} }
      })
      const n = yield* Ref.make(0)
      const ticket = Effect.flatMap(
        Ref.updateAndGet(n, (i) => i + 1),
        (i) => (i < 3 ? Effect.succeed(`ticket-${i}`) : Effect.fail("host offline")),
      )
      const socket = yield* relaySocket("ws://hub/api/rpc", ticket).pipe(Effect.provide(closed))
      expect(Exit.isFailure(yield* Effect.exit(Effect.scoped(socket.reader))) && Exit.isFailure(yield* Effect.exit(Effect.scoped(socket.reader)))).toBe(true)
      expect(opened).toEqual(["ws://hub/api/relay/ticket-1", "ws://hub/api/relay/ticket-2"])
      expect((yield* Effect.flip(Effect.scoped(socket.reader))).reason._tag).toBe("SocketOpenError")
      expect(opened).toHaveLength(2)
    }).pipe(Effect.scoped),
  )

  it.live("sends no token on relayed sessions and keeps the board token on own sessions", () =>
    Effect.gen(function* () {
      const relayed = yield* framesOf((socket) => socketSession(socket, null))
      expect(relayed).toContain("host.info")
      expect(relayed).not.toContain("authorization")
      expect(yield* framesOf((socket) => socketSession(socket, "the-board-token"))).toContain("Bearer the-board-token")
    }),
  )
})
