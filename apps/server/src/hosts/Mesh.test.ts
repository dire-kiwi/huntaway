import { assert, describe, it } from "@effect/vitest"
import { HostId, LinkId } from "@huntaway/contracts"
import type { Host } from "@huntaway/contracts"
import { MAX_HOPS, meshEntries } from "./Mesh.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const meta = { local: false, connected: true, mode: "outbound" as const, agents: true, url: null, version: "1.0.0", protocol: 1 }
const extra = { capabilities: [] as ReadonlyArray<string>, commit: null, updates_from: null, last_seen: null, last_message_at: null, uplink: false }
const host = (id: string, more: Partial<Host> = {}): Host => ({ ...meta, ...extra, id: HostId.make(id), name: id.toUpperCase(), ...more })
const ids = (hosts: ReadonlyArray<Host>): ReadonlyArray<ReadonlyArray<unknown>> => hosts.map((h) => [String(h.id), h.through ?? null, h.route?.map(String)])

describe("the mesh's directory", () => {
  it("takes the hosts a neighbour reaches, through it, and leaves out itself, its own links and the neighbour", () => {
    const got = meshEntries(
      "me",
      new Set(["b"]),
      [[LinkId.make("b"), [host("b", { local: true }), host("me", { mode: "reverse" }), host("c"), host("x")]]],
      new Map([["b", "Bee"]]),
    )
    eq(ids(got), [
      ["c", "b", ["b"]],
      ["x", "b", ["b"]],
    ])
    eq([got[0]?.mode, got[0]?.status, got[0]?.status_reason, got[0]?.uplink], ["mesh", "connected", "through Bee", false])
  })
  it("leaves out a host this one links itself, one that is away, and a route that comes back through this host", () => {
    const peers = [host("c"), host("d", { connected: false }), host("e", { mode: "mesh", through: HostId.make("me"), route: [HostId.make("me")] })]
    eq(ids(meshEntries("me", new Set(["b", "c"]), [[LinkId.make("b"), peers]])), [])
  })
  it("takes the shorter of two routes to a host, and none longer than the limit", () => {
    const far = Array.from({ length: MAX_HOPS }, (_, i) => HostId.make(`h${i}`))
    const b = [host("d", { mode: "mesh", through: HostId.make("x"), route: [HostId.make("x"), HostId.make("y")] }), host("z", { mode: "mesh", route: far })]
    const c = [host("d", { mode: "mesh", through: HostId.make("y"), route: [HostId.make("y")] })]
    eq(
      ids(
        meshEntries("me", new Set(["b", "c"]), [
          [LinkId.make("b"), b],
          [LinkId.make("c"), c],
        ]),
      ),
      [["d", "c", ["c", "y"]]],
    )
  })
})
