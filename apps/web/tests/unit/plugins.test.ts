import { assert, describe, it } from "@effect/vitest"
import { pluginHost, pluginPeers } from "@huntaway/client"
import { toJson } from "../../src/components/ui/json"

const location = { pathname: "/", search: "", hash: "", origin: "http://localhost" }
Object.assign(globalThis, { window: { addEventListener() {}, location, history: { pushState() {}, replaceState() {} } } })
const { boardDocLink, publishedDocPath } = await import("../../src/components/task/thread/docLinks")
const { cameFrom, href, parse, stateFrom } = await import("../../src/router")

const host = (id: string, connected = true) => ({ id, name: `${id} host`, connected })
const profile = (id: string, host_id: string, name = id) => ({ id, name, host_id })
const hostBoard = (loaded: boolean, ...profiles: ReadonlyArray<{ id: string; host_id: string }>) => ({ loaded, localHostId: "hub", profiles })

describe("a plugin page's host", () => {
  it("is the host of the profile the path starts with", () => {
    const b = hostBoard(true, profile("p-hub", "hub"), profile("p-laptop", "laptop"))
    assert.deepStrictEqual([pluginHost(b, "p-laptop/d/plan"), pluginHost(b, "p-hub/d/plan")], ["laptop", "hub"])
  })

  it("is the page's own host where two hosts have that profile", () => {
    assert.strictEqual(pluginHost(hostBoard(true, profile("p", "laptop"), profile("p", "hub")), "p/d/plan"), "hub")
  })

  it("is the page's own host for a path that names no profile, once the board is loaded", () => {
    const b = hostBoard(true, profile("p", "laptop"))
    assert.deepStrictEqual([pluginHost(b, ""), pluginHost(b, "other/d/plan")], ["hub", "hub"])
  })

  it("waits while a host that has the profile may not have sent its board yet", () => {
    assert.strictEqual(pluginHost(hostBoard(false, profile("p", "hub")), "q/d/plan"), null)
    assert.strictEqual(pluginHost(hostBoard(false, profile("q", "laptop")), "q/d/plan"), "laptop")
    assert.strictEqual(pluginHost(hostBoard(false), ""), "hub")
  })
})

describe("a plugin's peers", () => {
  const board = {
    hosts: [host("hub"), host("laptop"), host("vm"), host("old", false)],
    profiles: [profile("p1", "hub", "personal"), profile("p2", "laptop", "personal"), profile("w1", "laptop", "work"), profile("p3", "old", "personal")],
  }

  it("are the frame's host first, then the connected hosts the plugin runs on, with their profiles", () => {
    assert.deepStrictEqual(
      pluginPeers(board, "hub", (h) => h !== "vm"),
      [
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
      ],
    )
  })

  it("start with the frame's own host, wherever the board lists it, whether or not its plugin list is read yet", () => {
    assert.deepStrictEqual(
      pluginPeers(board, "laptop", (h) => h === "hub").map((p) => [p.id, p.self]),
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

describe("a plugin's page", () => {
  it("is any first segment that could be a plugin's id, with the rest as its path", () => {
    assert.deepStrictEqual(parse("/notes"), { name: "plugin", plugin: "notes", path: "" })
    assert.deepStrictEqual(parse("/notes/p1/d/a%20b/"), { name: "plugin", plugin: "notes", path: "p1/d/a b" })
    assert.strictEqual(href({ name: "plugin", plugin: "notes", path: "p1/d/a b" }), "/notes/p1/d/a%20b")
    assert.deepStrictEqual(parse("/docs/p1"), { name: "plugin", plugin: "docs", path: "p1" })
  })

  it("isn't one of the board's own pages, nor what can't be a plugin's id", () => {
    assert.strictEqual(parse("/settings/plugins").name, "settings")
    assert.strictEqual(parse("/t/abc").name, "task")
    assert.deepStrictEqual([parse("/Notes"), parse("/1notes")], [{ name: "home" }, { name: "home" }])
  })
})

describe("where a plugin's page was opened from", () => {
  it("is the page before it, kept while moving between the plugin's own pages", () => {
    assert.strictEqual(cameFrom("/docs/p1/d/plan", "/p/x?task=t1", null, false), "/p/x?task=t1")
    assert.strictEqual(cameFrom("/docs/p1/d/plan/-/v/2", "/docs/p1/d/plan", "/t/t1", false), "/t/t1")
    assert.strictEqual(cameFrom("/docs/p1", "/docs/p1/d/plan?modal=t2", "/t/t1", false), "/t/t1")
    assert.strictEqual(cameFrom("/docs/p1", "/notes/p1", "/settings", false), "/notes/p1")
  })

  it("is kept by a redirect, and is nothing off the plugin's pages", () => {
    assert.strictEqual(cameFrom("/docs/p1/d/plan/", "/docs/p1/d/old", "/guide", true), "/guide")
    assert.strictEqual(cameFrom("/docs/p1", "/t/t1", null, true), null)
    assert.strictEqual(cameFrom("/p/x", "/docs/p1", "/t/t1", false), null)
    assert.strictEqual(cameFrom("/settings/plugins", "/docs/p1", "/t/t1", false), null)
  })

  it("is read from a history entry's state", () => {
    assert.deepStrictEqual([stateFrom({ from: "/t/t1" }), stateFrom(null), stateFrom({ from: 1 })], ["/t/t1", null, null])
  })
})

describe("links to the board's documents", () => {
  it("a published document links to the board's own page, not the host's address", () => {
    assert.deepStrictEqual(
      publishedDocPath(
        toJson({
          slug: "the-plan",
          version: 3,
          url: "http://127.0.0.1:7878/docs/p1/d/the-plan/",
          version_url: "http://127.0.0.1:7878/docs/p1/d/the-plan/-/v/3/",
        }),
      ),
      { path: "/docs/p1/d/the-plan/-/v/3/", slug: "the-plan", version: 3 },
    )
    assert.deepStrictEqual(publishedDocPath(toJson({ slug: "the-plan", version: 3, url: "http://127.0.0.1:7878/docs/p1/d/the-plan/" })), {
      path: "/docs/p1/d/the-plan/",
      slug: "the-plan",
      version: 3,
    })
    for (const prefix of ["/board", "/docs", "/a/docs/b"]) {
      const url = `https://example.com${prefix}/docs/p1/d/the-plan/`
      assert.deepStrictEqual(publishedDocPath(toJson({ slug: "the-plan", version: 2, url, version_url: `${url}-/v/2/` })), {
        path: "/docs/p1/d/the-plan/-/v/2/",
        slug: "the-plan",
        version: 2,
      })
    }
    for (const raw of [toJson({ url: "https://docs.example.com/d/plan/" }), "no document", "null"]) assert.isNull(publishedDocPath(raw))
  })

  it("a message's link to a document is the board's when it's at the board's address or the host's own", () => {
    location.origin = "https://board.example.com"
    const path = "/docs/p1/d/word-round-trip/"
    for (const link of [`http://127.0.0.1:7878${path}`, `https://board.example.com${path}`, `http://localhost:7878${path}`, path]) {
      const found = boardDocLink(link)
      assert.deepStrictEqual([found?.slug, found?.path], ["word-round-trip", path])
    }
    assert.deepStrictEqual(boardDocLink(`http://127.0.0.1:7878${path}-/v/3/p2#h`), { path: `${path}-/v/3/p2#h`, slug: "word-round-trip", version: 3 })
    for (const link of [undefined, "", "https://docs.example.com/docs/p1/d/x/", "http://127.0.0.1:7878/docs/p1", "http://127.0.0.1:7878/t/abc", "mailto:a@b.c"])
      assert.isNull(boardDocLink(link), String(link))
  })

  it("opens as the docs plugin's page", () => {
    assert.deepStrictEqual(parse("/docs/p1/d/the-plan/-/v/3/"), { name: "plugin", plugin: "docs", path: "p1/d/the-plan/-/v/3" })
  })
})
