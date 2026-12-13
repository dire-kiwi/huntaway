import { assert, describe, it } from "@effect/vitest"
import { DeviceId, LinkId } from "@huntaway/contracts"
import type { Scope, SessionShape } from "@huntaway/contracts"
import { assertedFor } from "./Relay.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const session = (kind: SessionShape["kind"], scopes: ReadonlyArray<Scope>, device: string | null = null): SessionShape => ({
  kind,
  scopes: new Set(scopes),
  device_id: device === null ? null : DeviceId.make(device),
  via_link: kind === "link" ? LinkId.make("hub") : null,
})

describe("assertedFor", () => {
  it("a device stays itself whatever its `as` says: not the board, not another phone", () => {
    const phone = session("device", ["read", "operate"], "phone")
    eq(assertedFor(phone, { kind: "board", scopes: ["read", "operate", "admin"], device_id: null }, 1), {
      kind: "device",
      scopes: ["read", "operate"],
      device_id: DeviceId.make("phone"),
      exp: 1,
    })
    eq(assertedFor(phone, { kind: "device", scopes: ["read"], device_id: DeviceId.make("other") }, 1), {
      kind: "device",
      scopes: ["read"],
      device_id: DeviceId.make("phone"),
      exp: 1,
    })
  })
  it("a link's own connection relays for its client, with no more than its own scopes and never `link`", () => {
    const link = session("link", ["link", "read", "operate", "admin"])
    eq(assertedFor(link, { kind: "device", scopes: ["read", "operate", "terminal"], device_id: DeviceId.make("p") }, 1), {
      kind: "device",
      scopes: ["read", "operate"],
      device_id: DeviceId.make("p"),
      exp: 1,
    })
    assert.strictEqual(assertedFor(link, { kind: "board", scopes: ["link", "read"], device_id: null }, 1).scopes.includes("link"), false)
  })
  it("with no `as`, the asker's own session", () => {
    eq(assertedFor(session("board", ["read", "admin"]), undefined, 1), { kind: "board", scopes: ["read", "admin"], device_id: null, exp: 1 })
  })
})
