import { createServer, type Server } from "node:net"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, type Scope } from "effect"
import { systemChrome } from "@huntaway/testing"
import { pageOf, str } from "./cdp.ts"
import { startChrome } from "./chrome.ts"
import { click, evaluate, history, navigate, pageInfo, preparePage, press, screenshot, scroll, snapshot, type } from "./page.ts"
import { parseRef } from "./snapshot.ts"

const FORM_HTML = `<!doctype html><title>Form</title><h1>Sign up</h1><label>Name <input id="name" value="old"></label><button onclick="document.title = 'Hello ' + document.getElementById('name').value">Greet</button><a href="second.html">Next page</a><div style="height: 3000px"></div><p id="end">The end</p>`

const pageTest = (
  name: string,
  f: (page: ReturnType<typeof pageOf>, form: string) => Generator<Effect.Effect<unknown, object | string | void, Scope.Scope>, void, never>,
  timeout?: number,
) =>
  it.live(
    name,
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const fs = yield* FileSystem.FileSystem
          const dir = yield* fs.makeTempDirectoryScoped()
          yield* fs.writeFileString(`${dir}/form.html`, FORM_HTML)
          yield* fs.writeFileString(`${dir}/second.html`, "<title>Second</title><p>second page</p>")
          yield* fs.makeDirectory(`${dir}/profile`)
          const chrome = yield* startChrome({ executable: systemChrome ?? "", profileDir: `${dir}/profile`, sandbox: false, proxy: null })
          const { targetId } = yield* chrome.cdp.send("Target.createTarget", { url: "about:blank" })
          const page = pageOf(chrome.cdp, str(yield* chrome.cdp.send("Target.attachToTarget", { targetId, flatten: true }), "sessionId"))
          yield* preparePage(page)
          return yield* Effect.gen(() => f(page, `file://${dir}/form.html`))
        }),
      ).pipe(Effect.provide(NodeServices.layer)),
    timeout,
  )

const refOf = (outline: string, text: string) => {
  const line = outline.split("\n").find((l) => l.includes(text)) ?? assert.fail(`no ${text} in:\n${outline}`)
  return /\[ref=(e\d+)\]/u.exec(line)?.[1] ?? assert.fail(`no ref on: ${line}`)
}

describe.skipIf(systemChrome === null)("a page", () => {
  pageTest("reads outline with refs, clicks, types, navigates, presses keys, scrolls, evaluates, and screenshots", function* (page, FORM) {
    yield* navigate(page, FORM)
    const outline = yield* snapshot(page)
    assert.strictEqual(
      outline.replace(/e\d+/gu, "e"),
      '- heading "Sign up" [level=1] [ref=e]\n- LabelText [ref=e]\n  - text: Name\n  - textbox "Name" value="old" [ref=e]\n- button "Greet" [ref=e]\n- link "Next page" [ref=e]\n- paragraph [ref=e]: The end',
    )
    for (const s of ['- heading "Sign up"', '- button "Greet"', '- link "Next page"']) assert.include(outline, s)
    assert.match(outline, /textbox "Name" value="old"/u)
    yield* type(page, refOf(outline, 'textbox "Name"'), "Ada", true, false)
    yield* click(page, refOf(outline, 'button "Greet"'))
    assert.strictEqual((yield* pageInfo(page)).title, "Hello Ada")
    yield* click(page, refOf(outline, 'link "Next page"'))
    assert.strictEqual((yield* pageInfo(page)).title, "Second")
    yield* history(page, "back")
    assert.strictEqual((yield* pageInfo(page)).title, "Form")
    yield* press(page, "Tab")
    assert.strictEqual((yield* evaluate(page, "document.activeElement.id")).text, "name")
    assert.include((yield* Effect.flip(press(page, "NotAKey"))).reason, "isn't a key")

    yield* scroll(page, undefined, 0, 1000)
    assert.isAbove(Number((yield* evaluate(page, "Math.round(scrollY)")).text), 0)
    yield* scroll(page, refOf(yield* snapshot(page), "The end"), 0, 0)
    assert.strictEqual((yield* evaluate(page, "document.getElementById('end').getBoundingClientRect().top < innerHeight")).text, "true")
    assert.deepStrictEqual(yield* evaluate(page, "Promise.resolve({ a: 1 })"), { ok: true, text: '{\n  "a": 1\n}' })
    const thrown = yield* evaluate(page, "nope.nope")
    assert.isFalse(thrown.ok)
    assert.include(thrown.text, "nope is not defined")
    assert.strictEqual(
      Buffer.from(yield* screenshot(page), "base64")
        .subarray(1, 4)
        .toString(),
      "PNG",
    )
    assert.include((yield* Effect.flip(click(page, "e999999"))).reason, "take a new snapshot")
    assert.include((yield* Effect.flip(click(page, "button"))).reason, "isn't a ref")
    assert.strictEqual(parseRef("e12"), 12)
  })

  pageTest(
    "reports load failure and stops a hanging host while keeping the page usable",
    function* (page) {
      assert.include((yield* Effect.flip(navigate(page, "http://127.0.0.1:2/"))).reason, "didn't load: net::ERR_")
      const server = yield* Effect.acquireRelease(
        Effect.callback<Server>((resume) => {
          const s = createServer(() => undefined)
          s.listen(0, "127.0.0.1", () => resume(Effect.succeed(s)))
        }),
        (s) => Effect.sync(() => s.close()),
      )
      const a = server.address()
      assert.include((yield* Effect.flip(navigate(page, `http://127.0.0.1:${typeof a === "object" && a !== null ? a.port : 0}/`))).reason, "so it was stopped")
      assert.strictEqual((yield* evaluate(page, "1 + 1")).text, "2")
    },
    40_000,
  )
})
