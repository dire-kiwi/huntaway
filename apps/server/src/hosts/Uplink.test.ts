import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Queue, Stream } from "effect"
import { TestClock } from "effect/testing"
import { Rpc } from "effect/rpc"
import { boardScopes, HostId, LinkId } from "@huntaway/contracts"
import type { LinkHello, SessionShape, ToolOutcome, UpCall } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { HostTools } from "./HostTools.ts"
import { Uplink } from "./Uplink.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const hello = (id: string, name: string): LinkHello => ({
  host_id: HostId.make(id),
  name,
  protocol: 1,
  version: "0",
  capabilities: [],
  commit: null,
  agents: true,
  updates_from: null,
})
const hubSession = (id: string): SessionShape => ({ kind: "link", scopes: new Set([...boardScopes, "link"]), device_id: null, via_link: LinkId.make(id) })
const dialInSession: SessionShape = { kind: "link", scopes: new Set(["link"]), device_id: null, via_link: null }
const call = { profile: "personal", tool: "get_task", args: { task_id: "HUB-1" }, call_id: "c1" }
const theHub = Effect.flatMap(Uplink, (u) => Effect.flatMap(u.holders, ([hub]) => (hub === undefined ? Effect.die("no hub") : Effect.succeed(hub))))
const uplinkTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Uplink | HostTools>, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.provide(TestBoard())))

describe("Uplink", () => {
  uplinkTest("a hub that dialled the host takes its calls on its stream, and answers them", function* () {
    const [uplink, offered] = [yield* Uplink, yield* Queue.unbounded<UpCall>()]
    yield* Effect.forkChild(Stream.runForEach(uplink.offer(hello("hub", "desktop"), hubSession("hub")), (c) => Queue.offer(offered, c)))
    yield* Effect.yieldNow
    const hub = yield* theHub
    eq([hub.id, hub.name], ["hub", "desktop"])
    const pending = yield* Effect.forkChild(hub.call(call))
    const sent = yield* Queue.take(offered)
    eq([sent.call_id, sent.tool, sent.profile], ["c1", "get_task", "personal"])
    yield* uplink.answer(hubSession("other"), { id: sent.id, outcome: { _tag: "Ok", value: "wrong" } })
    yield* uplink.answer(hubSession("hub"), { id: sent.id, outcome: { _tag: "Ok", value: { key: "HUB-1" } } })
    eq(yield* Fiber.join(pending), { _tag: "Ok", value: { key: "HUB-1" } } satisfies ToolOutcome)
  })
  uplinkTest("a call waiting when the hub's connection goes may or may not have taken effect, and the next connection takes over", function* () {
    const uplink = yield* Uplink
    const first = yield* Effect.forkChild(Stream.runDrain(uplink.offer(hello("hub", "desktop"), hubSession("hub"))))
    yield* Effect.yieldNow
    const pending = yield* Effect.forkChild((yield* theHub).call(call))
    yield* Effect.yieldNow
    const second = yield* Effect.forkChild(Stream.runDrain(uplink.offer(hello("hub", "desktop"), hubSession("hub"))))
    yield* Effect.yieldNow
    const o = yield* Fiber.join(pending)
    assert.isTrue(
      o._tag === "Err" && o.message.includes("lost the link to desktop before it answered") && o.message.includes("may or may not have taken effect"),
    )
    yield* Fiber.interrupt(first)
    is((yield* uplink.holders).length, 1)
    yield* Fiber.interrupt(second)
    is((yield* uplink.holders).length, 0)
  })
  uplinkTest("a hub that went quiet is given up on after 300 seconds", function* () {
    const uplink = yield* Uplink
    yield* Effect.forkChild(Stream.runDrain(uplink.offer(hello("hub", "desktop"), hubSession("hub"))))
    yield* Effect.yieldNow
    const pending = yield* Effect.forkChild((yield* theHub).call(call))
    yield* TestClock.adjust("300 seconds")
    const o = yield* Fiber.join(pending)
    assert.isTrue(o._tag === "Err" && o.message.startsWith("desktop didn't answer in time: this get_task call may or may not have taken effect"))
  })
  uplinkTest("only the hub itself, on its own connection, takes the calls", function* () {
    const uplink = yield* Uplink
    const refused = (session: SessionShape, id = "hub") =>
      uplink.offer(hello(id, "desktop"), session).pipe(
        Stream.runDrain,
        Effect.flip,
        Effect.map((e) => e.reason),
      )
    for (const s of [dialInSession, { ...hubSession("hub"), kind: "board" as const }, hubSession("other")])
      assert.include(yield* refused(s), "only to a hub on its own connection")
    is((yield* uplink.holders).length, 0)
  })
})

describe("tools.call", () => {
  uplinkTest("a call down comes from a hub, and a call up from a host on the connection it attached on", function* () {
    const [tools, over] = [yield* HostTools, new Rpc.ServerClient(1)]
    eq(yield* tools.call({ ...call, call_id: null, up: false }, dialInSession, over), {
      _tag: "Off",
      why: "a call down a link comes from the hub on its own connection",
    })
    for (const s of [dialInSession, hubSession("hub")]) {
      const up = yield* tools.call({ ...call, up: true }, s, over)
      assert.isTrue(up._tag === "Off" && up.why !== null && up.why.includes("only from a host connected to it, on its own connection"))
    }
    const ran = yield* tools.call({ ...call, call_id: null, up: false }, hubSession("hub"), over)
    is(ran._tag === "Err" ? ran.not_found : null, true)
  })
})
