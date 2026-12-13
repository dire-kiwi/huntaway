import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, FileSystem, Option, Stream } from "effect"
import { nextEvent, pageOf, str } from "./cdp.ts"
import { lastSaid, splitMessages, startChrome } from "./chrome.ts"
import { systemChrome } from "@huntaway/testing"

const dbus = (n: number) =>
  `[13085:${n}:1121/063720.998639:ERROR:dbus/bus.cc:406] Failed to connect to the bus: Could not parse server address: Unknown address type`

describe("chrome", () => {
  it.effect("splitMessages cuts at NUL and lastSaid filters D-Bus noise / keeps crash head (HE-78)", () =>
    Effect.map(Stream.runCollect(splitMessages(Stream.make('{"a":1}\0{"b"', ':2}\0{"c":3}', "\0"))), (out) => {
      assert.deepStrictEqual(out, ['{"a":1}', '{"b":2}', '{"c":3}'])
      const said = ["first", "[1:2:1121/0.1:ERROR:content/a.cc:1] second", dbus(1), "", "  third  ", dbus(2), "[1:2:1121/0.1:ERROR:dbus/object_proxy.cc:572] x"]
      const crash = [
        "Received signal 11 SEGV_MAPERR 000000000010",
        "#0 0x55 base::debug::CollectStackTrace()",
        "r8: 0 r9: 0",
        "ip: 7d2e efl: 246",
        "[end of stack trace]",
      ]
      assert.strictEqual(lastSaid(said.join("\n")), "first / [1:2:1121/0.1:ERROR:content/a.cc:1] second / third")
      assert.strictEqual(lastSaid(dbus(3)), "")
      assert.strictEqual(lastSaid(crash.join("\n")), "Received signal 11 SEGV_MAPERR 000000000010 / r8: 0 r9: 0 / ip: 7d2e efl: 246 / [end of stack trace]")
    }),
  )

  it.live.skipIf(systemChrome === null)("startChrome speaks CDP over the pipe and reports missing binary", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const profileDir = yield* (yield* FileSystem.FileSystem).makeTempDirectoryScoped()
        const chrome = yield* startChrome({ executable: systemChrome ?? "", profileDir, sandbox: false, proxy: null })
        assert.include(str(yield* chrome.cdp.send("Browser.getVersion"), "product"), "Chrome")
        const { targetId } = yield* chrome.cdp.send("Target.createTarget", { url: "about:blank" })
        const sessionId = str(yield* chrome.cdp.send("Target.attachToTarget", { targetId, flatten: true }), "sessionId")
        const events = yield* chrome.cdp.subscribe
        yield* chrome.cdp.send("Page.enable", {}, sessionId)
        yield* chrome.cdp.send("Page.navigate", { url: "data:text/html,<title>Hi</title><p>there</p>" }, sessionId)
        assert.isTrue(
          Option.isSome(yield* nextEvent(pageOf(chrome.cdp, sessionId), events, (e) => e.method === "Page.loadEventFired", "15 seconds")),
          "the page loaded",
        )
        assert.deepStrictEqual((yield* chrome.cdp.send("Runtime.evaluate", { expression: "document.title", returnByValue: true }, sessionId))["result"], {
          type: "string",
          value: "Hi",
        })
        const missing = yield* startChrome({ executable: "/nonexistent/chrome", profileDir: "/tmp", sandbox: false, proxy: null })
        assert.include((yield* Effect.flip(missing.cdp.send("Browser.getVersion"))).reason, "Chrome")
      }),
    ).pipe(Effect.provide(NodeServices.layer)),
  )
})
