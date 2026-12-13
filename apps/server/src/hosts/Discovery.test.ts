import { assert, describe, it } from "@effect/vitest"
import { HostId, LinkId, Timestamp } from "@huntaway/contracts"
import type { Host } from "@huntaway/contracts"
import { markDiscovered, meshCandidates } from "./Discovery.ts"
import type { Found } from "./discovery/dns.ts"
import type { LinkRow } from "./LinkRepo.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const linkBase = {
  mode: "outbound" as const,
  token: "tok",
  ssh: null,
  uplink: false,
  mesh: true,
  last_seen: null,
  created_at: Timestamp.make("2026-11-12T00:00:00.000Z"),
}
const link = (id: string, url: string | null): LinkRow => ({ ...linkBase, id: LinkId.make(id), name: id, url })
const found = (hostId: string | null, url: string, via: Found["via"] = "lan"): Found => ({
  host_id: hostId === null ? null : HostId.make(hostId),
  name: hostId ?? "old",
  url,
  via,
  version: null,
  protocol: 1,
  capabilities: null,
})
const meta = { connected: true, agents: true, version: "1.0.0", protocol: 1, capabilities: [] as ReadonlyArray<string> }
const nulls = { commit: null, updates_from: null, last_seen: null, last_message_at: null, uplink: false }
const host = (id: string, url: string | null, local = false): Host => ({
  ...meta,
  ...nulls,
  id: HostId.make(id),
  name: id,
  local,
  mode: local ? "local" : "outbound",
  url,
})

describe("discovery on a hub", () => {
  it("leaves out this host and marks linked ones, by id or by URL", () => {
    const items = [
      found("me", "http://10.0.0.1:7878"),
      found("linked-id", "http://10.0.0.2:7878"),
      found(null, "http://10.0.0.9:7878", "tailscale"),
      found("new-id", "http://10.0.0.3:7878"),
    ]
    const got = markDiscovered("me", [link("linked-id", "http://10.0.0.9:7878/")], items)
    eq(
      got.map((h) => `${h.host_id === null ? "null" : String(h.host_id)}:${h.linked}`),
      ["linked-id:true", "null:true", "new-id:false"],
    )
  })
  it("the hosts a linked host links are candidates once each, if linked by URL and not here already", () => {
    const fromB = [
      host("B", null, true),
      host("C", "http://10.0.0.5:7879/"),
      host("C", "http://10.0.0.5:7879"),
      host("S", "ssh://box"),
      host("me", "http://10.0.0.1:7879"),
      host("linked-id", "http://10.0.0.6:7879"),
      host("D", null),
    ]
    const fromQ = [host("C", "http://10.0.0.7:7879"), host("E", "https://e.example.com")]
    const got = meshCandidates("me", new Set(["linked-id"]), [
      { through: "b", hosts: fromB },
      { through: "q", hosts: fromQ },
    ])
    eq(
      got.map((c) => `${c.through}|${c.host.id}|${c.url}`),
      ["b|C|http://10.0.0.5:7879", "q|E|https://e.example.com"],
    )
  })
})
