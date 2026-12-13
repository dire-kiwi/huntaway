import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import { FetchHttpClient, HttpClient, HttpClientRequest, HttpRouter } from "effect/http"
import { fakeSpacePort, TestPlatform } from "@huntaway/testing"
import { Spaces } from "../spaces/Spaces.ts"
import { SpacesRoute } from "./spaces.ts"

const target = { port: 0 }
const die = Effect.die("not in this test")
const dieFn = () => die
const FakeSpaces = Layer.succeed(
  Spaces,
  Spaces.of({
    status: die,
    create: dieFn,
    start: dieFn,
    stop: dieFn,
    remove: dieFn,
    syncAgents: dieFn,
    view: dieFn,
    settled: dieFn,
    relayTarget: (ticket) => Effect.succeed(ticket === "tk" ? { id: "s1", port: target.port } : null),
    setAgentTools: dieFn,
    toolsEnabled: die,
    toolsAvailable: die,
    find: dieFn,
    bash: dieFn,
    driver: dieFn,
    endpoint: dieFn,
  }),
)

const served = HttpRouter.serve(SpacesRoute.pipe(Layer.provide(Layer.mergeAll(FakeSpaces, FetchHttpClient.layer))), {
  disableListenLog: true,
  disableLogger: true,
}).pipe(Layer.provideMerge(NodeHttpServer.layerTest), Layer.provideMerge(TestPlatform()))

describe("the Space relay", () => {
  it.effect("passes redirects back without SSRF, rejects bad tickets, sandboxes CSP, and drops cookies", () =>
    Effect.gen(function* () {
      const space = yield* fakeSpacePort
      target.port = space.port
      space.answers.set("/ssrf", { status: 302, headers: { location: `http://127.0.0.1:${space.port}/secret` } })
      space.answers.set("/in", { status: 307, headers: { location: "/viewer/" } })
      space.answers.set("/secret", { status: 200, body: "LOOPBACK-ONLY-SECRET" })
      space.answers.set("/viewer/", {
        status: 200,
        headers: { "content-type": "text/html", "content-security-policy": "img-src *, sandbox allow-scripts allow-same-origin", "set-cookie": "a=b" },
        body: "<script>steal()</script>",
      })
      const client = yield* HttpClient.HttpClient
      const get = (path: string) =>
        client.execute(HttpClientRequest.get(path)).pipe(
          Effect.flatMap((r) => Effect.map(r.text, (text) => ({ status: r.status, headers: r.headers, text }))),
          Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }),
        )
      const out = yield* get("/api/spaces/v/tk/ssrf")
      assert.deepStrictEqual([out.status, space.asked], [302, ["/ssrf"]])
      assert.notInclude(out.text, "LOOPBACK-ONLY-SECRET")
      assert.strictEqual((yield* get("/api/spaces/v/tk/in")).headers["location"], "/api/spaces/v/tk/viewer/")
      assert.strictEqual((yield* get("/api/spaces/v/nope/in")).status, 403)
      const r = yield* client.execute(HttpClientRequest.get("/api/spaces/v/tk/viewer/"))
      const csp = r.headers["content-security-policy"] ?? ""
      assert.notInclude(csp, "allow-same-origin")
      assert.isTrue(csp.endsWith("frame-ancestors 'self'; sandbox allow-scripts allow-forms allow-popups allow-downloads allow-pointer-lock"))
      assert.isUndefined(r.headers["set-cookie"])
    }).pipe(Effect.provide(served)),
  )
})
