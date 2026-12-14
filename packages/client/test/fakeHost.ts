import { type Cause, Effect, Latch, Layer, Predicate, Queue, Stream, SubscriptionRef } from "effect"
import { RpcClientError } from "effect/rpc"
import { Socket } from "effect/socket"
import { type BoardEvent, type BoardMessage, type BoardSnapshot, type Health, type Host, HostId, PROTOCOL, Unauthorized } from "@huntaway/contracts"
import { connecting, HostClient, HostSession } from "../src/index.ts"
import { hostEntry, info, snapshot } from "./fixtures.ts"

type Handler = (payload: unknown) => Effect.Effect<unknown, { readonly _tag: string }> | Stream.Stream<unknown, unknown>

export interface FakeHost {
  readonly id: HostId
  readonly layer: Layer.Layer<HostClient | HostSession>
  readonly subscriptions: Array<{ readonly boot: string; readonly seq: number } | undefined>
  readonly calls: Array<readonly [string, unknown]>
  readonly builds: () => number
  snapshot: BoardSnapshot
  unreadable: boolean
  boot: string
  on(method: string, handler: Handler): FakeHost
  emit(event: BoardEvent extends infer E ? (E extends { readonly seq: number } ? Omit<E, "seq"> : never) : never): Effect.Effect<void>
  resync: Effect.Effect<void>
  drop: Effect.Effect<void>
  reconnect: Effect.Effect<void>
  refuse: Effect.Effect<void>
  readonly hosts: SubscriptionRef.SubscriptionRef<ReadonlyArray<Host>>
}

const isNumbered = (u: unknown): u is BoardMessage & { readonly seq: number } => Predicate.hasProperty(u, "type") && Predicate.hasProperty(u, "seq")
const numbered = (message: object, seq: number): Effect.Effect<BoardMessage & { readonly seq: number }> => {
  const out = { ...message, seq }
  return isNumbered(out) ? Effect.succeed(out) : Effect.die(new Error("not a board message"))
}
const isSince = (u: unknown): u is { readonly boot: string; readonly seq: number } =>
  Predicate.hasProperty(u, "boot") && typeof u.boot === "string" && Predicate.hasProperty(u, "seq") && typeof u.seq === "number"
const isFlat = (f: unknown): f is HostClient["Service"] => typeof f === "function"
export const droppedError = new RpcClientError.RpcClientError({ reason: new Socket.SocketReadError({ cause: new Error("connection dropped") }) })

export const fakeHost = (id: string): Effect.Effect<FakeHost> =>
  Effect.gen(function* () {
    const connected = yield* Latch.make(true)
    const view = yield* SubscriptionRef.make(connecting)
    const hosts = yield* SubscriptionRef.make<ReadonlyArray<Host>>([hostEntry(id, { name: `${id}'s machine`, local: true, mode: "local", url: null })])
    const log: Array<BoardMessage & { readonly seq: number }> = []
    const handlers = new Map<string, Handler>()
    let builds = 0
    let open: Queue.Queue<BoardMessage, Unauthorized | RpcClientError.RpcClientError | Cause.Done> | undefined
    const head = () => log.at(-1)?.seq ?? fake.snapshot.seq

    const watch = (since: { readonly boot: string; readonly seq: number } | undefined) =>
      Stream.unwrap(
        Effect.gen(function* () {
          fake.subscriptions.push(since)
          const queue = yield* Queue.unbounded<BoardMessage, Unauthorized | RpcClientError.RpcClientError | Cause.Done>()
          open = queue
          yield* Queue.offer(queue, { type: "hello", host_id: fake.id, boot: fake.boot, seq: head() })
          if (since && since.boot === fake.boot && since.seq >= fake.snapshot.seq)
            yield* Queue.offerAll(
              queue,
              log.filter((e) => e.seq > since.seq),
            )
          else if (fake.unreadable) yield* Queue.fail(queue, droppedError)
          else yield* Queue.offer(queue, yield* numbered(fake.snapshot, head()))
          return Stream.fromQueue(queue)
        }),
      )

    const flat = (method: string, payload: unknown): unknown => {
      if (method === "board.watch") {
        const since = Predicate.hasProperty(payload, "since") ? payload.since : undefined
        return watch(isSince(since) ? since : undefined)
      }
      fake.calls.push([method, payload])
      return handlers.get(method)?.(payload) ?? Effect.die(new Error(`the fake host has no handler for ${method}`))
    }

    const fake: FakeHost = {
      id: HostId.make(id),
      subscriptions: [],
      calls: [],
      builds: () => builds,
      snapshot: snapshot(),
      unreadable: false,
      boot: "boot-1",
      layer: Layer.mergeAll(
        Layer.effect(
          HostClient,
          Effect.suspend(() => {
            builds++
            return isFlat(flat) ? Effect.succeed(flat) : Effect.die(new Error("not a client"))
          }),
        ),
        Layer.succeed(HostSession, { view, connected }),
      ),
      on(method, handler) {
        handlers.set(method, handler)
        return fake
      },
      emit: (event) =>
        Effect.gen(function* () {
          const message = yield* numbered(event, head() + 1)
          log.push(message)
          if (open) yield* Queue.offer(open, message)
        }),
      resync: Effect.suspend(() => (open ? Effect.andThen(Queue.offer(open, { type: "resync", seq: head() }), Queue.end(open)) : Effect.void)),
      drop: Effect.suspend(() => Effect.andThen(connected.close, open ? Queue.fail(open, droppedError) : Effect.void)),
      reconnect: Effect.asVoid(connected.open),
      refuse: Effect.suspend(() => (open ? Effect.asVoid(Queue.fail(open, new Unauthorized())) : Effect.void)),
      hosts,
    }
    const health: Health = { ok: true, host_id: fake.id, version: "0.0.0-test", protocol: PROTOCOL, capabilities: [], commit: null }
    return fake
      .on("public.health", () => Effect.succeed(health))
      .on("host.info", () => Effect.succeed(info(id)))
      .on("hub.hosts.watch", () => SubscriptionRef.changes(hosts))
  })
