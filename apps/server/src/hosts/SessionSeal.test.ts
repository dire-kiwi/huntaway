import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import * as NodeWS from "@effect/platform-node/NodeWS"
import { assert, describe, it } from "@effect/vitest"
import { Clock, Effect, Exit, Fiber, Layer, Redacted, Schema } from "effect"
import type { Scope } from "effect"
import { Headers, HttpRouter, HttpServer } from "effect/http"
import { Rpc, RpcClient, RpcGroup, RpcMiddleware, RpcSerialization, RpcServer } from "effect/rpc"
import { Socket } from "effect/socket"
import { Auth, LINK_HEADER, RequiredScope, Session, SESSION_HEADER } from "@huntaway/contracts"
import type { AssertedSession } from "@huntaway/contracts"
import { TestPlatform } from "@huntaway/testing"
import { Identity } from "../platform/Identity.ts"
import { AuthLive } from "../rpc/AuthLive.ts"
import { DeviceRepo } from "./DeviceRepo.ts"
import { Devices } from "./Devices.ts"
import { SessionSeal } from "./SessionSeal.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const WhoAmI = Schema.Struct({ kind: Schema.String, scopes: Schema.Array(Schema.String), via_link: Schema.NullOr(Schema.String) })
const whoAmI = Effect.map(Session, (s) => ({ kind: s.kind, scopes: [...s.scopes].toSorted(), via_link: s.via_link }))

class Checks extends RpcGroup.make(
  Rpc.make("check.read", { success: WhoAmI }).annotate(RequiredScope, "read"),
  Rpc.make("check.admin", { success: WhoAmI }).annotate(RequiredScope, "admin"),
  Rpc.make("check.link", { success: WhoAmI }).annotate(RequiredScope, "link"),
  Rpc.make("check.wait", { success: WhoAmI }).annotate(RequiredScope, "read"),
).middleware(Auth) {}

const handlers = Checks.toLayer({
  "check.read": () => whoAmI,
  "check.admin": () => whoAmI,
  "check.link": () => whoAmI,
  "check.wait": () => Effect.andThen(whoAmI, Effect.never),
})
const server = HttpRouter.serve(
  RpcServer.layerHttp({ group: Checks, path: "/api/rpc", protocol: "websocket" }).pipe(
    Layer.provide(handlers),
    Layer.provide(RpcSerialization.layerNdjson),
    Layer.provide(AuthLive),
  ),
  { disableListenLog: true, disableLogger: true },
).pipe(
  Layer.provideMerge(NodeHttpServer.layerTest),
  Layer.provideMerge(Layer.mergeAll(SessionSeal.layer, Devices.layer.pipe(Layer.provideMerge(DeviceRepo.layer)))),
  Layer.provideMerge(TestPlatform()),
)

const connect = (upgrade: Record<string, string>, request: Record<string, string> = {}) =>
  Effect.gen(function* () {
    const address = (yield* HttpServer.HttpServer).address
    const url = `ws://127.0.0.1:${address._tag === "UnixPathAddress" ? 0 : address.port}/api/rpc`
    const sock = RpcClient.layerProtocolSocket().pipe(
      Layer.provide(Socket.layerWebSocket(url, { headers: upgrade })),
      Layer.provide(NodeWS.layerWebSocketConstructor),
      Layer.provide(RpcSerialization.layerNdjson),
    )
    const auth = RpcMiddleware.layerClient(Auth, ({ next, request: r }) => next({ ...r, headers: Headers.setAll(r.headers, request) }))
    return yield* RpcClient.make(Checks).pipe(Effect.provideContext(yield* Layer.build(Layer.mergeAll(sock, auth))))
  })

const HUB = "a".repeat(64)
const asserted = (overrides: Partial<AssertedSession> = {}) =>
  Effect.map(Clock.currentTimeMillis, (now): AssertedSession => ({
    kind: "board",
    scopes: ["read", "operate"],
    device_id: null,
    exp: now + 60_000,
    ...overrides,
  }))
const sealed = (session: AssertedSession, key?: Redacted.Redacted) =>
  Effect.gen(function* () {
    return { [LINK_HEADER]: HUB, [SESSION_HEADER]: yield* (yield* SessionSeal).seal(key ?? (yield* Identity).token, session) }
  })
const failure = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) =>
  Effect.map(Effect.exit(eff), (exit) => (Exit.isFailure(exit) ? Exit.findErrorOption(exit).pipe((e) => (e._tag === "Some" ? e.value._tag : "defect")) : "ok"))
const refused = (upgrade: Record<string, string>) => Effect.flatMap(connect(upgrade), (c) => failure(c["check.read"]()))
const sealTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Layer.Success<typeof server> | Scope.Scope>, A, never>) =>
  it.live(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(server)))

describe("a relayed socket's session (7.0)", () => {
  sealTest("the upgrade's headers reach Auth on every request of the socket, and the hub token on each is ignored", function* () {
    const client = yield* connect(yield* sealed(yield* asserted()), { authorization: "Bearer the-hub-token" })
    const want = { kind: "board", scopes: ["operate", "read"], via_link: HUB }
    for (let i = 0; i < 3; i++) eq(yield* client["check.read"](), want)
    eq([yield* failure(client["check.admin"]()), yield* client["check.read"]()], ["Forbidden", want])
  })
  sealTest("a header of the same name in a request spoils the seal instead of replacing it", function* () {
    const forged = yield* sealed(yield* asserted({ scopes: ["read", "operate", "admin", "link"], kind: "link" }), Redacted.make("not the key"))
    const honest = yield* sealed(yield* asserted())
    const [client, echo] = [yield* connect(honest, forged), yield* connect(honest, honest)]
    eq(
      [yield* failure(client["check.read"]()), yield* failure(client["check.admin"]()), yield* failure(echo["check.read"]())],
      ["Unauthorized", "Unauthorized", "Unauthorized"],
    )
  })
  sealTest("a socket the board's own client opened takes no seal from its requests", function* () {
    const forged = yield* sealed(yield* asserted({ scopes: ["read", "admin"] }), Redacted.make("not the key"))
    const client = yield* connect({}, forged)
    const withToken = yield* connect({}, { ...forged, authorization: `Bearer ${Redacted.value((yield* Identity).token)}` })
    eq([yield* failure(client["check.read"]()), yield* failure(withToken["check.read"]())], ["Unauthorized", "Unauthorized"])
  })
  sealTest("a seal under another key, an expired one, a bad link id or a broken value is refused", function* () {
    const good = yield* sealed(yield* asserted())
    const [payload = "", tag = ""] = (good[SESSION_HEADER] ?? "").split(".")
    const cases = [
      yield* sealed(yield* asserted(), Redacted.make("the hub token")),
      yield* sealed(yield* asserted({ exp: (yield* Clock.currentTimeMillis) - 1 })),
      { ...good, [LINK_HEADER]: "x y" },
      { [SESSION_HEADER]: good[SESSION_HEADER] ?? "" },
      { [LINK_HEADER]: HUB },
      { ...good, [SESSION_HEADER]: `${payload}x.${tag}` },
      { ...good, [SESSION_HEADER]: `${payload}.${tag.slice(1)}A` },
    ]
    for (const headers of cases) is(yield* refused(headers), "Unauthorized")
  })
  sealTest("a session never gets more than its kind may have: link only for a hub's own connection", function* () {
    const board = yield* connect(yield* sealed(yield* asserted({ scopes: ["read", "admin", "link"] })))
    const device = yield* connect(yield* sealed(yield* asserted({ kind: "device", scopes: ["read", "operate", "admin"] })))
    const link = yield* connect(yield* sealed(yield* asserted({ kind: "link", scopes: ["link", "read"] })))
    eq((yield* board["check.admin"]()).scopes, ["admin", "read"])
    eq([yield* failure(board["check.link"]()), yield* failure(device["check.admin"]())], ["Forbidden", "Forbidden"])
    eq(yield* link["check.link"](), { kind: "link", scopes: ["link", "read"], via_link: HUB })
  })
  sealTest("a paired device's token (HE-91): read and operate only, refused once it is unpaired, and its open calls end", function* () {
    const devices = yield* Devices
    const paired = yield* devices.pair((yield* devices.startPairing).pin, "Pixel")
    const phone = yield* connect({}, { authorization: `Bearer ${paired.token}` })
    eq(yield* phone["check.read"](), { kind: "device", scopes: ["operate", "read"], via_link: null })
    eq([yield* failure(phone["check.admin"]()), yield* failure(phone["check.link"]())], ["Forbidden", "Forbidden"])
    const open = yield* Effect.forkChild(failure(phone["check.wait"]()))
    yield* devices.revoke(paired.device.id)
    eq([yield* Fiber.join(open), yield* failure(phone["check.read"]())], ["Unauthorized", "Unauthorized"])
  })
})
