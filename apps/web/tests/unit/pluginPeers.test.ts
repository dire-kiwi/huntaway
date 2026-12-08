import { assert, describe, it } from "@effect/vitest"
import { pluginPeers } from "@huntaway/client"

// HE-139: the hosts a plugin's frame may call the plugin on (`huntaway.hosts()`), so the docs plugin's page can list the
// documents of every host the board shows.

const host = (id: string, connected = true) => ({ id, name: `${id} host`, connected })
const profile = (id: string, name: string, host_id: string) => ({ id, name, host_id })
const board = {
  hosts: [host("hub"), host("laptop"), host("vm"), host("old", false)],
  profiles: [profile("p1", "personal", "hub"), profile("p2", "personal", "laptop"), profile("w1", "work", "laptop"), profile("p3", "personal", "old")],
}

describe("a plugin's peers", () => {
  it("are the frame's host first, then the connected hosts the plugin runs on, with their profiles", () => {
    const peers = pluginPeers(board, "hub", (h) => h !== "vm")
    assert.deepStrictEqual(peers, [
      { id: "hub", name: "hub host", self: true, profiles: [{ id: "p1", name: "personal" }] },
      {
        id: "laptop",
        name: "laptop host",
        self: false,
        profiles: [
          { id: "p2", name: "personal" },
          { id: "w1", name: "work" },
        ],
      },
    ])
  })

  it("start with the frame's own host, wherever the board lists it, whether or not its plugin list is read yet", () => {
    const peers = pluginPeers(board, "laptop", (h) => h === "hub")
    assert.deepStrictEqual(
      peers.map((p) => [p.id, p.self]),
      [
        ["laptop", true],
        ["hub", false],
      ],
    )
  })

  it("leave out hosts that are offline", () => {
    assert.deepStrictEqual(
      pluginPeers(board, "hub", () => true).map((p) => p.id),
      ["hub", "laptop", "vm"],
    )
  })
})
