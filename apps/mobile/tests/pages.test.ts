import { describe, expect, it } from "@effect/vitest"
import { FRAME_CSP } from "@huntaway/shared"
import { Effect } from "effect"
import { runInNewContext } from "node:vm"
import { transformWithOxc } from "vite"
import {
  deliverScript,
  FRAME_ORIGIN,
  frameBase,
  frameDocument,
  frameLink,
  frameMessage,
  messageLink,
  pageHref,
  pagePath,
  publishedDoc,
  queryOf,
  targetOfBoardPath,
  targetOfPath,
} from "../src/logic/pages"

const doc = { plugin: "docs", path: "p1/d/plan/", search: "" }
const resolved = (href: string) => new URL(href, frameBase(doc)).href
const parses = (source: string) => Effect.promise(() => transformWithOxc(source, "frame.js"))

describe("where a link leads", () => {
  it("routes paths, board paths, queries, and page helpers", () => {
    expect(targetOfPath("/docs/p1/d/plan/")).toEqual({ kind: "page", ...doc })
    expect(targetOfPath("/docs/p1/d/plan/-/v/2/intro", "details=1")).toEqual({
      kind: "page",
      plugin: "docs",
      path: "p1/d/plan/-/v/2/intro",
      search: "details=1",
    })
    expect(targetOfPath("/notes")).toEqual({ kind: "page", plugin: "notes", path: "", search: "" })
    expect(targetOfPath("/t/abc")).toEqual({ kind: "task", id: "abc" })
    expect(targetOfPath("/settings/network")).toEqual({ kind: "web", path: "/settings/network" })
    expect(targetOfPath("/p/x/settings", "tab=git")).toEqual({ kind: "web", path: "/p/x/settings?tab=git" })
    expect(targetOfPath("/")).toEqual({ kind: "web", path: "/" })
    expect(targetOfBoardPath("/docs/p1/d/plan/?details=1#top")).toEqual({ kind: "page", ...doc, search: "details=1" })
    expect(targetOfBoardPath("/t/abc")).toEqual({ kind: "task", id: "abc" })
    expect([targetOfBoardPath("//example.com/docs/p1"), targetOfBoardPath("https://example.com/")]).toEqual([null, null])
    expect([queryOf(""), queryOf("details=1&q=a+b%20c&flag")]).toEqual([{}, { details: "1", q: "a b c", flag: "" }])
    expect([pagePath("p1/d/my%20plan/"), pageHref({ ...doc, search: "details=1" }), frameBase(doc)]).toEqual([
      "p1/d/my plan",
      "/docs/p1/d/plan/?details=1",
      `${FRAME_ORIGIN}/docs/p1/d/plan/`,
    ])
  })

  it("classifies frame links, message links, and published documents", () => {
    expect(frameLink(resolved("/docs/p1"))).toEqual({ kind: "page", plugin: "docs", path: "p1", search: "" })
    expect(frameLink(resolved("intro"))).toEqual({ kind: "page", plugin: "docs", path: "p1/d/plan/intro", search: "" })
    expect(frameLink(resolved("-/edit/?x=1"))).toEqual({ kind: "page", plugin: "docs", path: "p1/d/plan/-/edit/", search: "x=1" })
    expect(frameLink(resolved("https://example.com/a?b=c"))).toEqual({ kind: "external", url: "https://example.com/a?b=c" })
    expect(frameLink(resolved("mailto:a@example.com"))).toEqual({ kind: "external", url: "mailto:a@example.com" })
    expect(["file:///etc/passwd", "intent://x", "not a url"].map(frameLink)).toEqual([null, null, null])

    const board = "http://192.168.1.5:7879"
    expect(messageLink("http://127.0.0.1:7879/docs/p1/d/plan/", board)).toEqual({ kind: "page", ...doc })
    expect(messageLink("http://192.168.1.5:7879/docs/p1/d/plan/?details=1", board)).toEqual({ kind: "page", ...doc, search: "details=1" })
    expect(messageLink("/docs/p1/d/plan/", board)).toEqual({ kind: "page", ...doc })
    expect(messageLink("http://192.168.1.5:7879/t/abc", board)).toEqual({ kind: "task", id: "abc" })
    expect(messageLink("http://localhost:5173/docs/intro", board)).toEqual({ kind: "external", url: "http://localhost:5173/docs/intro" })
    expect(messageLink("https://docs.example.com/docs/p1/d/plan/", board)).toEqual({ kind: "external", url: "https://docs.example.com/docs/p1/d/plan/" })
    expect(messageLink("HTTP://192.168.1.5:7879/settings", board)).toEqual({ kind: "web", path: "/settings" })
    expect(messageLink("mailto:a@example.com", board)).toEqual({ kind: "external", url: "mailto:a@example.com" })
    expect([messageLink("http://192.168.1.5:7879@example.com/docs/p1/d/plan/", board), messageLink("javascript:alert(1)", board)]).toEqual([null, null])

    expect(publishedDoc('{"slug":"plan","version":3,"url":"http://127.0.0.1:7879/docs/p1/d/plan/"}')).toEqual({ page: doc, slug: "plan", version: 3 })
    expect(
      publishedDoc('{"url":"https://example.com/board/docs/p1/d/my%20plan/","version_url":"https://example.com/board/docs/p1/d/my%20plan/-/v/2/"}'),
    ).toEqual({
      page: { plugin: "docs", path: "p1/d/my%20plan/-/v/2/", search: "" },
      slug: "my plan",
      version: 2,
    })
    expect([publishedDoc('{"url":"https://example.com/elsewhere"}'), publishedDoc("an error")]).toEqual([null, null])
  })
})

describe("a plugin's page in its frame", () => {
  const context = { host: "h", plugin: "docs", slot: "page" as const, path: "p1/d/plan", task_id: null }
  const page = frameDocument("<h1>Plan</h1><script>ready()</script>", { vars: "--color-bg:#000", context, base: frameBase(doc), report: false })

  it("loads under CSP, injects bridge before page scripts, and escapes script args", () => {
    const policy = page.indexOf(`content="${FRAME_CSP}"`)
    expect(policy).toBeGreaterThan(0)
    expect(policy).toBeLessThan(page.indexOf("<script>"))
    expect(page.indexOf("window.huntaway")).toBeLessThan(page.indexOf("<h1>Plan</h1>"))
    expect(page.indexOf("__huntawayLinks&&")).toBeGreaterThan(page.indexOf("ready()"))
    expect(page).toContain(":root{--color-bg:#000}")
    const sly = frameDocument("", { vars: "", context: { ...context, path: "</script><script>alert(1)</script>" }, base: "", report: true })
    expect(sly).not.toContain("</script><script>alert(1)")
    expect(sly).toContain("overflow:hidden}")
    expect(deliverScript({ iaPluginEvent: { topic: "</script>" }, host: "h" })).not.toContain("</script>")
  })

  it.effect("carries scripts that parse", () =>
    Effect.gen(function* () {
      const scripts = [...page.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1] ?? "")
      expect(scripts).toHaveLength(3)
      yield* Effect.forEach([scripts[0] ?? "", scripts[2] ?? "", deliverScript({ iaPluginReply: { id: 1, ok: true, value: "</script>" } })], parses, {
        concurrency: 1,
      })
    }),
  )

  it.effect("asks which hosts the plugin runs on, calls it on one, and hears every host's events if asked", () =>
    Effect.gen(function* () {
      const frame: Record<string, unknown> = { addEventListener: () => undefined, URL, Blob, setTimeout, parent: null }
      frame.window = frame
      const run = (code: string): unknown => runInNewContext(code, frame)
      const settled = (code: string) =>
        Effect.promise(() => Promise.resolve(run(`(${code}).then(function (v) { return v }, function (e) { return e.message })`)))
      run(`var sent = []; var ReactNativeWebView = { postMessage: function (text) { sent.push(JSON.parse(text)) } }`)
      run(page.match(/<script>([\s\S]*?)<\/script>/)?.[1] ?? "")
      const last = () => run("sent[sent.length - 1]")

      run(`var hosts = huntaway.hosts()`)
      expect(last()).toEqual({ iaPlugin: { kind: "hosts", id: 1 } })
      run(`__huntawayDeliver({ iaPluginReply: { id: 1, ok: true, value: [{ id: "h" }, { id: "laptop" }] } })`)
      expect(yield* settled("hosts")).toEqual([{ id: "h" }, { id: "laptop" }])

      run(`var there = huntaway.call("doc.list", { profile: "p2" }, { host: "laptop" })`)
      expect(last()).toEqual({ iaPlugin: { kind: "call", id: 2, method: "doc.list", payload: { profile: "p2" }, host: "laptop" } })
      run(`__huntawayDeliver({ iaPluginReply: { id: 2, ok: false, error: "no profile p2" } })`)
      expect(yield* settled("there")).toBe("no profile p2")
      run(`huntaway.call("doc.list", null, { host: "h" })`)
      expect(last()).toEqual({ iaPlugin: { kind: "call", id: 3, method: "doc.list", payload: null } })

      run(`
        var own = [], every = [], told = [];
        huntaway.onEvent(function (e) { own.push(e) });
        huntaway.onEvent(function (e, h) { every.push([e, h]) }, { everyHost: true });
        huntaway.onHosts(function (l) { told.push(l) });
        __huntawayDeliver({ iaPluginEvent: { topic: "documents" }, host: "laptop" });
        __huntawayDeliver({ iaPluginEvent: { topic: "comments" }, host: "h" });
        __huntawayDeliver({ iaPluginHosts: [{ id: "h" }] });
      `)
      expect(run("own")).toEqual([{ topic: "comments" }])
      expect(run("every")).toEqual([
        [{ topic: "documents" }, "laptop"],
        [{ topic: "comments" }, "h"],
      ])
      expect(run("told")).toEqual([[{ id: "h" }]])
    }),
  )

  it("takes the bridge's messages for what they are, and nothing else", () => {
    expect(frameMessage({ iaPlugin: { kind: "call", id: 3, method: "doc.labels", payload: { a: 1 } } })).toEqual({
      kind: "call",
      id: 3,
      method: "doc.labels",
      payload: { a: 1 },
    })
    expect(frameMessage({ iaPlugin: { kind: "call", id: 4, method: "doc.list", payload: null, host: "laptop" } })).toEqual({
      kind: "call",
      id: 4,
      method: "doc.list",
      payload: null,
      host: "laptop",
    })
    expect(frameMessage({ iaPlugin: { kind: "hosts", id: 5 } })).toEqual({ kind: "hosts", id: 5 })
    expect(frameMessage({ iaPlugin: { kind: "navigate", path: "/docs/p1" } })).toEqual({ kind: "navigate", path: "/docs/p1" })
    expect(frameMessage({ iaPlugin: { kind: "openTask", id: "t1" } })).toEqual({ kind: "openTask", id: "t1" })
    expect(frameMessage({ iaPlugin: { kind: "height", height: 99_999 } })).toEqual({ kind: "height", height: 4000 })
    expect(frameMessage({ iaPlugin: { kind: "scroll", y: 240 } })).toEqual({ kind: "scroll", y: 240 })
    expect(frameMessage({ iaOpen: "https://example.com/" })).toEqual({ kind: "open", url: "https://example.com/" })
    for (const bad of [
      { iaPlugin: { kind: "call", id: "3", method: "x" } },
      { iaPlugin: { kind: "hosts" } },
      { iaPlugin: { kind: "navigate", path: "//example.com/x" } },
      { iaPlugin: { kind: "navigate", path: "https://example.com" } },
      { iaPlugin: { kind: "scroll", y: "240" } },
      { iaScroll: 12 },
      "text",
      null,
    ])
      expect(frameMessage(bad)).toBeNull()
  })
})
