import { describe, expect, it } from "@effect/vitest"
import { HostId } from "@huntaway/contracts"
import {
  addFound,
  BOARD_PORT,
  candidates,
  foundBoard,
  insecure,
  isPrivateLan,
  neighbours,
  parseBoardLink,
  parsePort,
  pinOf,
  rpcUrl,
} from "../src/logic/connect"

describe("board links", () => {
  it("parses links, bare addresses, IPv6, and rejects invalid addresses", () => {
    expect(parseBoardLink("http://my-box:7878/?token=abc%2Fdef")).toEqual({ url: "http://my-box:7878", token: "abc/def" })
    expect(parseBoardLink("  192.168.1.5:7878 ")).toEqual({ url: "http://192.168.1.5:7878", token: "" })
    expect(parseBoardLink("https://Board.example.ts.net/")).toEqual({ url: "https://board.example.ts.net", token: "" })
    expect(parseBoardLink("http://[::1]:7879/board#x")).toEqual({ url: "http://[::1]:7879", token: "" })
    expect(parseBoardLink("")).toEqual({ error: "Give the board's address." })
    expect(parseBoardLink("ftp://box")).toEqual({ error: "A board's address starts with http:// or https://." })
    expect(parseBoardLink("http://")).toEqual({ error: "That address has no host." })
    expect(parseBoardLink("http://box:99999")).toEqual({ error: "That isn't an address." })
    expect(parseBoardLink("two words")).toEqual({ error: "That isn't an address." })
  })

  it("derives websocket RPC URLs and detects insecure HTTP", () => {
    expect([rpcUrl("http://box:7878"), rpcUrl("https://box")]).toEqual(["ws://box:7878/api/rpc", "wss://box/api/rpc"])
    expect(["http://box:7878", "https://box", "http://127.0.0.1:7878", "http://10.0.2.2:7878"].map(insecure)).toEqual([true, false, false, false])
  })
})

describe("LAN discovery", () => {
  it("asks private /24 neighbours nearest first and skips non-LAN addresses", () => {
    const n = neighbours("192.168.1.20")
    expect(n).toHaveLength(253)
    expect(n.slice(0, 3)).toEqual(["192.168.1.19", "192.168.1.21", "192.168.1.18"])
    for (const skip of ["192.168.1.20", "192.168.1.0", "192.168.1.255"]) expect(n).not.toContain(skip)
    for (const ip of ["100.101.102.103", "8.8.8.8", "0.0.0.0", "192.168.1", "fe80::1"]) expect(neighbours(ip)).toEqual([])
    expect(["10.0.0.5", "172.16.3.4", "172.31.0.1", "192.168.0.9"].map(isPrivateLan)).toEqual([true, true, true, true])
    expect(["172.32.0.1", "172.15.0.1", "192.169.0.1", "100.64.0.1"].map(isPrivateLan)).toEqual([false, false, false, false])
  })

  it("builds deduplicated candidate URLs, parses ports/PINs, and deduplicates found boards", () => {
    const urls = candidates("10.0.2.15", ["10.0.2.2", "127.0.0.1"], BOARD_PORT)
    expect(urls.slice(0, 2)).toEqual(["http://10.0.2.2:7879", "http://127.0.0.1:7879"])
    expect(urls.filter((u) => u === "http://10.0.2.2:7879")).toHaveLength(1)
    expect(candidates(null, ["127.0.0.1"], 8080)).toEqual(["http://127.0.0.1:8080"])
    expect([" 7879 ", "0", "70000", "x"].map(parsePort)).toEqual([7879, null, null, null])
    expect(["123 456", "123-456", "12345", "abcdef", "1234567"].map(pinOf)).toEqual(["123456", "123456", null, null, null])
    const health = { ok: true as const, host_id: HostId.make("h1"), version: "1", protocol: 1, capabilities: ["device_pairing"], commit: null }
    expect(foundBoard("http://10.0.0.2:7879", { ...health, name: "studio" })).toEqual({
      url: "http://10.0.0.2:7879",
      name: "studio",
      hostId: "h1",
      pairs: true,
    })
    expect(foundBoard("http://10.0.0.2:7879", { ...health, capabilities: [] })).toMatchObject({ name: "10.0.0.2:7879", pairs: false })
    const a = foundBoard("http://10.0.0.2:7879", health)
    expect(addFound(addFound([], a), foundBoard("http://127.0.0.1:7879", health))).toEqual([a])
  })
})
